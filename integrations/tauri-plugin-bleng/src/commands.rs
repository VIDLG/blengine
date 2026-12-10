//! The typed command surface a webview invokes.
//!
//! The vocabulary is the React Native adapter's, verb for verb: `beginScan` → `waitScanStarted` →
//! `scanNext` → `beginScanStop`, `beginConnect` → `waitConnect`, `beginReadCharacteristic` →
//! `waitOperation`, `beginSubscription` → `waitSubscriptionEnabled` → `subscriptionNext`, … in
//! snake_case. The React Native surface can hand back a capability object; a webview cannot hold a
//! Rust handle across an `invoke`, so a submission answers with an opaque id (`{ operation }`) and
//! that id is what the matching `wait_*`/`cancel_operation` takes. Everything else — one submission
//! path, one cancel, one bounded pull per lane — is identical.
//!
//! Two rules hold everywhere:
//!
//! - A resolved promise is a BLE fact. Submission acceptance is not exposed: `begin_*` resolving
//!   means the engine accepted the command, and the answer is the terminal of its `wait_*`.
//! - A rejected promise is a [`Failure`]: data with a stable `domain`/`code`, never a transport
//!   error.
//!
//! The owner mutex is held for the body of each command, which is what serialises them. A `wait_*`
//! drops it before awaiting, so another command can still run (and `cancel_operation` can reach the
//! operation that is in its wait). `scan_next`/`subscription_next`/`connection_end`/`adapter_next`
//! are pulls and take no owner lock at all.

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
    DeviceQueryKind, GattCharacteristicId, GattDescriptorId, GattSessionId,
    NotificationModeRequest, OperationFailure, OperationKind, PeripheralId, ScanFilters,
    ScanOptions, ScanSessionId, ScanState, SubscriptionId, WriteType, base64_decode, base64_encode,
    canonical_uuids, parse_id,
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

/// The command names, one per line — the same file `build.rs` turns into the ACL.
///
/// This is the command module's own vocabulary, so it lives with the command bodies: `build.rs`
/// reads the file, `lib.rs` registers the handlers, and `guest-js` pins the same names. Adding a
/// command is one line here plus its `#[tauri::command]` in this file.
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

/// Maximum caller-supplied timeout (24 hours), matching `bleng::facade::validate_timeout` and
/// preventing `Instant::now() + Duration` overflow.
const MAX_TIMEOUT_MS: u64 = 86_400_000;
const DEFAULT_BATCH_LIMIT: u32 = 64;
const MAX_BATCH_LIMIT: u32 = 256;
const MIN_MTU: u16 = 23;
const MAX_MTU: u16 = 517;

// Adapter snapshots are pulled with `adapter_next`; there is no event topic.

