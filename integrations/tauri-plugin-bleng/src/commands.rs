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

use bleng_host::{
    BluetoothUuid, BondProgressStep, ConnectionPriority, DeviceQueryKind, Host, NotificationEvent,
    NotificationModeRequest, OperationTerminal, PendingCommand, PendingOperation, ScanOptions,
    ScanSessionId,
};
use bleng_protocol::{
    AdapterDto, ConnectionPriorityDto, DeviceQueryKindDto, NotificationModeDto, OperationKindDto,
    ScanFilters, WriteTypeDto, base64_decode, base64_encode,
};
use tauri::State;

use crate::error::{CommandResult, Failure};
use crate::host::{HostState, ScanLane, SubscriptionEntry, require_owner};
use crate::models::{
    AdapterNextView, BondStateView, CancelView, CompanionPresenceView, ConnectionEndedView,
    ConnectionView, NotificationView, OperationView, PeripheralView, Project, ScanEventView,
    ScanStartedView, ShutdownView, StartView, SubscribedView,
};
use crate::pending::{OperationEntry, Submitted};

/// Default deadline for one BLE operation. A caller that needs a different one passes
/// `timeoutMs`; the host applies it on its own runtime, so a dropped caller never cancels work.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// Longest a scan start may take. Shorter than a generic operation: a platform that has not
/// confirmed a scan by now is not going to.
pub const SCAN_START_TIMEOUT_MS: u64 = 10_000;

// Adapter snapshots are pulled with `adapter_next`; there is no event topic.

fn timeout_of(timeout_ms: Option<u64>) -> u64 {
    timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).max(1)
}

/// One decimal wire id, parsed by the protocol's own rule (the daemon uses the same one).
fn id_arg(value: &str, field: &'static str) -> CommandResult<u64> {
    bleng_protocol::parse_id(field, value).map_err(|detail| Failure::input("invalid_id", detail))
}

/// Canonicalize a UUID list with the protocol's own rule (scan filters, device queries and
/// companion associations all answer the same sentence).
fn uuids(values: &[String]) -> CommandResult<Vec<BluetoothUuid>> {
    bleng_protocol::canonical_uuids(values).map_err(|detail| Failure::input("invalid_id", detail))
}

fn bytes_arg(value: &str) -> CommandResult<Vec<u8>> {
    base64_decode(value)
        .ok_or_else(|| Failure::input("invalid_value", "value is not canonical base64"))
}

/// Registers one plain submission and hands the window its id.
///
/// The only creator of a `{ operation }` that `wait_operation` answers: one submission path, and the
/// projection the answer needs is fixed here by the concrete operation type.
fn plain<O>(state: &HostState, command: PendingCommand<O>) -> OperationView
where
    O: OperationTerminal + PendingOperation + 'static,
    O::Output: Project,
{
    let operation = state.next_operation();
    let entry = OperationEntry::new(Arc::new(command));
    state.put_submission(operation, Submitted::Plain(entry));
    OperationView { operation }
}

/// The live owner described the way this window sees it.
fn start_view(state: &HostState, host: &Host) -> StartView {
    let capabilities = host.capabilities();
    StartView {
        platform: capabilities.platform.into(),
        contract_version: capabilities.contract_version,
        // The tracked value, not `host.adapter_snapshot()`: that one is the state at assembly
        // and would report a stale radio after a power toggle.
        adapter: state
            .adapter
            .latest()
            .unwrap_or_else(|| AdapterDto::from(host.adapter_snapshot())),
        adapter_version: state.adapter.version(),
        scanning: state.is_scanning(),
        scan_session: state.scan_session(),
        connections: state
            .links
            .live()
            .into_iter()
            .map(|connection| ConnectionView {
                connection: connection.to_string(),
            })
            .collect(),
        subscriptions: state.subscription_views(),
    }
}

// Session and adapter.

/// Resolves once an owner exists. When the plugin assembled the owner itself it exists before
/// setup finishes; on a mobile host this waits for the platform to deliver its backend.
///
/// The Android platform permissions are asked for on the first radio entry — this command or
/// `begin_scan` / `begin_connect` / `begin_auto_connect` / `begin_adapter_control` — so an app that
/// never asks for a BLE capability never sees a Bluetooth dialog.
#[tauri::command]
pub async fn initialize<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
) -> CommandResult<StartView> {
    crate::request_platform_permissions(&app);
    initialize_owner(&state).await
}

