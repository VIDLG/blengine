//! The typed command surface a webview invokes.
//!
//! A submission returns an opaque operation id. Its wait runs outside the host locks so a
//! concurrent cancel can still reach it. A caller deadline leaves the id available for retry.
//! Each domain re-exports its handlers and Tauri macros here for the plugin registration.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bleng::failure::{
    bond_progress_failure, companion_presence_delivery_failure,
    companion_presence_submission_failure, notification_delivery_failure,
};
use bleng::lanes::{BondHandoff, BondProgressStep, NotificationEvent};
use bleng::{Bleng, Operation};
use bleng_core::{
    AuthorizationState, BluetoothUuid, CompanionPresence, ConnectionId, ConnectionPriority,
    DEFAULT_BATCH_LIMIT, DeviceQueryKind, GattCharacteristicId, GattDescriptorId, GattSessionId,
    MAX_BATCH_LIMIT, MAX_OPERATION_TIMEOUT_MS, NotificationModeRequest, OperationFailure,
    PeripheralId, PhyPreference, ScanFilters, ScanOptions, ScanSessionId, ScanState,
    SubscriptionId, WriteType, base64_decode, base64_encode, canonical_uuids, parse_id,
};
use tauri::State;

use crate::error::{CommandResult, Failure, FailureExt};
use crate::host::{HostState, SubmissionReservation, SubscriptionEntry};
use crate::pending::{ScanStartSubmission, Submitted, SubscriptionEnable, SubscriptionTarget};
use crate::views::{
    AdapterNextView, BondProgressView, CancelView, ConnectionEndedView, ConnectionView,
    NotificationView, OperationView, PeripheralView, PermissionsView, Project, ScanEventView,
    ScanStartedView, ShutdownView, StartView, SubscriptionView,
};

mod bond;
mod connection;
mod gatt;
mod inventory;
mod scan;
mod session;
mod subscription;
pub(crate) use bond::*;
pub(crate) use connection::*;
pub(crate) use gatt::*;
pub(crate) use inventory::*;
pub(crate) use scan::*;
pub(crate) use session::*;
pub(crate) use subscription::*;

/// Command names shared with the ACL generator in `build.rs`.
pub const COMMAND_LIST: &str = include_str!("../commands.txt");

/// Every command the webview may invoke (unprefixed; `plugin:bleng|` is the IPC prefix).
pub fn commands() -> impl Iterator<Item = &'static str> {
    COMMAND_LIST
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Default deadline for one BLE operation (10 s, matching React Native and Flutter). A caller that
/// needs a different one passes `timeoutMs`; the host applies it on its own runtime, so a dropped
/// caller never cancels work.
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;

fn timeout_of(timeout_ms: Option<u64>) -> CommandResult<u64> {
    let budget = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    if !(1..=MAX_OPERATION_TIMEOUT_MS).contains(&budget) {
        return Err(Failure::input(
            "invalid_timeout",
            "timeout must be an integer between 1 ms and 24 hours",
        ));
    }
    Ok(budget)
}

fn batch_limit_of(max_items: Option<u32>, field: &'static str) -> CommandResult<usize> {
    let limit = max_items.unwrap_or(DEFAULT_BATCH_LIMIT);
    if !(1..=MAX_BATCH_LIMIT).contains(&limit) {
        return Err(Failure::input(
            "invalid_batch_limit",
            format!("{field} must be an integer between 1 and {MAX_BATCH_LIMIT}"),
        ));
    }
    Ok(limit as usize)
}

/// One decimal wire id, parsed by the protocol's own rule (the daemon uses the same one).
fn id_arg(value: &str, field: &'static str) -> CommandResult<u64> {
    parse_id(field, value).map_err(|detail| Failure::input("invalid_id", detail))
}

/// Canonicalize a UUID list with the shared contract rule (scan filters, device queries and
/// companion associations all answer the same sentence).
fn uuids(values: &[String]) -> CommandResult<Vec<BluetoothUuid>> {
    canonical_uuids(values).map_err(|detail| Failure::input("invalid_id", detail))
}

async fn submit<T, E>(
    state: &HostState,
    begin: impl FnOnce(&Bleng) -> Result<Arc<Operation<T>>, E>,
) -> CommandResult<OperationView>
where
    T: Project + Send + 'static,
    E: Into<OperationFailure>,
{
    state.ask_permission();
    let bleng = state.owner()?;
    let reservation = state.reserve_submission(&bleng)?;
    let command = begin(&bleng).map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::plain(command))?;
    Ok(OperationView { operation })
}

// The two generic exits every submission shares.

/// Consumes the terminal of any plain submission: a read's bytes, a discovery's topology, an MTU
/// snapshot, a bond receipt, an empty acknowledgement.
///
/// A subscription disable is answered here too, and its completion is what retires that lane — a
/// failed disable leaves the subscription open and still pullable. A submission bound to a lane
/// (connect, scan start, subscription enable) is answered by its own `wait_*`, which is also where
/// that lane is installed; asking here is a typed `wrong_operation`, never a half-installed lane.
#[tauri::command]
pub async fn wait_operation(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<serde_json::Value> {
    // The owner is gone, so no terminal can arrive: the lifecycle fact is the honest answer, and
    // retirement already released the submissions no pull consumed.
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let wait_guard = state.begin_wait(operation)?;
    let submitted = wait_guard.clone_submitted();
    match submitted {
        Submitted::DiscoverGatt { command, validity } => {
            let kind = command.kind();
            return wait_guard
                .wait_and_install(command, timeout_of(timeout_ms)?, move |state, database| {
                    state.gatt_discovered(
                        database.connection_id.value,
                        database.gatt_session_id.value,
                        validity,
                    );
                    database
                        .project()
                        .map_err(|error| Failure::encode_failed(kind, error))
                })
                .await?;
        }
        Submitted::RefreshGatt {
            command,
            connection,
            session,
        } => {
            return wait_guard
                .wait_and_install(command, timeout_of(timeout_ms)?, move |state, ()| {
                    if let Some(session) = session {
                        state.gatt_invalidated(connection, session);
                    }
                    serde_json::Value::Null
                })
                .await;
        }
        _ => {}
    }
    let (pending, completion) = submitted
        .waitable()
        .map_err(|kind| Failure::wrong_operation(operation, kind, "wait_operation"))?;
    let budget = timeout_of(timeout_ms)?;
    let result = pending.wait(budget).await;
    state.finish_generic_wait(wait_guard, completion, result)
}

/// Requests cancellation of a submitted operation. The receipt's `outcome` is the platform's typed
/// answer; only `requested` means the request was delivered. The operation's own terminal still
/// follows, and nothing is rolled back.
#[tauri::command]
pub async fn cancel_operation(
    state: State<'_, Arc<HostState>>,
    operation: u64,
) -> CommandResult<CancelView> {
    // No platform is left to accept or refuse a cancel once the owner retired.
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let submitted = state.submission_or_unknown(operation)?;
    let outcome = submitted.cancel().await?;
    Ok(CancelView { outcome })
}