fn timeout_of(timeout_ms: Option<u64>) -> CommandResult<u64> {
    let budget = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    if !(1..=MAX_TIMEOUT_MS).contains(&budget) {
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

fn optional_scan_session(session: Option<String>) -> CommandResult<Option<ScanSessionId>> {
    session
        .map(|value| id_arg(&value, "session").map(|value| ScanSessionId { value }))
        .transpose()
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

fn bytes_arg(value: &str) -> CommandResult<Vec<u8>> {
    base64_decode(value)
        .ok_or_else(|| Failure::input("invalid_value", "value is not canonical base64"))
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
    let reservation = state.reserve_submission()?;
    let command = begin(&bleng).map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::plain(command))?;
    Ok(OperationView { operation })
}

fn bond(
    state: &HostState,
    reservation: SubmissionReservation<'_>,
    handoff: BondHandoff,
) -> CommandResult<OperationView> {
    let operation = reservation.commit(Submitted::plain(handoff.operation))?;
    state.put_bond_lane(operation, handoff.lane);
    Ok(OperationView { operation })
}

/// The live owner described the way this window sees it.
fn start_view(state: &HostState, bleng: &Bleng) -> StartView {
    let capabilities = state.capabilities();
    let (adapter, adapter_version) = state
        .adapter
        .snapshot()
        .unwrap_or_else(|| (bleng.adapter_snapshot(), 0));
    StartView {
        platform: capabilities.platform,
        contract_version: capabilities.contract_version,
        adapter,
        adapter_version,
        // One lock, one fact: a separate `is_scanning` + `scan_session` pair could observe a scan
        // that started or ended between the two reads.
        scan: match state
            .scan_lane()
            .filter(|lane| !(lane.is_detached() && lane.is_natively_ended()))
            .map(|lane| lane.session)
            .or_else(|| state.pending_scan_session())
        {
            Some(session) => ScanState::Active {
                session: session.value.to_string(),
            },
            None => ScanState::Idle,
        },
        connections: state
            .links
            .live()
            .into_iter()
            .map(|connection| ConnectionId::from(connection).into_view())
            .collect(),
        subscriptions: state.subscription_views(),
    }
}

// Session and adapter.

/// Answers with the live owner's snapshot.
///
/// Reading the snapshot is asking for a BLE capability, so this is a radio entry too; every other
/// entry is a submission, and [`submit`] asks for it. Merely installing the plugin never raises a
/// dialog.
#[tauri::command]
pub async fn initialize(state: State<'_, Arc<HostState>>) -> CommandResult<StartView> {
    state.ask_permission();
    initialize_owner(&state).await
}

/// The body of `initialize`, for a caller that already holds the shared state (a test), so the same
/// code path runs outside a command.
pub(crate) async fn initialize_owner(state: &HostState) -> CommandResult<StartView> {
    let host = state.owner()?;
    Ok(start_view(state, &host))
}

/// The same snapshot `initialize` returns, taken now.
#[tauri::command]
pub async fn status(state: State<'_, Arc<HostState>>) -> CommandResult<StartView> {
    let host = state.owner()?;
    Ok(start_view(&state, &host))
}

/// The runtime permission a radio operation needs, as the adapter's own vocabulary.
///
/// Both commands answer after the platform has spoken, so a caller decides on one word —
/// `authorized`, `denied` or `notDetermined` — and can compare it with the `scanAuthorization`
/// `initialize` reports, because it is that same enum.
///
/// This is not Tauri's ACL (which commands a webview may invoke): it is the OS runtime permission a
/// BLE stack needs, and a webview has no `PermissionsAndroid` equivalent, which is why a plugin has
/// to expose one.
#[tauri::command]
pub async fn check_permissions<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
) -> CommandResult<PermissionsView> {
    permissions(&app, &state, false).await
}

/// Requests the permission, resolving once the platform has answered.
///
/// Android raises its dialog here (and answers a definitive denial instead of asking again, because
/// the system would show nothing). Apple has no explicit request: CoreBluetooth prompts the first
/// time a central is used, so this reports the authorization the adapter already observed.
#[tauri::command]
pub async fn request_permissions<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
) -> CommandResult<PermissionsView> {
    permissions(&app, &state, true).await
}

/// The Kotlin half's `PermissionState` word as the adapter's authorization vocabulary.
///
/// `granted` and `denied` are final; both prompt states mean asking raises a dialog, which is the
/// only other thing a caller can act on.
#[cfg(target_os = "android")]
fn authorization(state: &str) -> AuthorizationState {
    match state {
        "granted" => AuthorizationState::Authorized,
        "denied" => AuthorizationState::Denied,
        "prompt" | "prompt-with-rationale" => AuthorizationState::NotDetermined,
        // Tauri's four words are its own `PermissionState`; anything else means this mapping and
        // the Kotlin half drifted, which has to be visible rather than read as "ask again".
        other => {
            tracing::warn!(
                target: "tauri_plugin_bleng::permissions",
                state = other,
                "unrecognised permission state"
            );
            AuthorizationState::NotDetermined
        }
    }
}

/// One answer for both commands.
///
/// Android asks its Kotlin half every time, so a grant made in the system settings is seen without
/// a scan. Everywhere else the answer is the authorization the adapter lane carries.
async fn permissions<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &HostState,
    ask: bool,
) -> CommandResult<PermissionsView> {
    // The two commands map onto the platform's two operations here: asking and observing are what
    // this layer knows, the Android half only knows how to do each.
    #[cfg(target_os = "android")]
    let answer = if ask {
        crate::android::request_permission(app).await
    } else {
        crate::android::permission_state(app).await
    };
    #[cfg(target_os = "android")]
    if let Some(answer) = answer {
        return Ok(PermissionsView {
            state: authorization(&answer),
        });
    }
    #[cfg(not(target_os = "android"))]
    let _ = (app, ask);
    Ok(PermissionsView {
        state: state
            .adapter
            .snapshot()
            .map(|(adapter, _)| adapter.scan_authorization)
            .unwrap_or(AuthorizationState::NotDetermined),
    })
}

/// Retires the owner and reports the native resources it released.
///
/// A call that finds the owner already retired answers with the snapshot that retirement produced,
/// so a redundant call (a scene's own shutdown, then the app's exit hook) cannot turn real evidence
/// into an empty map.
#[tauri::command]
pub async fn shutdown(state: State<'_, Arc<HostState>>) -> CommandResult<ShutdownView> {
    state.retire().await
}