/// The body of `initialize`, for a caller that already holds the shared state (a mobile host or a
/// test), so the same code path runs outside a command.
pub(crate) async fn initialize_owner(state: &HostState) -> CommandResult<StartView> {
    let guard = state.wait_owner().await;
    let host = require_owner(&guard)?;
    Ok(start_view(state, host))
}

/// The same snapshot `initialize` returns, taken now.
#[tauri::command]
pub async fn status(state: State<'_, Arc<HostState>>) -> CommandResult<StartView> {
    let guard = state.wait_owner().await;
    let host = require_owner(&guard)?;
    Ok(start_view(&state, host))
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

/// The body of [`adapter_next`], for a Rust host that is not a webview.
pub(crate) async fn adapter_next_impl(
    state: &HostState,
    after: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<AdapterNextView> {
    let budget = timeout_of(timeout_ms);
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        // Register before reading, so a change recorded right now is not missed:
        // `notify_waiters` only wakes waiters that are already registered.
        let notice = state.adapter.notice();
        tokio::pin!(notice);
        notice.as_mut().enable();
        if let Some(adapter) = state.adapter.latest() {
            let version = state.adapter.version();
            if version > after {
                return Ok(AdapterNextView { adapter, version });
            }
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

/// Submits a radio power change. The receipt means the platform accepted the request; the adapter
/// pull reports the state it actually reached.
#[tauri::command]
pub async fn begin_adapter_control<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
    enabled: bool,
) -> CommandResult<OperationView> {
    crate::request_platform_permissions(&app);
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_set_adapter_enabled(enabled)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

// Scan.

/// Submits one scan. The confirmed session is [`wait_scan_started`]; advertisements and the lane's
/// end are pulled with [`scan_next`].
///
/// The filters reach the platform's scan predicate, never a post-filter here: a peer the radio
/// excludes is never delivered, and an unusable filter is a request error instead of an unfiltered
/// scan. `millis` is a bounded scan the plugin stops itself; `begin_scan_stop` is the open-ended
/// one.
#[tauri::command]
pub async fn begin_scan<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
    millis: Option<u64>,
    filters: Option<ScanFilters>,
) -> CommandResult<OperationView> {
    crate::request_platform_permissions(&app);
    let options: ScanOptions = filters
        .unwrap_or_default()
        .scan_options()
        .map_err(|detail| Failure::input("invalid_filter", detail.to_string()))?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    if state.is_scanning() {
        return Err(Failure::scan_active());
    }
    let handle = Arc::new(host.begin_scan(options).map_err(Failure::host)?);
    let entry = OperationEntry::new(Arc::new(handle.command()));
    let operation = state.next_operation();
    state.put_submission(
        operation,
        Submitted::ScanStart {
            entry,
            handle,
            bounded: millis,
        },
    );
    drop(guard);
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
    let submitted = state
        .submission(operation)
        .ok_or_else(|| Failure::unknown_operation(operation))?;
    let (handle, bounded) = match submitted {
        Submitted::ScanStart {
            handle, bounded, ..
        } => (handle, bounded),
        other => {
            return Err(Failure::wrong_operation(
                operation,
                other.kind(),
                "wait_scan_started",
            ));
        }
    };
    let result = handle
        .wait_started(timeout_of(timeout_ms))
        .await
        .map_err(|error| Failure::terminal(OperationKindDto::ScanStart, error));
    let session = finish_wait(&state, operation, result)?;
    state.set_scan(Arc::new(ScanLane {
        session,
        handle: Arc::clone(&handle),
    }));
    if let Some(millis) = bounded {
        spawn_bounded_stop(Arc::clone(&state), session, millis);
    }
    Ok(ScanStartedView {
        session: session.value.to_string(),
    })
}

/// Spends a submission's id once its wait is over for good.
///
/// A caller's deadline is **not** that: the operation is still in flight, so the id survives —
/// `cancel_operation` can still withdraw it, and the retry that learns the result is gone
/// (`bleng.operation_result_consumed`) is what spends it. Every other answer is a terminal, or the
/// result was already consumed, and either way the id is done.
fn finish_wait<T>(
    state: &HostState,
    operation: u64,
    result: Result<T, Failure>,
) -> Result<T, Failure> {
    match &result {
        Err(failure) if is_caller_deadline(failure) => {}
        _ => {
            state.take_submission(operation);
        }
    }
    result
}

fn is_caller_deadline(failure: &Failure) -> bool {
    failure.code == "bleng.timeout" || failure.code == "bleng.invalid_timeout"
}

/// The next scan lane item: an advertisement, the stop receipt, or the lane's own failure.
///
/// The timeout is the caller's: dropping this future never stops the scan, and a second pull
/// while one is outstanding is a typed `delivery.pull_busy` rather than two consumers on one lane.
#[tauri::command]
pub async fn scan_next(
    state: State<'_, Arc<HostState>>,
    timeout_ms: Option<u64>,
) -> CommandResult<ScanEventView> {
    let lane = state.scan_lane().ok_or_else(Failure::no_scan)?;
    let budget = timeout_of(timeout_ms);
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, lane.handle.next_event()).await {
            Err(_) => return Err(Failure::lane_timeout("scan", budget)),
            Ok(Ok(event)) => {
                if let Some(view) = ScanEventView::from_event(event) {
                    // A terminal is the end of this lane: retire it so `status` stops claiming a
                    // scan the window can no longer pull.
                    if matches!(view, ScanEventView::Ended { .. }) {
                        state.take_scan_if(lane.session);
                    }
                    return Ok(view);
                }
            }
            Ok(Err(error)) => return Err(Failure::host(error)),
        }
    }
}

/// Stops the scan `millis` asked for, but only if it is still the window's live lane.
/// The lane entry stays: a bounded stop is an end the window has to be able to *pull*, since
/// nobody called `begin_scan_stop`. `scan_next` retires the entry when it returns that terminal.
fn spawn_bounded_stop(state: Arc<HostState>, session: ScanSessionId, millis: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(millis)).await;
        let Some(lane) = state.scan_lane() else {
            return;
        };
        if lane.session != session {
            return;
        }
        let guard = state.owner().await;
        if let Some(host) = guard.as_ref() {
            let _ = host.stop_scan(lane.session, SCAN_START_TIMEOUT_MS).await;
        }
    });
}