/// The next adapter change after `after`.
///
/// The adapter is a state, not a stream: this resolves with the latest snapshot and its version as
/// soon as the version is greater than the caller's, and otherwise waits up to `timeoutMs`. A
/// timeout is the caller's own idle bound (`bleng.timeout`), not a claim about the radio. Retirement
/// is terminal (`bleng.closed`), so a watcher can stop instead of retrying forever.
#[tauri::command]
pub async fn adapter_next(
    state: State<'_, Arc<HostState>>,
    after: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<AdapterNextView> {
    adapter_next_impl(&state, after, timeout_ms).await
}

/// The pull itself: both entries call it — the command above and `crate::adapter_next`, the
/// `AppHandle`-shaped one a Rust host uses (a webview gets a `State` from the invoke, a Rust
/// caller cannot construct one).
pub(crate) async fn adapter_next_impl(
    state: &HostState,
    after: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<AdapterNextView> {
    let budget = timeout_of(timeout_ms)?;
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        // Register before reading, so a change recorded right now is not missed:
        // `notify_waiters` only wakes waiters that are already registered.
        let notice = state.adapter.notice();
        tokio::pin!(notice);
        notice.as_mut().enable();
        if let Some((adapter, version)) = state.adapter.snapshot()
            && version > after
        {
            return Ok(AdapterNextView { adapter, version });
        }
        if state.is_retired() {
            return Err(Failure::shutting_down());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Failure::lane_timeout("adapter", budget));
        }
        if tokio::time::timeout(remaining, notice.as_mut())
            .await
            .is_err()
        {
            return Err(Failure::lane_timeout("adapter", budget));
        }
    }
}

// Scan.

/// Submits one scan. The confirmed session is [`wait_scan_started`]; advertisements and the lane's
/// end are pulled with [`scan_next`].
#[tauri::command]
pub async fn begin_scan(
    state: State<'_, Arc<HostState>>,
    millis: Option<u64>,
    filters: Option<ScanFilters>,
) -> CommandResult<OperationView> {
    state.ask_permission();
    if let Some(ms) = millis
        && !(1..=MAX_TIMEOUT_MS).contains(&ms)
    {
        return Err(Failure::input(
            "invalid_timeout",
            "scan duration must be an integer between 1 ms and 24 hours",
        ));
    }
    let options: ScanOptions = filters
        .unwrap_or_default()
        .scan_options()
        .map_err(|detail| Failure::input("invalid_filter", detail.to_string()))?;
    let bleng = state.owner()?;
    if let Some(lane) = state.scan_lane() {
        if lane.is_natively_ended() {
            // The previous scan already settled via stop, auto-stop, or native end (even if
            // locally detached); retire its lane slot so a subsequent scan can start cleanly.
            state.take_scan_if(lane.session);
        } else {
            return Err(Failure::scan_active());
        }
    }
    if state.pending_scan_session().is_some() {
        return Err(Failure::scan_active());
    }
    let reservation = state.reserve_submission()?;
    let handoff = bleng.begin_scan_lane(options).map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::ScanStart {
        command: handoff.operation,
        delivery: handoff.delivery,
        stop_after_ms: millis,
    })?;
    Ok(OperationView { operation })
}

/// Consumes a scan start: the confirmed session, plus the lane registered from that instant, so an
/// advertisement the peer sent while this wait was pending is already readable.
#[tauri::command]
pub async fn wait_scan_started(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<ScanStartedView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let wait_guard = state.begin_wait(operation)?;
    let ScanStartSubmission {
        command,
        delivery,
        stop_after_ms,
    } = wait_guard
        .clone_submitted()
        .into_scan_start()
        .map_err(|kind| Failure::wrong_operation(operation, kind, "wait_scan_started"))?;
    let budget = timeout_of(timeout_ms)?;
    let result = command
        .wait(budget)
        .await
        .map_err(|error| Failure::terminal(OperationKind::ScanStart, error));
    let session = state.finish_submission(wait_guard, result)?;
    state.install_scan(session, delivery, stop_after_ms);
    Ok(session.into_view())
}

/// The next scan lane item: an advertisement, the stop receipt, or the lane's own failure.
#[tauri::command]
pub async fn scan_next(
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
    timeout_ms: Option<u64>,
) -> CommandResult<ScanEventView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let expected = optional_scan_session(session)?;
    let lane = state.scan_lane().ok_or_else(Failure::no_scan)?;
    if expected.is_some_and(|session| lane.session != session) {
        return Err(Failure::no_scan());
    }
    let budget = timeout_of(timeout_ms)?;
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, lane.delivery.next_event()).await {
            Err(_) => return Err(Failure::lane_timeout("scan", budget)),
            Ok(Ok(event)) => match ScanEventView::try_from(event) {
                Ok(view) => {
                    if matches!(view, ScanEventView::Ended { .. }) {
                        state.take_scan_if(lane.session);
                    }
                    return Ok(view);
                }
                Err(_) => continue,
            },
            Ok(Err(error)) => {
                if !matches!(
                    error,
                    bleng::lanes::ScanDeliveryError::PullBusy
                        | bleng::lanes::ScanDeliveryError::Detached
                ) {
                    state.take_scan_if(lane.session);
                }
                return Err(Failure::host(error));
            }
        }
    }
}

/// Drains up to `max_items` scan lane items in one IPC crossing (waiting for at least one).
#[tauri::command]
pub async fn scan_next_batch(
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
    max_items: Option<u32>,
    timeout_ms: Option<u64>,
) -> CommandResult<Vec<ScanEventView>> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let expected = optional_scan_session(session)?;
    let limit = batch_limit_of(max_items, "maxItems")?;
    let lane = state.scan_lane().ok_or_else(Failure::no_scan)?;
    if expected.is_some_and(|session| lane.session != session) {
        return Err(Failure::no_scan());
    }
    let budget = timeout_of(timeout_ms)?;
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, lane.delivery.next_events(limit)).await {
            Err(_) => return Err(Failure::lane_timeout("scan", budget)),
            Ok(Ok(events)) => {
                let mut views = Vec::with_capacity(events.len());
                let mut ended = false;
                for event in events {
                    if let Ok(view) = ScanEventView::try_from(event) {
                        if matches!(view, ScanEventView::Ended { .. }) {
                            ended = true;
                        }
                        views.push(view);
                    }
                }
                if ended {
                    state.take_scan_if(lane.session);
                }
                if views.is_empty() {
                    continue;
                }
                return Ok(views);
            }
            Ok(Err(error)) => {
                if !matches!(
                    error,
                    bleng::lanes::ScanDeliveryError::PullBusy
                        | bleng::lanes::ScanDeliveryError::Detached
                ) {
                    state.take_scan_if(lane.session);
                }
                return Err(Failure::host(error));
            }
        }
    }
}

/// Submits a stop for the window's live scan.
#[tauri::command]
pub async fn begin_scan_stop(
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
) -> CommandResult<OperationView> {
    let bleng = state.owner()?;
    let expected = optional_scan_session(session)?;
    let active = match state.scan_lane() {
        Some(lane) if lane.is_natively_ended() => {
            state.take_scan_if(lane.session);
            state.pending_scan_session()
        }
        Some(lane) => Some(lane.session),
        None => state.pending_scan_session(),
    }
    .ok_or_else(Failure::no_scan)?;
    if expected.is_some_and(|session| active != session) {
        return Err(Failure::no_scan());
    }
    let reservation = state.reserve_submission()?;
    let command = bleng.begin_stop_scan(active).map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::StopScan {
        command,
        session: active,
    })?;
    Ok(OperationView { operation })
}

/// Detaches the window's local scan observation lane without stopping native scanning.
#[tauri::command]
pub async fn detach_scan(
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
) -> CommandResult<()> {
    let expected = optional_scan_session(session)?;
    state.detach_scan_if(expected);
    Ok(())
}

// Connections.

/// Submits a connect. The link is not up yet: [`wait_connect`] is the answer, and
/// [`cancel_operation`] may interrupt it in between.
#[tauri::command]
pub async fn begin_connect(
    state: State<'_, Arc<HostState>>,
    peripheral: String,
) -> CommandResult<OperationView> {
    submit_connect(state, peripheral, false).await
}

/// Submits a standing "connect whenever the peer appears" link.
///
/// A separate verb rather than an option: the contract differs, and a platform without a native
/// equivalent refuses instead of silently connecting once.
#[tauri::command]
pub async fn begin_auto_connect(
    state: State<'_, Arc<HostState>>,
    peripheral: String,
) -> CommandResult<OperationView> {
    submit_connect(state, peripheral, true).await
}

async fn submit_connect(
    state: State<'_, Arc<HostState>>,
    peripheral: String,
    auto_connect: bool,
) -> CommandResult<OperationView> {
    state.ask_permission();
    let peripheral = id_arg(&peripheral, "peripheral")?;
    let bleng = state.owner()?;
    let reservation = state.reserve_submission()?;
    let handoff = bleng
        .begin_connect_lane(PeripheralId { value: peripheral }, auto_connect)
        .map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::Connect {
        command: handoff.operation,
        lane: handoff.lane,
    })?;
    Ok(OperationView { operation })
}