/// Submits a stop for the window's live scan. The scan's own end is still the lane's terminal:
/// `isScanning` stays true until `scan_next` observes it, exactly as on the React Native surface.
#[tauri::command]
pub async fn begin_scan_stop(state: State<'_, Arc<HostState>>) -> CommandResult<OperationView> {
    let lane = state.scan_lane().ok_or_else(Failure::no_scan)?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host.begin_stop_scan(lane.session).map_err(Failure::host)?;
    Ok(plain(&state, command))
}

// Connections.

/// Submits a connect. The link is not up yet: [`wait_connect`] is the answer, and
/// [`cancel_operation`] may interrupt it in between.
#[tauri::command]
pub async fn begin_connect<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
    peripheral: String,
) -> CommandResult<OperationView> {
    crate::request_platform_permissions(&app);
    submit_connect(state, peripheral, false).await
}

/// Submits a standing "connect whenever the peer appears" link.
///
/// A separate verb rather than an option: the contract differs, and a platform without a native
/// equivalent refuses instead of silently connecting once.
#[tauri::command]
pub async fn begin_auto_connect<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
    peripheral: String,
) -> CommandResult<OperationView> {
    crate::request_platform_permissions(&app);
    submit_connect(state, peripheral, true).await
}

async fn submit_connect(
    state: State<'_, Arc<HostState>>,
    peripheral: String,
    auto_connect: bool,
) -> CommandResult<OperationView> {
    let peripheral = id_arg(&peripheral, "peripheral")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let handoff = if auto_connect {
        host.begin_auto_connect(peripheral)
    } else {
        host.begin_connect(peripheral)
    }
    .map_err(Failure::host)?;
    let command = Arc::new(host.bind_command(OperationKindDto::Connect, handoff.operation));
    let entry = OperationEntry::new(Arc::clone(&command));
    let operation = state.next_operation();
    state.put_submission(
        operation,
        Submitted::Connect {
            entry,
            command,
            lane: handoff.lane,
        },
    );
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
    let submitted = state
        .submission(operation)
        .ok_or_else(|| Failure::unknown_operation(operation))?;
    let (command, lane) = match submitted {
        Submitted::Connect { command, lane, .. } => (command, lane),
        other => {
            return Err(Failure::wrong_operation(
                operation,
                other.kind(),
                "wait_connect",
            ));
        }
    };
    let result = command
        .wait(timeout_of(timeout_ms))
        .await
        .map_err(|error| Failure::terminal(command.kind(), error));
    let connection = finish_wait(&state, operation, result)?;
    let id = connection.value;
    state.links.track(id);

    let state = Arc::clone(&state);
    tauri::async_runtime::spawn(async move {
        if let Ok(end) = lane.next_end().await {
            // One transition under one lock: the link stops being live and starts being answerable
            // as ended at the same instant, so no pull can observe neither state.
            state
                .links
                .record_end(id, ConnectionEndedView::new(id, end));
        }
    });
    Ok(ConnectionView {
        connection: id.to_string(),
    })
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
    let budget = timeout_of(timeout_ms);
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        // Register the waiter before reading, so an end recorded right now is not missed:
        // `notify_waiters` only wakes waiters that are already registered, and an unpolled
        // `Notified` is not one of them.
        let notice = state.links.notice();
        tokio::pin!(notice);
        notice.as_mut().enable();
        if let Some(end) = state.links.retained(connection) {
            return Ok(end);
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
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host.begin_disconnect(connection).map_err(Failure::host)?;
    Ok(plain(&state, command))
}

// GATT.

/// Submits a discovery. The session id is new on every discovery.
#[tauri::command]
pub async fn begin_discover_gatt(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_discover_gatt(connection)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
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
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_read_characteristic(connection, session, characteristic)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

#[tauri::command]
pub async fn begin_write_characteristic(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    value: String,
    write_type: WriteTypeDto,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    let bytes = bytes_arg(&value)?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_write_characteristic(
            connection,
            session,
            characteristic,
            bytes,
            write_type.into(),
        )
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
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
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_read_descriptor(connection, session, characteristic, descriptor)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// Submits a descriptor write. A receipt is not a read-back; read the descriptor to see what the
/// peer holds.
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
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_write_descriptor(connection, session, characteristic, descriptor, bytes)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// Connected RSSI is a bounded request/response, not a subscription.
#[tauri::command]
pub async fn begin_read_rssi(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host.begin_read_rssi(connection).map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// Queries the link's MTU and payload limits without asking the platform to negotiate.
#[tauri::command]
pub async fn begin_query_mtu(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host.begin_query_mtu(connection).map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// The result is the platform's snapshot after the request, never an echo of `mtu`.
#[tauri::command]
pub async fn begin_request_mtu(
    state: State<'_, Arc<HostState>>,
    connection: String,
    mtu: u16,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_request_mtu(connection, mtu)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// A successful terminal only means the platform accepted the request; no platform reports the
/// effective scheduling back.
#[tauri::command]
pub async fn begin_set_connection_priority(
    state: State<'_, Arc<HostState>>,
    connection: String,
    priority: ConnectionPriorityDto,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let priority: ConnectionPriority = priority.into();
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_set_connection_priority(connection, priority)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// Asks the platform to drop its cached topology; the engine drops its own too, so the next
/// discovery yields a new session.
#[tauri::command]
pub async fn begin_gatt_cache_refresh(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_refresh_gatt_cache(connection)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

// Bonding.

/// Submits a bond. Interim platform states are pulled with [`bond_next`]; the receipt is
/// [`wait_operation`].
#[tauri::command]
pub async fn begin_bond(
    state: State<'_, Arc<HostState>>,
    connection: String,
    pin: Option<String>,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let pending = host.begin_bond(connection, pin).map_err(Failure::host)?;
    let operation = state.next_operation();
    state.put_bond_lane(operation, pending.progress);
    state.put_submission(
        operation,
        Submitted::Plain(OperationEntry::new(Arc::new(pending.command))),
    );
    Ok(OperationView { operation })
}

/// Submits the reverse bond direction. Success is the platform-reported `none` state.
#[tauri::command]
pub async fn begin_remove_bond(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let pending = host.begin_remove_bond(connection).map_err(Failure::host)?;
    let operation = state.next_operation();
    state.put_bond_lane(operation, pending.progress);
    state.put_submission(
        operation,
        Submitted::Plain(OperationEntry::new(Arc::new(pending.command))),
    );
    Ok(OperationView { operation })
}

/// The next bond progress step.
///
/// Progress is observation only: the terminal receipt stays on [`wait_operation`], so `ended` here
/// never replaces it. A terminal step retires the lane; a lane that ended or failed is a typed
/// `Failure` (`bond.ended` / `bond.failed`) and the caller should stop pulling.
#[tauri::command]
pub async fn bond_next(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<BondStateView> {
    let lane = state.bond_lane(operation).ok_or_else(|| {
        Failure::operation(
            "wrong_operation",
            format!("operation {operation} has no bond progress lane"),
        )
    })?;
    let budget = timeout_of(timeout_ms);
    let step = tokio::time::timeout(Duration::from_millis(budget), lane.next_state())
        .await
        .map_err(|_| Failure::lane_timeout("bond", budget))?
        .map_err(Failure::bond_delivery)?;
    match step {
        BondProgressStep::State { state: bond, ended } => {
            if ended {
                state.retire_bond_lane(operation);
            }
            Ok(BondStateView {
                state: bond.into(),
                ended,
            })
        }
        BondProgressStep::End(end) => {
            state.retire_bond_lane(operation);
            Err(Failure::operation("bond.ended", format!("{end:?}")))
        }
        BondProgressStep::Failed(error) => {
            state.retire_bond_lane(operation);
            Err(Failure::operation("bond.failed", error.message))
        }
    }
}

// Inventory and companion association.

/// Submits a read-only system inventory query. Records are not connectable capabilities; adopt a
/// key with [`adopt_peripheral`] to address one.
#[tauri::command]
pub async fn begin_device_query(
    state: State<'_, Arc<HostState>>,
    kind: DeviceQueryKindDto,
    services: Option<Vec<String>>,
) -> CommandResult<OperationView> {
    let kind: DeviceQueryKind = kind.into();
    let services = uuids(&services.unwrap_or_default())?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_query_devices(kind, services)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// Adopts one inventory key as an addressable peripheral.
///
/// Nothing is connected here — the returned id submits a normal `begin_connect`. The key is an
/// owner-scoped identity, so a backend that never allocated it refuses the connect.
#[tauri::command]
pub async fn adopt_peripheral(key: String) -> CommandResult<PeripheralView> {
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
pub async fn adopt_platform(
    state: State<'_, Arc<HostState>>,
    platform_id: String,
) -> CommandResult<OperationView> {
    if platform_id.trim().is_empty() {
        return Err(Failure::input(
            "invalid_platform_id",
            "the platform identity is empty",
        ));
    }
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_adopt_platform(platform_id)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// Submits one companion-device association. A platform without a companion model refuses with a
/// typed failure, never a silent no-op.
#[tauri::command]
pub async fn begin_companion_association(
    state: State<'_, Arc<HostState>>,
    service_uuids: Option<Vec<String>>,
    display_name: Option<String>,
) -> CommandResult<OperationView> {
    let service_uuids = uuids(&service_uuids.unwrap_or_default())?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_associate_companion(service_uuids, display_name)
        .map_err(Failure::host)?;
    Ok(plain(&state, command))
}

/// Opens the window's companion-presence lane. Presence is an association fact, not a link, and the
/// lane reports transitions observed after it was installed.
#[tauri::command]
pub async fn begin_companion_presence(state: State<'_, Arc<HostState>>) -> CommandResult<()> {
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let handoff = host.begin_companion_presence().map_err(Failure::host)?;
    state.set_companion_presence(handoff.delivery);
    Ok(())
}

/// The next companion-presence transition.
#[tauri::command]
pub async fn companion_presence_next(
    state: State<'_, Arc<HostState>>,
    timeout_ms: Option<u64>,
) -> CommandResult<CompanionPresenceView> {
    let lane = state
        .companion_presence()
        .ok_or_else(Failure::no_companion_presence)?;
    let budget = timeout_of(timeout_ms);
    tokio::time::timeout(Duration::from_millis(budget), lane.next_event())
        .await
        .map_err(|_| Failure::lane_timeout("companion_presence", budget))?
        .map(CompanionPresenceView::from)
        .map_err(Failure::companion_presence_delivery)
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
    mode: NotificationModeDto,
) -> CommandResult<OperationView> {
    let connection_id = id_arg(&connection, "connection")?;
    let session_id = id_arg(&session, "session")?;
    let characteristic_id = id_arg(&characteristic, "characteristic")?;
    let mode: NotificationModeRequest = mode.into();
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let handoff = host
        .begin_notifications(connection_id, session_id, characteristic_id, mode)
        .map_err(Failure::host)?;
    let command = Arc::new(host.bind_command(OperationKindDto::Subscribe, handoff.operation));
    let entry = OperationEntry::new(Arc::clone(&command));
    let operation = state.next_operation();
    state.put_submission(
        operation,
        Submitted::Subscription {
            entry,
            command,
            delivery: handoff.delivery,
        },
    );
    Ok(OperationView { operation })
}

/// Consumes an enable-subscription: the platform's mode, plus the lane registered with the
/// submission, so a value the peer sent while this wait was pending is already readable.
#[tauri::command]
pub async fn wait_subscription_enabled(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<SubscribedView> {
    let submitted = state
        .submission(operation)
        .ok_or_else(|| Failure::unknown_operation(operation))?;
    let (command, delivery) = match submitted {
        Submitted::Subscription {
            command, delivery, ..
        } => (command, delivery),
        other => {
            return Err(Failure::wrong_operation(
                operation,
                other.kind(),
                "wait_subscription_enabled",
            ));
        }
    };
    let result = command
        .wait(timeout_of(timeout_ms))
        .await
        .map_err(|error| Failure::terminal(command.kind(), error));
    let subscription = finish_wait(&state, operation, result)?;
    let id = subscription.subscription.value;
    state.track_subscription(
        id,
        SubscriptionEntry {
            actual_mode: subscription.actual_mode.map(crate::models::resolve_mode),
            delivery,
        },
    );
    Ok(SubscribedView::from(subscription))
}

/// The next item on one subscription's lane: a value or the subscription's end.
///
/// A terminal is retained: the same end comes back until the caller retires the subscription
/// with `begin_disable_subscription`, so a reader that missed it does not lose it.
#[tauri::command]
pub async fn subscription_next(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    subscription: String,
    characteristic: String,
    timeout_ms: Option<u64>,
) -> CommandResult<NotificationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "subscription session")?;
    let subscription = id_arg(&subscription, "subscription")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    let entry = state
        .subscription(subscription)
        .ok_or_else(|| Failure::no_subscription(subscription))?;
    let budget = timeout_of(timeout_ms);
    let event = match tokio::time::timeout(
        Duration::from_millis(budget),
        entry.delivery.next_event(),
    )
    .await
    {
        Err(_) => return Err(Failure::lane_timeout("subscription", budget)),
        Ok(Ok(event)) => event,
        Ok(Err(error)) => return Err(Failure::notification_delivery(error)),
    };
    Ok(match event {
        NotificationEvent::Value { value } => NotificationView::Value {
            connection: connection.to_string(),
            session: session.to_string(),
            subscription: subscription.to_string(),
            characteristic: characteristic.to_string(),
            value: base64_encode(&value),
        },
        NotificationEvent::Ended(end) => NotificationView::Ended {
            connection: connection.to_string(),
            session: session.to_string(),
            subscription: subscription.to_string(),
            reason: bleng_host::notification_end_reason(end.reason),
        },
    })
}

/// Submits a disable for a subscription this window opened. The subscription lane reports its own
/// end; a receipt is not proof the peer stopped sending.
#[tauri::command]
pub async fn begin_disable_subscription(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    subscription: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let subscription = id_arg(&subscription, "subscription")?;
    let guard = state.owner().await;
    let host = require_owner(&guard)?;
    let command = host
        .begin_disable_notifications(connection, session, subscription)
        .map_err(Failure::host)?;
    state.take_subscription(subscription);
    Ok(plain(&state, command))
}

// The two generic exits every submission shares.

/// Consumes the terminal of any plain submission: a read's bytes, a discovery's topology, an MTU
/// snapshot, a bond receipt, an empty acknowledgement.
///
/// A submission bound to a lane (connect, scan start, subscription enable) is answered by its own
/// `wait_*`, which is also where that lane is installed; asking here is a typed
/// `wrong_operation`, never a half-installed lane.
#[tauri::command]
pub async fn wait_operation(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<serde_json::Value> {
    let submitted = state
        .submission(operation)
        .ok_or_else(|| Failure::unknown_operation(operation))?;
    let entry = match submitted {
        Submitted::Plain(entry) => entry,
        other => {
            return Err(Failure::wrong_operation(
                operation,
                other.kind(),
                "waitable by wait_operation",
            ));
        }
    };
    let result = entry.pending.wait(timeout_of(timeout_ms)).await;
    finish_wait(&state, operation, result)
}

/// Requests cancellation of a submitted operation. The receipt's `outcome` is the platform's typed
/// answer; only `requested` means the request was delivered. The operation's own terminal still
/// follows, and nothing is rolled back.
#[tauri::command]
pub async fn cancel_operation(
    state: State<'_, Arc<HostState>>,
    operation: u64,
) -> CommandResult<CancelView> {
    let pending = state
        .pending(operation)
        .ok_or_else(|| Failure::unknown_operation(operation))?;
    let outcome = pending.cancel().await?;
    Ok(CancelView::new(outcome))
}