/// Waits for a submitted connect's typed terminal.
///
/// Resolving is the only way a window learns the link is up; the connection id in the receipt is
/// what the link commands need. A link that dies later is pulled with [`connection_end`], which is
/// retained, so a window that learns about the link late still learns about its end.
#[tauri::command]
pub async fn wait_connect(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<ConnectionView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let wait_guard = state.begin_wait(operation)?;
    let (command, lane) = wait_guard
        .clone_submitted()
        .into_connect()
        .map_err(|kind| Failure::wrong_operation(operation, kind, "wait_connect"))?;
    let budget = timeout_of(timeout_ms)?;
    let result = command
        .wait(budget)
        .await
        .map_err(|error| Failure::terminal(command.kind(), error));
    let connection = state.finish_submission(wait_guard, result)?;
    state.install_link(connection, lane);
    Ok(connection.into_view())
}

/// The retained end of one link.
///
/// Resolves immediately when the end was already observed (including before this window started
/// listening), and otherwise waits for it up to `timeoutMs`. Repeated calls return the same end,
/// like the React Native adapter's `connection.awaitEnd`.
#[tauri::command]
pub async fn connection_end(
    state: State<'_, Arc<HostState>>,
    connection: String,
    timeout_ms: Option<u64>,
) -> CommandResult<ConnectionEndedView> {
    let connection = id_arg(&connection, "connection")?;
    let budget = timeout_of(timeout_ms)?;
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        // Register the waiter before reading, so an end recorded right now is not missed:
        // `notify_waiters` only wakes waiters that are already registered, and an unpolled
        // `Notified` is not one of them.
        let notice = state.links.notice();
        tokio::pin!(notice);
        notice.as_mut().enable();
        if let Some(end) = state.links.retained(connection) {
            state.mark_connection_subscriptions_disconnected(connection);
            return Ok(end);
        }
        if state.is_retired() {
            return Err(Failure::shutting_down());
        }
        if !state.links.knows(connection) {
            return Err(Failure::unknown_connection(connection));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Failure::lane_timeout("connection", budget));
        }
        if tokio::time::timeout(remaining, notice.as_mut())
            .await
            .is_err()
        {
            return Err(Failure::lane_timeout("connection", budget));
        }
    }
}

/// Submits a disconnect. The link's end is the connection lane's fact; this receipt only says the
/// platform accepted the teardown request.
#[tauri::command]
pub async fn begin_disconnect(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit(&state, |bleng| {
        bleng.begin_disconnect(ConnectionId { value: connection })
    })
    .await
}

// GATT.

/// Submits a discovery. The session id is new on every discovery.
#[tauri::command]
pub async fn begin_discover_gatt(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit(&state, |bleng| {
        bleng.begin_discover_gatt(ConnectionId { value: connection })
    })
    .await
}

#[tauri::command]
pub async fn begin_read_characteristic(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    submit(&state, |bleng| {
        bleng.begin_read_characteristic(
            ConnectionId { value: connection },
            GattSessionId { value: session },
            GattCharacteristicId {
                value: characteristic,
            },
        )
    })
    .await
}

#[tauri::command]
pub async fn begin_write_characteristic(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    value: String,
    write_type: WriteType,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    let bytes = bytes_arg(&value)?;
    submit(&state, move |bleng| {
        bleng.begin_write_characteristic(
            ConnectionId { value: connection },
            GattSessionId { value: session },
            GattCharacteristicId {
                value: characteristic,
            },
            bytes,
            write_type,
        )
    })
    .await
}

#[tauri::command]
pub async fn begin_read_descriptor(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    descriptor: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    let descriptor = id_arg(&descriptor, "descriptor")?;
    submit(&state, |bleng| {
        bleng.begin_read_descriptor(
            ConnectionId { value: connection },
            GattSessionId { value: session },
            GattCharacteristicId {
                value: characteristic,
            },
            GattDescriptorId { value: descriptor },
        )
    })
    .await
}

/// Submits a descriptor write.
#[tauri::command]
pub async fn begin_write_descriptor(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    descriptor: String,
    value: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    let descriptor = id_arg(&descriptor, "descriptor")?;
    let bytes = bytes_arg(&value)?;
    submit(&state, move |bleng| {
        bleng.begin_write_descriptor(
            ConnectionId { value: connection },
            GattSessionId { value: session },
            GattCharacteristicId {
                value: characteristic,
            },
            GattDescriptorId { value: descriptor },
            bytes,
        )
    })
    .await
}

/// Connected RSSI is a bounded request/response, not a subscription.
#[tauri::command]
pub async fn begin_read_rssi(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit(&state, |bleng| {
        bleng.begin_read_rssi(ConnectionId { value: connection })
    })
    .await
}

/// Queries the link's MTU and payload limits without asking the platform to negotiate.
#[tauri::command]
pub async fn begin_query_mtu(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit(&state, |bleng| {
        bleng.begin_query_mtu(ConnectionId { value: connection })
    })
    .await
}

/// The result is the platform's snapshot after the request, never an echo of `mtu`.
#[tauri::command]
pub async fn begin_request_mtu(
    state: State<'_, Arc<HostState>>,
    connection: String,
    mtu: u16,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    if !(MIN_MTU..=MAX_MTU).contains(&mtu) {
        return Err(Failure::input(
            "invalid_mtu",
            "mtu must be an integer between 23 and 517",
        ));
    }
    submit(&state, |bleng| {
        bleng.begin_request_mtu(ConnectionId { value: connection }, mtu)
    })
    .await
}

#[tauri::command]
pub async fn begin_set_connection_priority(
    state: State<'_, Arc<HostState>>,
    connection: String,
    priority: ConnectionPriority,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit(&state, |bleng| {
        bleng.begin_set_connection_priority(ConnectionId { value: connection }, priority)
    })
    .await
}

#[tauri::command]
pub async fn begin_gatt_cache_refresh(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit(&state, |bleng| {
        bleng.begin_refresh_gatt_cache(ConnectionId { value: connection })
    })
    .await
}

// Bonding.

#[tauri::command]
pub async fn begin_bond(
    state: State<'_, Arc<HostState>>,
    connection: String,
    pin: Option<String>,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    state.ask_permission();
    let bleng = state.owner()?;
    let reservation = state.reserve_submission()?;
    let handoff = bleng
        .begin_create_bond_lane(ConnectionId { value: connection }, pin)
        .map_err(Failure::host)?;
    bond(&state, reservation, handoff)
}

#[tauri::command]
pub async fn begin_remove_bond(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    state.ask_permission();
    let bleng = state.owner()?;
    let reservation = state.reserve_submission()?;
    let handoff = bleng
        .begin_remove_bond_lane(ConnectionId { value: connection })
        .map_err(Failure::host)?;
    bond(&state, reservation, handoff)
}

/// The next bond progress step.
///
/// Progress is observation only: the terminal receipt stays on [`wait_operation`], so `ended` here
/// never replaces it. A terminal step retires the lane; a lane that ended or failed projects
/// through `bleng::failure` so error category and platform details stay consistent with RN.
#[tauri::command]
pub async fn bond_next(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<BondProgressView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let lane = state.bond_lane(operation).ok_or_else(|| {
        Failure::operation(
            "wrong_operation",
            format!("operation {operation} has no bond progress lane"),
        )
    })?;
    let budget = timeout_of(timeout_ms)?;
    let step = match tokio::time::timeout(Duration::from_millis(budget), lane.next_state()).await {
        Err(_) => return Err(Failure::lane_timeout("bond", budget)),
        Ok(Ok(step)) => step,
        Ok(Err(error)) => {
            if !matches!(error, bleng::lanes::RetainedLaneError::Pending) {
                state.retire_bond_lane(operation);
            }
            return Err(bond_progress_failure(error));
        }
    };
    match step {
        BondProgressStep::State { state: bond, ended } => {
            if ended {
                state.retire_bond_lane(operation);
            }
            Ok(BondProgressView::State { state: bond, ended })
        }
        BondProgressStep::End(end) => {
            state.retire_bond_lane(operation);
            match bleng::failure::bond_progress_end_failure(end) {
                Some(failure) => Err(failure),
                None => Ok(BondProgressView::Ended),
            }
        }
        BondProgressStep::Failed(error) => {
            state.retire_bond_lane(operation);
            Err(bleng::failure::ble_failure(
                bleng_core::FailureDomain::Operation,
                "ble",
                error,
            ))
        }
    }
}

// Inventory and companion association.

/// Submits a read-only system inventory query. Records are not connectable capabilities; adopt a
/// key with [`adopt_peripheral`] to address one.
#[tauri::command]
pub async fn begin_device_query(
    state: State<'_, Arc<HostState>>,
    kind: DeviceQueryKind,
    services: Option<Vec<String>>,
) -> CommandResult<OperationView> {
    let services = uuids(&services.unwrap_or_default())?;
    submit(&state, |bleng| bleng.begin_query_devices(kind, services)).await
}

/// Adopts one inventory key as an addressable peripheral.
///
/// Nothing is connected here — the returned id submits a normal `begin_connect`. The key is an
/// owner-scoped identity, so a backend that never allocated it refuses the connect.
#[tauri::command]
pub async fn adopt_peripheral(
    state: State<'_, Arc<HostState>>,
    key: String,
) -> CommandResult<PeripheralView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    id_arg(&key, "key").map_err(|_| {
        Failure::input(
            "invalid_peripheral_key",
            "the inventory key is not a valid owner-scoped identity",
        )
    })?;
    Ok(PeripheralView { peripheral: key })
}

/// Resolves a platform identity into an addressable peripheral, without scanning.
///
/// Unlike [`adopt_peripheral`], this asks the backend whether the platform knows the identity, so it
/// settles asynchronously through `wait_operation` with `{ peripheral }` or a typed failure. Nothing
/// is connected; the returned id submits a normal `begin_connect`.
#[tauri::command]
pub async fn begin_adopt_platform(
    state: State<'_, Arc<HostState>>,
    platform_id: String,
) -> CommandResult<OperationView> {
    if platform_id.trim().is_empty() {
        return Err(Failure::input(
            "invalid_platform_id",
            "the platform identity is empty",
        ));
    }
    submit(&state, move |bleng| bleng.begin_adopt_platform(platform_id)).await
}

/// Opens the window's companion-presence lane.
#[tauri::command]
pub async fn begin_companion_presence(state: State<'_, Arc<HostState>>) -> CommandResult<()> {
    state.ask_permission();
    let bleng = state.owner()?;
    let lane = bleng
        .observe_companion_presence()
        .map_err(companion_presence_submission_failure)?;
    state.set_companion_presence(lane);
    Ok(())
}

/// The next companion-presence transition.
#[tauri::command]
pub async fn companion_presence_next(
    state: State<'_, Arc<HostState>>,
    timeout_ms: Option<u64>,
) -> CommandResult<CompanionPresence> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let lane = state
        .companion_presence_lane()
        .ok_or_else(Failure::no_companion_presence)?;
    let budget = timeout_of(timeout_ms)?;
    match tokio::time::timeout(Duration::from_millis(budget), lane.next_event()).await {
        Err(_) => Err(Failure::lane_timeout("companion_presence", budget)),
        Ok(Ok(presence)) => Ok(presence),
        Ok(Err(error)) => {
            if !matches!(error, bleng::lanes::StreamDeliveryError::PullBusy) {
                state.retire_companion_presence_if(&lane);
            }
            Err(companion_presence_delivery_failure(error))
        }
    }
}

/// Detaches the window's companion-presence observation lane.
#[tauri::command]
pub async fn detach_companion_presence(state: State<'_, Arc<HostState>>) -> CommandResult<()> {
    state.detach_companion_presence();
    Ok(())
}

// Subscriptions.

/// Submits an enable-subscription. The confirmed mode is [`wait_subscription_enabled`]; values and
/// the subscription's end are pulled with [`subscription_next`].
#[tauri::command]
pub async fn begin_subscription(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    mode: NotificationModeRequest,
) -> CommandResult<OperationView> {
    state.ask_permission();
    let connection_id = id_arg(&connection, "connection")?;
    let session_id = id_arg(&session, "session")?;
    let characteristic_id = id_arg(&characteristic, "characteristic")?;
    let bleng = state.owner()?;
    let reservation = state.reserve_submission()?;
    let handoff = bleng
        .begin_enable_notifications_lane(
            ConnectionId {
                value: connection_id,
            },
            GattSessionId { value: session_id },
            GattCharacteristicId {
                value: characteristic_id,
            },
            mode,
        )
        .map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::EnableSubscription {
        command: handoff.operation,
        delivery: handoff.delivery,
        target: SubscriptionTarget {
            connection: connection_id,
            session: session_id,
            characteristic: characteristic_id,
        },
    })?;
    Ok(OperationView { operation })
}

/// Consumes an enable-subscription: the platform's mode, plus the lane registered with the
/// submission, so a value the peer sent while this wait was pending is already readable.
#[tauri::command]
pub async fn wait_subscription_enabled(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<SubscriptionView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let wait_guard = state.begin_wait(operation)?;
    let SubscriptionEnable {
        command,
        delivery,
        target,
    } = wait_guard
        .clone_submitted()
        .into_enable_subscription()
        .map_err(|kind| Failure::wrong_operation(operation, kind, "wait_subscription_enabled"))?;
    let budget = timeout_of(timeout_ms)?;
    let result = command
        .wait(budget)
        .await
        .map_err(|error| Failure::terminal(command.kind(), error));
    let subscription = state.finish_submission(wait_guard, result)?;
    let id = subscription.subscription.value;
    let view = subscription.into_view();
    state.install_subscription(
        id,
        SubscriptionEntry {
            actual_mode: view.actual_mode,
            delivery,
            target,
            detached: false,
            disconnected: false,
            disconnected_seq: None,
        },
    );
    Ok(view)
}

/// The next item on one subscription's lane: a value or the subscription's end.
#[tauri::command]
pub async fn subscription_next(
    state: State<'_, Arc<HostState>>,
    subscription: String,
    timeout_ms: Option<u64>,
) -> CommandResult<NotificationView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let subscription = id_arg(&subscription, "subscription")?;
    let entry = state
        .subscription(subscription)
        .ok_or_else(|| Failure::no_subscription(subscription))?;
    let target = entry.target;
    let budget = timeout_of(timeout_ms)?;
    let event = match tokio::time::timeout(
        Duration::from_millis(budget),
        entry.delivery.next_event(),
    )
    .await
    {
        Err(_) => return Err(Failure::lane_timeout("subscription", budget)),
        Ok(Ok(event)) => event,
        Ok(Err(error)) => {
            if !matches!(
                error,
                bleng::lanes::NotificationDeliveryError::PullBusy
                    | bleng::lanes::NotificationDeliveryError::Detached
            ) {
                state.retire_subscription(subscription);
            }
            return Err(notification_delivery_failure(error));
        }
    };
    Ok(match event {
        NotificationEvent::Value { value } => NotificationView::Value {
            connection: target.connection.to_string(),
            session: target.session.to_string(),
            subscription: subscription.to_string(),
            characteristic: target.characteristic.to_string(),
            value: base64_encode(&value),
        },
        NotificationEvent::Ended(end) => {
            state.retire_subscription(subscription);
            NotificationView::Ended {
                connection: target.connection.to_string(),
                session: target.session.to_string(),
                subscription: subscription.to_string(),
                reason: end.reason,
            }
        }
    })
}

/// Drains up to `max_values` items on one subscription's lane in a single IPC crossing.
#[tauri::command]
pub async fn subscription_next_batch(
    state: State<'_, Arc<HostState>>,
    subscription: String,
    max_values: Option<u32>,
    timeout_ms: Option<u64>,
) -> CommandResult<Vec<NotificationView>> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let subscription = id_arg(&subscription, "subscription")?;
    let limit = batch_limit_of(max_values, "maxValues")?;
    let entry = state
        .subscription(subscription)
        .ok_or_else(|| Failure::no_subscription(subscription))?;
    let target = entry.target;
    let budget = timeout_of(timeout_ms)?;
    let events = match tokio::time::timeout(
        Duration::from_millis(budget),
        entry.delivery.next_events(limit),
    )
    .await
    {
        Err(_) => return Err(Failure::lane_timeout("subscription", budget)),
        Ok(Ok(events)) => events,
        Ok(Err(error)) => {
            if !matches!(
                error,
                bleng::lanes::NotificationDeliveryError::PullBusy
                    | bleng::lanes::NotificationDeliveryError::Detached
            ) {
                state.retire_subscription(subscription);
            }
            return Err(notification_delivery_failure(error));
        }
    };
    let mut views = Vec::with_capacity(events.len());
    let mut ended = false;
    for event in events {
        match event {
            NotificationEvent::Value { value } => views.push(NotificationView::Value {
                connection: target.connection.to_string(),
                session: target.session.to_string(),
                subscription: subscription.to_string(),
                characteristic: target.characteristic.to_string(),
                value: base64_encode(&value),
            }),
            NotificationEvent::Ended(end) => {
                ended = true;
                views.push(NotificationView::Ended {
                    connection: target.connection.to_string(),
                    session: target.session.to_string(),
                    subscription: subscription.to_string(),
                    reason: end.reason,
                });
            }
        }
    }
    if ended {
        state.retire_subscription(subscription);
    }
    Ok(views)
}

/// Detaches the window's local subscription observation lane without disabling remote CCCD.
#[tauri::command]
pub async fn detach_subscription(
    state: State<'_, Arc<HostState>>,
    subscription: String,
) -> CommandResult<()> {
    let subscription = id_arg(&subscription, "subscription")?;
    state.detach_subscription(subscription);
    Ok(())
}

/// Submits a disable for a subscription this window opened.
#[tauri::command]
pub async fn begin_disable_subscription(
    state: State<'_, Arc<HostState>>,
    subscription: String,
) -> CommandResult<OperationView> {
    let bleng = state.owner()?;
    let subscription = id_arg(&subscription, "subscription")?;
    let entry = state
        .subscription(subscription)
        .ok_or_else(|| Failure::no_subscription(subscription))?;
    let target = entry.target;
    let reservation = state.reserve_submission()?;
    let command = match bleng.begin_disable_notifications(
        ConnectionId {
            value: target.connection,
        },
        GattSessionId {
            value: target.session,
        },
        SubscriptionId {
            value: subscription,
        },
    ) {
        Ok(command) => command,
        Err(error) => {
            if entry.disconnected {
                state.retire_subscription_and_detach(subscription);
            }
            return Err(Failure::host(error));
        }
    };
    let operation = reservation.commit(Submitted::DisableSubscription {
        command,
        subscription,
    })?;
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
