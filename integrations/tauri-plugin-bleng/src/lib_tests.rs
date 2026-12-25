//! Offline command and lifecycle tests use the plugin setup and managed state with MockRuntime.
//! They do not exercise a webview, ACL resolution or the radio.

use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use bleng_core::{
    AdapterSnapshot, AdapterState, AuthorizationState, Platform, PlatformErrorDetails, ScanState,
};
use serde_json::Value as Json;
use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};
use tauri::{AppHandle, Manager, State};

use super::*;
use crate::commands;
use crate::host::HostState;

#[path = "notification_tests.rs"]
mod notification_tests;

/// How long a lane may take to produce its next item before the test calls it a hang.
const WAIT: Duration = Duration::from_secs(10);

type TestApp = tauri::App<MockRuntime>;

/// The fake backend's one peer, its service, characteristic and descriptor. These are the ids
/// `testkits/bleng-testkit`'s `environment` half publishes; a change there must change this test.
const PEER: &str = "1";
const CHARACTERISTIC: &str = "2";
const REFUSING_PEER: &str = "96";
const BLOCKED_PEER: &str = "98";
/// The fake's peer that drops its own link inside the connect.
const FLAKY_PEER: &str = "99";
/// The fake's one descriptor: the characteristic's own CCCD, which a subscription flips.
const DESCRIPTOR: &str = "3";

fn assembled() -> TestApp {
    mock_builder()
        .plugin(init(BackendChoice::InMemory))
        .build(mock_context(noop_assets()))
        .expect("the plugin installs a BLE owner")
}

fn state(app: &TestApp) -> State<'_, Arc<HostState>> {
    app.state::<Arc<HostState>>()
}

fn handle(app: &TestApp) -> AppHandle<MockRuntime> {
    app.handle().clone()
}

/// A view as the window sees it: the same serialization the invoke boundary performs.
fn json<T: serde::Serialize>(value: &T) -> Json {
    serde_json::to_value(value).expect("a view serializes")
}

fn block<T>(future: impl std::future::Future<Output = T>) -> T {
    tauri::async_runtime::block_on(future)
}

/// Connects to the fake's only peer and returns its connection id.
fn link(app: &TestApp) -> String {
    let operation = block(commands::begin_connect(state(app), PEER.to_owned()))
        .expect("the fake accepts a connect")
        .operation;
    block(commands::wait_connect(state(app), operation, Some(5_000)))
        .expect("the fake confirms the link")
        .connection
}

/// Consumes a plain submission and returns the answer the window would read.
///
/// This is the shape every non-lane operation has now: submit, then one `wait_operation`.
fn terminal(app: &TestApp, submitted: OperationView) -> Json {
    block(commands::wait_operation(
        state(app),
        submitted.operation,
        Some(5_000),
    ))
    .expect("the fake reaches a terminal")
}

/// Submits a scan and consumes its start, returning the confirmed session.
fn scan(app: &TestApp, millis: Option<u64>) -> String {
    let submitted =
        block(commands::begin_scan(state(app), millis, None)).expect("the fake accepts a scan");
    block(commands::wait_scan_started(
        state(app),
        submitted.operation,
        Some(5_000),
    ))
    .expect("the fake confirms the scan")
    .session
}

/// Submits a stop for the window's live scan and waits for the receipt.
fn stop_scan(app: &TestApp) {
    let submitted = block(commands::begin_scan_stop(state(app), None))
        .expect("a scan lane is open in this window");
    terminal(app, submitted);
}

/// Submits a disconnect and waits for its receipt.
fn disconnect(app: &TestApp, connection: &str) {
    let submitted = block(commands::begin_disconnect(
        state(app),
        connection.to_owned(),
    ))
    .expect("the fake accepts a disconnect");
    terminal(app, submitted);
}

/// Pulls the lane until its terminal, which is also what retires it.
fn drain_scan(app: &TestApp) -> Json {
    for _ in 0..20 {
        let item =
            json(&block(commands::scan_next(state(app), None, Some(1_000))).expect("a lane item"));
        if item["kind"] == "ended" {
            return item;
        }
    }
    panic!("the scan lane never reported its end");
}

#[test]
fn initialize_reports_the_live_owner() {
    let app = assembled();
    let start = block(commands::initialize(state(&app))).expect("the owner is live");
    assert_eq!(
        start.platform.to_string(),
        "test",
        "the fake reports the test platform"
    );
    assert!(matches!(start.scan, ScanState::Idle));
    assert!(start.connections.is_empty());
    assert!(start.subscriptions.is_empty());
    assert!(
        ["poweredOn", "poweredOff", "unavailable", "unknown"]
            .contains(&start.adapter.state.to_string().as_str()),
        "the adapter state is one of the contract's labels: {}",
        start.adapter.state
    );
}

#[test]
fn status_reports_the_adapter_the_owner_last_observed() {
    let app = assembled();
    // `initialize` powers the fake radio on, so assembly's seed is `poweredOn`.
    let start = block(commands::status(state(&app))).expect("status is available");
    assert_eq!(
        start.adapter.state.to_string(),
        "poweredOn",
        "the fake starts powered on"
    );

    let mut updated = start.adapter.clone();
    updated.state = bleng_core::AdapterState::PoweredOff;
    state(&app).adapter.track(&updated);

    let after = block(commands::status(state(&app))).expect("status after adapter update");
    assert_eq!(after.adapter.state.to_string(), "poweredOff");
    assert!(after.adapter_version > start.adapter_version);
}

#[test]
fn permissions_answer_in_the_adapters_own_vocabulary() {
    let app = assembled();
    // The in-memory owner authorizes its radio, so both commands answer the same word here; what
    // this pins is the shape (one field) and that neither needs a submission or a wait.
    for view in [
        block(commands::check_permissions(handle(&app), state(&app))).expect("check is available"),
        block(commands::request_permissions(handle(&app), state(&app))).expect("request resolves"),
    ] {
        let label = serde_json::to_value(view).expect("the answer serializes");
        assert_eq!(label["state"], "authorized");
    }
}

#[test]
fn a_scan_pulls_advertisements_from_its_lane() {
    let app = assembled();
    let session = scan(&app, None);

    let advertisement = json(
        &block(commands::scan_next(
            state(&app),
            Some(session.clone()),
            Some(5_000),
        ))
        .expect("the lane delivers the peer's advertisement"),
    );
    assert_eq!(advertisement["kind"], "advertisement");
    assert_eq!(advertisement["peripheral"], PEER);
    assert_eq!(advertisement["name"], "FakePeripheral");
    let status = block(commands::status(state(&app))).expect("status is available while scanning");
    assert!(
        matches!(status.scan, ScanState::Active { .. }),
        "the live scan and its session are one value"
    );
    assert!(!session.is_empty());

    stop_scan(&app);

    // The stop receipt is not the lane's terminal: the scan stays `active` until the window
    // observes the end, exactly as the React Native surface reports it.
    let status =
        block(commands::status(state(&app))).expect("status is available after the stop receipt");
    assert!(matches!(status.scan, ScanState::Active { .. }));
    let ended = drain_scan(&app);
    assert_eq!(ended["kind"], "ended");
    assert_eq!(ended["reason"], "requested");
    assert!(ended.get("failure").is_none());
    assert_eq!(ended.get("error"), Some(&Json::Null));

    // The observed terminal retires the lane, so nothing can pull it twice.
    assert_eq!(
        block(commands::scan_next(state(&app), None, Some(1_000)))
            .expect_err("a stopped scan has no lane")
            .code,
        "no_scan"
    );
    let status = block(commands::status(state(&app))).expect("status is available after a scan");
    assert!(matches!(status.scan, ScanState::Idle));
}

#[test]
fn failed_scan_end_preserves_the_operation_failure_and_platform_details() {
    use bleng::lanes::ScanEvent;
    use bleng_core::{BleErrorCategory, BleEventError, ScanSessionId, ScanStopResult};

    let error = BleEventError {
        category: BleErrorCategory::AdapterUnavailable,
        message: "scanner unavailable".to_owned(),
        platform_details: Some(Box::new(PlatformErrorDetails {
            platform: Platform::Android,
            code: Some("3".to_owned()),
            name: Some("SCAN_FAILED_INTERNAL_ERROR".to_owned()),
            message: None,
            status: Some(3),
            att_code: None,
        })),
    };
    let event = ScanEvent::Stopped {
        scan_id: ScanSessionId { value: 42 },
        result: ScanStopResult::Err { error },
    };
    let ended = json(&ScanEventView::try_from(event).expect("a scan failure is a lane item"));
    assert_eq!(ended["kind"], "ended");
    assert_eq!(ended["session"], "42");
    assert_eq!(ended["reason"], "failed");
    let failure = &ended["failure"];
    assert_eq!(failure["domain"], "operation");
    assert_eq!(failure["code"], "ble.adapter_unavailable");
    assert_eq!(failure["message"], "scanner unavailable");
    assert_eq!(failure["platform"]["platform"], "android");
    assert_eq!(failure["platform"]["name"], "SCAN_FAILED_INTERNAL_ERROR");
    assert_eq!(failure["platform"]["status"], 3);
    assert_eq!(ended["error"], failure["message"]);
}

#[test]
fn bounded_scan_stops_before_its_start_receipt_is_claimed() {
    let app = assembled();
    let start = block(commands::begin_scan(state(&app), Some(30), None)).unwrap();
    let submission = state(&app)
        .submission_or_unknown(start.operation)
        .unwrap()
        .into_scan_start()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !submission.delivery.is_native_ended() {
        assert!(
            std::time::Instant::now() < deadline,
            "bounded scan still running without wait_scan_started"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        Some(1_000),
    ))
    .unwrap();
    assert_eq!(drain_scan(&app)["session"], started.session);
    let spent = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        None,
    ))
    .unwrap_err();
    assert_eq!(spent.code, "unknown_operation");
    assert_resource_zero(&app);
}

#[test]
fn bounded_scan_keeps_unclaimed_control_and_single_waiter() {
    let app = assembled();
    let host = state(&app);
    let start = block(commands::begin_scan(state(&app), Some(86_400_000), None)).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while host.pending_scan_session().is_none() {
        assert!(std::time::Instant::now() < deadline, "scan did not start");
        std::thread::yield_now();
    }
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 0);
    let busy = block(commands::begin_scan(state(&app), Some(30), None)).unwrap_err();
    assert_eq!(busy.code, "scan_active");

    let (primary, _) = host
        .begin_wait_matching(start.operation, "wait_scan_started", |submitted| {
            submitted.into_scan_start()
        })
        .unwrap();
    let second = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        None,
    ))
    .unwrap_err();
    assert_eq!(second.code, "bleng.operation_result_consumed");
    let cancel = block(commands::cancel_operation(state(&app), start.operation)).unwrap();
    assert_eq!(cancel.outcome, bleng_core::CancelOutcome::AlreadyTerminal);
    drop(primary);

    stop_scan(&app);
    let started = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        None,
    ))
    .unwrap();
    assert_eq!(drain_scan(&app)["session"], started.session);
    assert_resource_zero(&app);
}

/// A bounded scan ends without anybody calling `begin_scan_stop`, so its terminal has to be
/// *pullable*.
#[test]
fn a_bounded_scan_reports_its_end_through_the_lane() {
    let app = assembled();
    scan(&app, Some(30));

    let mut ended = false;
    for _ in 0..20 {
        match block(commands::scan_next(state(&app), None, Some(1_000))) {
            Ok(view) if json(&view)["kind"] == "ended" => {
                ended = true;
                break;
            }
            Ok(_) => continue,
            Err(error) => panic!("the lane failed before its terminal: {}", error.message),
        }
    }
    assert!(ended, "a bounded scan must report its own end");
    let status = block(commands::status(state(&app))).expect("status is available");
    assert!(
        matches!(status.scan, ScanState::Idle),
        "an observed terminal retires the lane"
    );
}

#[test]
fn a_second_scan_is_refused_while_one_is_open() {
    let app = assembled();
    scan(&app, None);
    let refusal =
        block(commands::begin_scan(state(&app), None, None)).expect_err("one scan lane per window");
    assert_eq!(refusal.code, "scan_active");
    assert_eq!(refusal.domain, FailureDomain::Submission);
    stop_scan(&app);
    // Drain the lane's terminal so the entry retires, then the window owns no scan at all.
    drain_scan(&app);
    let no_lane = block(commands::begin_scan_stop(state(&app), None))
        .expect_err("already stopped and observed");
    assert_eq!(no_lane.code, "no_scan");
}

#[test]
fn a_connect_is_an_operation_whose_terminal_is_the_link() {
    let app = assembled();
    let connection = link(&app);
    assert_eq!(connection, PEER);
    let status = block(commands::status(state(&app))).expect("status is available");
    assert_eq!(status.connections.len(), 1);
    assert_eq!(status.connections[0].connection, connection);

    disconnect(&app, &connection);
    // A live link is retired by the lane's end, which the watcher records; a pull issued now
    // waits for that fact rather than reading the link as unknown.
    block(commands::connection_end(
        state(&app),
        connection.clone(),
        Some(5_000),
    ))
    .expect("the end follows the disconnect");
    assert!(
        block(commands::status(state(&app)))
            .expect("status is available")
            .connections
            .is_empty()
    );
}

#[test]
fn gatt_io_and_a_subscription_round_trip() {
    let app = assembled();
    let connection = link(&app);

    let gatt = terminal(
        &app,
        block(commands::begin_discover_gatt(
            state(&app),
            connection.clone(),
        ))
        .expect("the fake submits a discovery"),
    );
    assert_eq!(
        gatt["services"].as_array().expect("services").len(),
        1,
        "one service in the fake"
    );
    let characteristic = &gatt["services"][0]["characteristics"][0];
    assert_eq!(characteristic["id"], CHARACTERISTIC);
    assert_eq!(characteristic["properties"]["readable"], true);
    let session = gatt["session"].as_str().expect("a session id").to_owned();

    let read = terminal(
        &app,
        block(commands::begin_read_characteristic(
            state(&app),
            connection.clone(),
            session.clone(),
            CHARACTERISTIC.to_owned(),
        ))
        .expect("the fake submits a read"),
    );
    assert_eq!(read["value"], bleng_core::base64_encode(b"hello"));

    terminal(
        &app,
        block(commands::begin_write_characteristic(
            state(&app),
            connection.clone(),
            session.clone(),
            CHARACTERISTIC.to_owned(),
            bleng_core::base64_encode(b"world"),
            bleng_core::WriteType::WithResponse,
        ))
        .expect("the fake submits a write"),
    );
    let reread = terminal(
        &app,
        block(commands::begin_read_characteristic(
            state(&app),
            connection.clone(),
            session.clone(),
            CHARACTERISTIC.to_owned(),
        ))
        .expect("the fake submits the second read"),
    );
    assert_eq!(reread["value"], bleng_core::base64_encode(b"world"));

    let enabled = block(commands::begin_subscription(
        state(&app),
        connection.clone(),
        session.clone(),
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .expect("the fake submits the subscription")
    .operation;
    let subscribed = block(commands::wait_subscription_enabled(
        state(&app),
        enabled,
        Some(5_000),
    ))
    .expect("the fake confirms the subscription");
    assert_eq!(
        subscribed
            .actual_mode
            .map(|mode| mode.to_string())
            .as_deref(),
        Some("notification")
    );

    let value = json(
        &block(commands::subscription_next(
            state(&app),
            subscribed.subscription.clone(),
            Some(5_000),
        ))
        .expect("the lane delivers the peer's value"),
    );
    assert_eq!(value["kind"], "value");
    assert_eq!(value["subscription"], subscribed.subscription.as_str());
    assert_eq!(value["value"], bleng_core::base64_encode(b"notify"));
    // The answer's ids come from the lane's own record, so a window never has to repeat them.
    assert_eq!(value["connection"], connection.as_str());
    assert_eq!(value["session"], session.as_str());

    terminal(
        &app,
        block(commands::begin_disable_subscription(
            state(&app),
            subscribed.subscription.clone(),
        ))
        .expect("the fake submits a disable"),
    );

    assert_eq!(
        block(commands::subscription_next(
            state(&app),
            subscribed.subscription.clone(),
            Some(1_000),
        ))
        .expect_err("a disabled subscription has no lane")
        .code,
        "no_subscription"
    );

    let rssi = terminal(
        &app,
        block(commands::begin_read_rssi(state(&app), connection.clone()))
            .expect("the fake submits an RSSI read"),
    );
    assert_eq!(rssi.as_i64(), Some(-50));

    let devices = terminal(
        &app,
        block(commands::begin_device_query(
            state(&app),
            bleng_core::DeviceQueryKind::Connected,
            None,
        ))
        .expect("the fake submits an inventory query"),
    );
    assert_eq!(devices.as_array().expect("records").len(), 1);
    assert_eq!(devices[0]["connected"], true);
}

#[test]
/// A peer may drop the link the instant the connect confirms (the fake models exactly that with
/// peer `99`). The connect receipt is the only way to name the link, so the end can never be
/// observed without the id it belongs to; that id is then readable as its retained end.
fn a_link_that_dies_immediately_still_yields_its_id_before_its_end() {
    let app = assembled();
    let operation = block(commands::begin_connect(state(&app), FLAKY_PEER.to_owned()))
        .expect("the fake accepts a connect")
        .operation;
    let connection = block(commands::wait_connect(state(&app), operation, Some(5_000)))
        .expect("the fake confirms the link before dropping it")
        .connection;

    let end = block(commands::connection_end(
        state(&app),
        connection.clone(),
        Some(5_000),
    ))
    .expect("the end is retained for the link the receipt named");
    assert_eq!(end.connection, connection);
}

/// An end that happened while nothing was listening is retained, so a pull still answers it —
/// the React Native adapter's `awaitEnd` shape.
#[test]
fn the_end_is_retained_for_a_window_that_missed_it() {
    let app = assembled();
    let connection = link(&app);
    disconnect(&app, &connection);

    // The end watcher owns the live→ended transition: the disconnect receipt must not retire the
    // link itself, or a caller could observe "not live and no end" in the window between the two.
    let first = block(commands::connection_end(
        state(&app),
        connection.clone(),
        Some(5_000),
    ))
    .expect("the retained end answers immediately")
    .reason
    .to_string();
    assert_eq!(first, "requested");
    // Retained: the same answer again, not a timeout.
    let second = json(
        &block(commands::connection_end(
            state(&app),
            connection.clone(),
            Some(1_000),
        ))
        .expect("a second pull reads the same retained end"),
    );
    assert_eq!(second["reason"], "requested");
    assert_eq!(second["connection"], connection.as_str());
}

/// The window's bookkeeping must never expose "not live and no end": a pull issued the instant
/// the disconnect is confirmed reads the end, never `unknown_connection`. That window existed when
/// `disconnect` retired the live id while the watcher had not yet retained the end, so this repeats
/// the pair enough times to hit it again if it comes back.
#[test]
fn a_pull_right_after_disconnect_never_reads_the_link_as_unknown() {
    let app = assembled();
    for _ in 0..50 {
        let connection = link(&app);
        disconnect(&app, &connection);
        let end = block(commands::connection_end(
            state(&app),
            connection.clone(),
            Some(5_000),
        ))
        .expect("the confirmed disconnect is already answerable");
        assert_eq!(end.reason.to_string(), "requested");
        assert_eq!(end.connection, connection);
    }
}

/// On a live link the pull waits for the end instead of failing, and the end is what it returns.
#[test]
fn connection_end_waits_for_a_live_link() {
    let app = assembled();
    let connection = link(&app);
    let handle = handle(&app);
    let pulled = connection.clone();
    let (sender, receiver) = channel();
    tauri::async_runtime::spawn(async move {
        let answer = commands::connection_end(handle.state(), pulled, Some(10_000)).await;
        let _ = sender.send(answer.map(|end| end.reason.to_string()));
    });

    // The link is still up and nothing has ended: the pull is waiting, not refusing.
    assert!(matches!(
        receiver.recv_timeout(Duration::from_millis(200)),
        Err(RecvTimeoutError::Timeout)
    ));

    disconnect(&app, &connection);

    let answered = receiver.recv_timeout(WAIT).expect("the pull settles");
    assert_eq!(answered.expect("the pull returns the end"), "requested");
}

#[test]
fn an_unknown_connection_is_a_typed_failure() {
    let app = assembled();
    let refusal = block(commands::connection_end(
        state(&app),
        "999".to_owned(),
        Some(10),
    ))
    .expect_err("no such link");
    assert_eq!(refusal.code, "unknown_connection");
}

#[test]
fn an_unknown_operation_is_a_typed_failure() {
    let app = assembled();
    let refusal =
        block(commands::cancel_operation(state(&app), 999_999)).expect_err("no such operation");
    assert_eq!(refusal.code, "unknown_operation");
    let wait = block(commands::wait_connect(state(&app), 999_999, Some(10)))
        .expect_err("no such operation");
    assert_eq!(wait.code, "unknown_operation");
}

#[test]
fn cancel_reaches_a_pending_connect() {
    let app = assembled();
    let operation = block(commands::begin_connect(
        state(&app),
        BLOCKED_PEER.to_owned(),
    ))
    .expect("the fake accepts the submission")
    .operation;
    let cancelled =
        block(commands::cancel_operation(state(&app), operation)).expect("the fake accepts cancel");
    assert_eq!(cancelled.outcome, bleng_core::CancelOutcome::Requested);
    // The terminal still follows, and it is a failure: cancelling promises no rollback.
    let terminal = block(commands::wait_connect(state(&app), operation, Some(5_000)))
        .expect_err("a cancelled connect never reports a link");
    // The engine's own taxonomy, not a Tauri-only one: the React Native bridge reports the same
    // domain and code for the same terminal.
    assert_eq!(terminal.domain, FailureDomain::Operation);
    assert_eq!(terminal.code, "bleng.cancelled");
    assert!(
        block(commands::status(state(&app)))
            .expect("status is available")
            .connections
            .is_empty()
    );
}

#[test]
fn shutdown_retires_the_owner_once() {
    assert_clean_retirement(assembled());

    let disconnected = assembled();
    let connection = link(&disconnected);
    disconnect(&disconnected, &connection);
    assert_clean_retirement(disconnected);

    let live = assembled();
    link(&live);
    assert_clean_retirement(live);
}

fn assert_clean_retirement(app: TestApp) {
    let retired = block(super::shutdown(&handle(&app))).expect("the owner retires");
    assert_eq!(retired.get("callbacks"), Some(&0));
    bleng::verify_resource_zero(&retired).expect("all counters must be zero");
    let again = block(super::shutdown(&handle(&app))).expect("a second shutdown is a no-op");
    assert_eq!(
        again, retired,
        "a redundant shutdown repeats the retirement evidence instead of an empty map"
    );
    let refusal = block(commands::status(state(&app))).expect_err("the owner is gone");
    assert_eq!(refusal.code, "bleng.closed");
}

/// A retired window answers the lifecycle fact, not a bookkeeping one: the submission is gone, but
/// `unknown_operation` would blame the id instead of the shutdown.
#[test]
fn waiting_on_a_submission_after_retirement_is_bleng_closed() {
    let app = assembled();
    let submitted = block(commands::begin_device_query(
        state(&app),
        bleng_core::DeviceQueryKind::Connected,
        None,
    ))
    .expect("the fake accepts a device query");
    block(commands::shutdown(state(&app))).expect("the owner retires");

    let waited = block(commands::wait_operation(
        state(&app),
        submitted.operation,
        Some(50),
    ))
    .expect_err("no terminal can arrive after retirement");
    assert_eq!(waited.code, "bleng.closed");

    let cancelled = block(commands::cancel_operation(state(&app), submitted.operation))
        .expect_err("no platform is left to accept a cancel");
    assert_eq!(cancelled.code, "bleng.closed");
}

/// Guest-js pins the same names. A rename on either side fails here instead of in a window, and a
/// window that fails looks exactly like a radio that failed.
#[test]
fn the_command_surface_is_pinned() {
    assert_eq!(PLUGIN_NAME, "bleng");
    let names: Vec<&str> = commands().collect();
    assert_eq!(names.len(), 47);
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "no duplicate command names");
    for required in [
        "status",
        "adapter_next",
        "connection_end",
        "gatt_invalidated",
        "scan_next",
        "scan_next_batch",
        "detach_scan",
        "subscription_next",
        "subscription_next_batch",
        "detach_subscription",
        "detach_companion_presence",
    ] {
        assert!(names.contains(&required), "`{required}` must stay exported");
    }
    for command in names {
        assert!(
            command
                .chars()
                .all(|character| character.is_ascii_lowercase() || character == '_'),
            "`{command}` must be a snake_case command name"
        );
    }
}

/// The adapter is a state, so the pull answers with the latest snapshot and its version. A caller
/// that passes the last version back never misses a change and never needs a private queue.
///
/// A bare state, not an installed plugin: the plugin also runs a pump that feeds this same watch
/// from the owner's adapter lane, and a test that writes to it would race that pump.
#[test]
fn adapter_next_reports_the_latest_snapshot_with_its_version() {
    let (bleng, capabilities) = block(assemble_owner(BackendChoice::InMemory, &Default::default()))
        .expect("the in-memory owner assembles");
    let state = HostState::new(bleng, capabilities);

    let first = block(commands::adapter_next_impl(&state, 0, Some(5_000)))
        .expect("the seeded snapshot is readable");
    assert!(first.version >= 1);

    let changed = AdapterSnapshot {
        state: AdapterState::PoweredOff,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: None,
    };
    state.adapter.track(&changed);

    let second = block(commands::adapter_next_impl(
        &state,
        first.version,
        Some(5_000),
    ))
    .expect("the recorded change is readable");
    assert!(second.version > first.version);
    assert_eq!(json(&second.adapter)["state"], "poweredOff");

    let idle = block(commands::adapter_next_impl(&state, u64::MAX, Some(50)))
        .expect_err("no version can exceed u64::MAX");
    assert_eq!(idle.code, "bleng.timeout");
}

/// Retirement is terminal, so a watcher stops instead of retrying an owner that is gone.
#[test]
fn adapter_next_ends_when_the_owner_retires() {
    let app = assembled();
    block(commands::shutdown(state(&app))).expect("the fake retires");
    let retired = block(commands::adapter_next(state(&app), u64::MAX, Some(5_000)))
        .expect_err("retirement is terminal");
    assert_eq!(retired.code, "bleng.closed");
}

// The fake publishes one descriptor (the characteristic's own CCCD) and a 517-byte MTU ceiling;
// `testkits/bleng-testkit`'s `environment` half is the source of both ids.

/// A fresh GATT session for one link, which is what every attribute command needs.
fn session_of(app: &TestApp, connection: &str) -> String {
    let gatt = terminal(
        app,
        block(commands::begin_discover_gatt(
            state(app),
            connection.to_owned(),
        ))
        .expect("the fake submits a discovery"),
    );
    gatt["session"].as_str().expect("a session id").to_owned()
}

fn subscribe_on(app: &TestApp, connection: &str, session: &str) -> String {
    let op = block(commands::begin_subscription(
        state(app),
        connection.to_owned(),
        session.to_owned(),
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .unwrap();
    block(commands::wait_subscription_enabled(
        state(app),
        op.operation,
        None,
    ))
    .unwrap()
    .subscription
}

// Leave the disable receipt unclaimed in the window. A successful RSSI round trip on the
// same connection is a FIFO barrier for the in-memory backend.
fn disable_before_gatt_change(
    app: &TestApp,
    connection: &str,
    subscription: &str,
) -> OperationView {
    let disable = block(commands::begin_disable_subscription(
        state(app),
        subscription.to_owned(),
    ))
    .unwrap();
    terminal(
        app,
        block(commands::begin_read_rssi(state(app), connection.to_owned())).unwrap(),
    );
    disable
}

#[test]
fn gatt_epoch_refresh_removes_detached_route_on_live_link() {
    let app = assembled();
    let connection = link(&app);
    let old = subscribe_on(&app, &connection, &session_of(&app, &connection));
    block(commands::detach_subscription(state(&app), old.clone())).unwrap();
    let disable = disable_before_gatt_change(&app, &connection, &old);
    terminal(
        &app,
        block(commands::begin_gatt_cache_refresh(
            state(&app),
            connection.clone(),
        ))
        .unwrap(),
    );
    let status = block(commands::status(state(&app))).unwrap();
    assert_eq!(status.connections.len(), 1);
    assert!(
        status.subscriptions.is_empty(),
        "stale status: {:?}",
        status.subscriptions
    );
    assert!(state(&app).subscription(old.parse().unwrap()).is_none());
    terminal(&app, disable);
    assert_resource_zero(&app);
}

#[test]
fn gatt_epoch_rediscovery_keeps_unread_values_and_late_end_off_status() {
    let app = assembled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let old = subscribe_on(&app, &connection, &session);
    let disable = disable_before_gatt_change(&app, &connection, &old);
    let next = session_of(&app, &connection);
    assert_ne!(session, next);
    let current = subscribe_on(&app, &connection, &next);
    let active = block(commands::initialize(state(&app)))
        .unwrap()
        .subscriptions;
    assert_eq!(active.len(), 1, "old route still listed: {active:?}");
    assert_eq!(active[0].subscription, current);
    let events = block(commands::subscription_next_batch(
        state(&app),
        old.clone(),
        Some(8),
        Some(500),
    ))
    .unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(json(&events[0])["kind"], "value");
    assert_eq!(json(&events[1])["reason"], "disabled");
    assert_eq!(json(&events[1])["session"], session);
    assert!(state(&app).subscription(old.parse().unwrap()).is_none());
    terminal(&app, disable);
    assert_eq!(state(&app).subscription_views()[0].subscription, current);
    terminal(
        &app,
        block(commands::begin_disable_subscription(state(&app), current)).unwrap(),
    );
    assert_resource_zero(&app);
}

#[test]
fn gatt_epoch_same_target_reenable_is_not_retired_by_old_end() {
    let app = assembled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    let old = subscribe_on(&app, &connection, &session);
    let disable = disable_before_gatt_change(&app, &connection, &old);
    let current = subscribe_on(&app, &connection, &session);
    let active = block(commands::status(state(&app))).unwrap().subscriptions;
    assert_eq!(active.len(), 1, "stale route: {active:?}");
    assert_eq!(active[0].subscription, current);
    let events = block(commands::subscription_next_batch(
        state(&app),
        old,
        Some(8),
        Some(500),
    ))
    .unwrap();
    assert_eq!(json(&events[1])["reason"], "disabled");
    terminal(&app, disable);
    assert_eq!(state(&app).subscription_views()[0].subscription, current);
    terminal(
        &app,
        block(commands::begin_disable_subscription(state(&app), current)).unwrap(),
    );
    assert_resource_zero(&app);
}

#[test]
fn gatt_epoch_overflow_preserves_control_until_confirmed_disable() {
    use bleng::lanes::NotificationDeliveryError::{ByteOverflow, ValueOverflow};
    let app = assembled();
    let connection = link(&app);
    let session = session_of(&app, &connection);
    for (error, code) in [
        (ByteOverflow, "delivery.byte_overflow"),
        (ValueOverflow, "delivery.value_overflow"),
    ] {
        let subscription = subscribe_on(&app, &connection, &session);
        let id = subscription.parse().unwrap();
        // The fake emits only one notification. Inject the delivery error at the command
        // boundary, keeping the actual backend subscription active for the disable below.
        let failure = commands::subscription_pull_failure(&state(&app), id, error);
        assert_eq!(failure.code, code);
        assert!(state(&app).subscription(id).unwrap().detached);
        assert_eq!(
            state(&app).subscription_views()[0].subscription,
            subscription
        );
        terminal(
            &app,
            block(commands::begin_disable_subscription(
                state(&app),
                subscription,
            ))
            .unwrap(),
        );
        assert!(state(&app).subscription(id).is_none());
    }
    assert_resource_zero(&app);
}

#[test]
#[ignore = "offline: repeated live-link rediscovery with unread notification ends"]
fn offline_stress_gatt_epoch_bounds_unread_subscriptions() {
    let app = assembled();
    let connection = link(&app);
    let mut session = session_of(&app, &connection);
    let mut retired = Vec::new();
    for _ in 0..80 {
        let old = subscribe_on(&app, &connection, &session);
        let disable = disable_before_gatt_change(&app, &connection, &old);
        retired.push((old, disable));
        session = session_of(&app, &connection);
        assert!(
            block(commands::status(state(&app)))
                .unwrap()
                .subscriptions
                .is_empty()
        );
    }
    let active = subscribe_on(&app, &connection, &session);
    for (index, (old, disable)) in retired.into_iter().enumerate() {
        let row = state(&app).subscription(old.parse().unwrap());
        if index < 16 {
            assert!(row.is_none(), "oldest row {index} was not evicted");
        } else {
            assert!(row.unwrap().draining_since.is_some());
            let events = block(commands::subscription_next_batch(
                state(&app),
                old,
                Some(8),
                Some(500),
            ))
            .unwrap();
            assert_eq!(events.len(), 2);
            assert_eq!(json(&events[1])["reason"], "disabled");
        }
        terminal(&app, disable);
    }
    let live = block(commands::status(state(&app))).unwrap().subscriptions;
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].subscription, active);
    terminal(
        &app,
        block(commands::begin_disable_subscription(state(&app), active)).unwrap(),
    );
    assert_resource_zero(&app);
}

#[test]
fn gatt_epoch_late_refresh_receipt_does_not_retire_new_route() {
    let app = assembled();
    let connection = link(&app);
    let old_session = session_of(&app, &connection);
    let refresh = block(commands::begin_gatt_cache_refresh(
        state(&app),
        connection.clone(),
    ))
    .unwrap();
    terminal(
        &app,
        block(commands::begin_read_rssi(state(&app), connection.clone())).unwrap(),
    );
    let new_session = session_of(&app, &connection);
    let current = subscribe_on(&app, &connection, &new_session);
    terminal(&app, refresh);
    // A late GattInvalidated terminal names the old session, not the current link epoch.
    let id = connection.parse().unwrap();
    state(&app).gatt_invalidated(id, old_session.parse().unwrap());
    assert_eq!(
        state(&app).links.current_session(id),
        Some(new_session.parse().unwrap())
    );
    assert_eq!(state(&app).subscription_views()[0].subscription, current);
    terminal(
        &app,
        block(commands::begin_disable_subscription(state(&app), current)).unwrap(),
    );
    assert_resource_zero(&app);
}

#[test]
fn gatt_epoch_failed_refresh_and_rediscovery_preserve_disable_control() {
    let app = assembled();
    let connection = link(&app);
    let current = subscribe_on(&app, &connection, &session_of(&app, &connection));
    block(commands::detach_subscription(state(&app), current.clone())).unwrap();
    for op in [
        block(commands::begin_gatt_cache_refresh(
            state(&app),
            connection.clone(),
        ))
        .unwrap(),
        block(commands::begin_discover_gatt(
            state(&app),
            connection.clone(),
        ))
        .unwrap(),
    ] {
        let failure = block(commands::wait_operation(state(&app), op.operation, None))
            .expect_err("active route blocks GATT change");
        assert_eq!(failure.code, "bleng.busy.gatt");
        assert_eq!(state(&app).subscription_views()[0].subscription, current);
    }
    terminal(
        &app,
        block(commands::begin_disable_subscription(state(&app), current)).unwrap(),
    );
    assert_resource_zero(&app);
}

/// The remaining GATT-link commands: descriptor I/O, MTU, priority and the cache refresh.
#[test]
fn descriptors_link_facts_and_a_cache_refresh_round_trip() {
    let app = assembled();
    let connection = link(&app);
    let session = session_of(&app, &connection);

    // The fake models a real CCCD: `00 00` until the peer is told otherwise.
    let read_descriptor = || {
        terminal(
            &app,
            block(commands::begin_read_descriptor(
                state(&app),
                connection.clone(),
                session.clone(),
                CHARACTERISTIC.to_owned(),
                DESCRIPTOR.to_owned(),
            ))
            .expect("the fake submits a descriptor read"),
        )
    };
    assert_eq!(
        read_descriptor()["value"],
        bleng_core::base64_encode(&[0, 0])
    );

    terminal(
        &app,
        block(commands::begin_write_descriptor(
            state(&app),
            connection.clone(),
            session.clone(),
            CHARACTERISTIC.to_owned(),
            DESCRIPTOR.to_owned(),
            bleng_core::base64_encode(&[1, 0]),
        ))
        .expect("the fake submits a descriptor write"),
    );
    assert_eq!(
        read_descriptor()["value"],
        bleng_core::base64_encode(&[1, 0])
    );

    let queried = terminal(
        &app,
        block(commands::begin_query_mtu(state(&app), connection.clone()))
            .expect("the fake submits an MTU query"),
    );
    assert_eq!(queried["mtu"].as_u64(), Some(517));
    let requested = terminal(
        &app,
        block(commands::begin_request_mtu(
            state(&app),
            connection.clone(),
            247,
        ))
        .expect("the fake submits an MTU request"),
    );
    assert_eq!(requested["mtu"].as_u64(), Some(247));

    let queried_phy = terminal(
        &app,
        block(commands::begin_query_phy(state(&app), connection.clone()))
            .expect("the fake submits a PHY query"),
    );
    assert_eq!(queried_phy["txPhy"].as_str(), Some("le1m"));
    assert_eq!(queried_phy["rxPhy"].as_str(), Some("le1m"));
    let requested_phy = terminal(
        &app,
        block(commands::begin_request_phy(
            state(&app),
            connection.clone(),
            bleng_core::PhyPreference::le_2m(),
        ))
        .expect("the fake submits a PHY request"),
    );
    assert_eq!(requested_phy["txPhy"].as_str(), Some("le2m"));
    assert_eq!(requested_phy["rxPhy"].as_str(), Some("le2m"));

    terminal(
        &app,
        block(commands::begin_set_connection_priority(
            state(&app),
            connection.clone(),
            bleng_core::ConnectionPriority::High,
        ))
        .expect("the fake submits a priority change"),
    );
    terminal(
        &app,
        block(commands::begin_gatt_cache_refresh(
            state(&app),
            connection.clone(),
        ))
        .expect("the fake submits a cache refresh"),
    );

    // A refresh drops the discovered topology immediately, even before a new discovery runs.
    let stale_before_rediscover = block(commands::begin_read_characteristic(
        state(&app),
        connection.clone(),
        session.clone(),
        CHARACTERISTIC.to_owned(),
    ))
    .expect("the submission itself is accepted");
    let refusal = block(commands::wait_operation(
        state(&app),
        stale_before_rediscover.operation,
        Some(5_000),
    ))
    .expect_err("a refreshed session cannot read before rediscovery");
    assert_eq!(refusal.domain, FailureDomain::Operation);
    assert_eq!(refusal.code, "bleng.not_ready.gatt_not_ready");

    let rediscovered = session_of(&app, &connection);
    assert_ne!(rediscovered, session);
    let stale = block(commands::begin_read_characteristic(
        state(&app),
        connection.clone(),
        session.clone(),
        CHARACTERISTIC.to_owned(),
    ))
    .expect("the submission itself is accepted");
    let refusal = block(commands::wait_operation(
        state(&app),
        stale.operation,
        Some(5_000),
    ))
    .expect_err("a stale session cannot read");
    assert_eq!(refusal.domain, FailureDomain::Operation);
}

/// Bonding is the one operation with both a progress lane and a receipt.
#[test]
fn a_bond_reports_progress_and_its_receipt() {
    let app = assembled();
    let connection = link(&app);

    let bond = block(commands::begin_bond(state(&app), connection.clone(), None))
        .expect("the fake submits a bond")
        .operation;

    let mut steps = Vec::new();
    loop {
        let step = block(commands::bond_next(state(&app), bond, Some(5_000)))
            .expect("the fake reports bond progress");
        let serialized = json(&step);
        assert_eq!(serialized["kind"], "state");
        let ended = serialized["ended"].as_bool().expect("an ended flag");
        steps.push((
            serialized["state"]
                .as_str()
                .expect("a state label")
                .to_owned(),
            ended,
        ));
        if ended {
            break;
        }
    }
    assert_eq!(
        steps,
        vec![("bonding".to_owned(), false), ("bonded".to_owned(), true)]
    );

    // The receipt is the terminal, not a progress step.
    let receipt =
        block(commands::wait_operation(state(&app), bond, Some(5_000))).expect("the bond terminal");
    assert_eq!(receipt["state"], "bonded");

    // A progressed-to-terminal lane retires: a later pull is a bookkeeping refusal, not a replay.
    assert_eq!(
        block(commands::bond_next(state(&app), bond, Some(50)))
            .expect_err("the lane retired")
            .code,
        "wrong_operation"
    );

    let removed = block(commands::begin_remove_bond(state(&app), connection.clone()))
        .expect("the fake submits an unbond")
        .operation;
    let receipt = block(commands::wait_operation(state(&app), removed, Some(5_000)))
        .expect("the unbond terminal");
    assert_eq!(receipt["state"], "none");
}

/// A platform that cannot express a request refuses it. The refusal is data with the shared code,
/// and it arrives at the operation's own terminal — the submission itself is accepted (the engine
/// is the authority on what a platform can do).
#[test]
fn unsupported_operations_are_typed_refusals() {
    let app = assembled();

    let auto = block(commands::begin_auto_connect(state(&app), PEER.to_owned()))
        .expect("the submission is accepted")
        .operation;
    let refusal = block(commands::wait_connect(state(&app), auto, Some(5_000)))
        .expect_err("the fake cannot model a standing link");
    assert_eq!(refusal.domain, FailureDomain::Operation);
    assert_eq!(refusal.code, "bleng.dispatch_rejected.not_supported");
}

/// An inventory key is adopted explicitly; a key that is not one is an input refusal.
#[test]
fn an_adopted_inventory_key_is_addressable() {
    let app = assembled();
    let adopted = block(commands::adopt_peripheral(state(&app), PEER.to_owned()))
        .expect("a decimal owner-scoped key");
    assert_eq!(adopted.peripheral, PEER);

    // Adoption connects nothing: the key still submits a normal connect.
    let operation = block(commands::begin_connect(
        state(&app),
        adopted.peripheral.clone(),
    ))
    .expect("the adopted key is addressable")
    .operation;
    let connection = block(commands::wait_connect(state(&app), operation, Some(5_000)))
        .expect("the fake confirms the link")
        .connection;
    assert_eq!(connection, PEER);

    let refusal = block(commands::adopt_peripheral(
        state(&app),
        "not-a-key".to_owned(),
    ))
    .expect_err("not a key");
    assert_eq!(refusal.domain, FailureDomain::Input);
    assert_eq!(refusal.code, "invalid_peripheral_key");
}

/// A submission answered by the wrong `wait_*` is refused, and the submission survives: the caller
/// used the wrong verb, not a stale id.
#[test]
fn a_wait_of_the_wrong_kind_does_not_consume_the_submission() {
    let app = assembled();
    let operation = block(commands::begin_connect(state(&app), PEER.to_owned()))
        .expect("the fake accepts a connect")
        .operation;

    let refusal = block(commands::wait_operation(
        state(&app),
        operation,
        Some(5_000),
    ))
    .expect_err("a connect is answered by wait_connect");
    assert_eq!(refusal.code, "wrong_operation");
    assert!(
        refusal.message.contains("connect"),
        "the refusal names what the submission is: {refusal}"
    );

    let connection = block(commands::wait_connect(state(&app), operation, Some(5_000)))
        .expect("the right wait still answers")
        .connection;
    assert_eq!(connection, PEER);
}

/// Companion presence is an association fact with its own lane: refusing before it exists, silent
/// while the platform reports nothing, and a timeout is the caller's own bound.
#[test]
fn a_companion_presence_lane_is_opened_once() {
    let app = assembled();
    assert_eq!(
        block(commands::companion_presence_next(
            state(&app),
            Some(10),
            None
        ))
        .expect_err("no lane is open")
        .code,
        "no_companion_presence"
    );

    block(commands::begin_companion_presence(state(&app))).expect("the fake installs a lane");
    let idle = block(commands::companion_presence_next(
        state(&app),
        Some(50),
        None,
    ))
    .expect_err("the fake reports no associations");
    assert_eq!(idle.domain, FailureDomain::Observation);
    assert_eq!(idle.code, "bleng.timeout");
}

/// A cancel must reach the operation whose own `wait_*` is in flight: the wait clones the
/// submission out of the table and only spends the id after a terminal, so the id stays addressable.
#[test]
fn a_cancel_during_a_wait_reaches_the_same_operation() {
    let app = assembled();
    let operation = block(commands::begin_connect(
        state(&app),
        BLOCKED_PEER.to_owned(),
    ))
    .expect("the fake holds this connect open")
    .operation;

    let handle = handle(&app);
    let (sender, receiver) = channel();
    tauri::async_runtime::spawn(async move {
        let answer =
            commands::wait_connect(handle.state(), operation, Some(WAIT.as_millis() as u64)).await;
        let _ = sender.send(answer.map(|connection| connection.connection));
    });

    // The wait is parked inside its own await; the cancel still finds the operation.
    let cancelled =
        block(commands::cancel_operation(state(&app), operation)).expect("the fake accepts cancel");
    assert_eq!(cancelled.outcome, bleng_core::CancelOutcome::Requested);

    let terminal = receiver
        .recv_timeout(WAIT)
        .expect("the parked wait settles")
        .expect_err("a cancelled connect never reports a link");
    assert_eq!(terminal.code, "bleng.cancelled");
}

/// A caller's deadline is not a terminal: the id survives so the operation can still be withdrawn,
/// the timed-out wait hands its claim back, and the retry that reads the real outcome spends it.
#[test]
fn a_deadline_does_not_spend_the_submission() {
    let app = assembled();
    let operation = block(commands::begin_connect(
        state(&app),
        BLOCKED_PEER.to_owned(),
    ))
    .expect("the fake holds this connect open")
    .operation;

    let idle = block(commands::wait_connect(state(&app), operation, Some(20)))
        .expect_err("the caller's bound expired");
    assert_eq!(idle.domain, FailureDomain::Operation);
    assert_eq!(idle.code, "bleng.timeout");

    // The operation is still in flight, so it is still withdrawable.
    let cancelled =
        block(commands::cancel_operation(state(&app), operation)).expect("the id is still live");
    assert_eq!(cancelled.outcome, bleng_core::CancelOutcome::Requested);

    // A timeout never consumed the result: the retry reads the real outcome (the cancellation),
    // and *that* spends the id.
    let retried = block(commands::wait_connect(
        state(&app),
        operation,
        Some(WAIT.as_millis() as u64),
    ))
    .expect_err("the withdrawn connect reports no link");
    assert_eq!(retried.code, "bleng.cancelled");
    assert_eq!(
        block(commands::cancel_operation(state(&app), operation))
            .expect_err("the retry spent the id")
            .code,
        "unknown_operation"
    );
}

/// The rejection payload *is* the guest `Failure` interface, so its JSON vocabulary is an API:
/// six domain words, and `platform` omitted (not null) when the platform said nothing.
#[test]
fn the_failure_wire_vocabulary_is_stable() {
    for (domain, label) in [
        (FailureDomain::Input, "input"),
        (FailureDomain::Submission, "submission"),
        (FailureDomain::Operation, "operation"),
        (FailureDomain::Observation, "observation"),
        (FailureDomain::Delivery, "delivery"),
        (FailureDomain::Lifecycle, "lifecycle"),
    ] {
        let failure = Failure {
            domain,
            code: "code".to_owned(),
            message: "message".to_owned(),
            platform_details: None,
        };
        let payload = json(&failure);
        assert_eq!(payload["domain"], label);
        assert_eq!(payload["code"], "code");
        assert_eq!(payload["message"], "message");
        let mut keys: Vec<String> = payload
            .as_object()
            .expect("a failure is an object")
            .keys()
            .cloned()
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            ["code", "domain", "message"],
            "the guest interface has exactly these fields"
        );
        assert!(
            payload.get("platform").is_none(),
            "an absent platform is omitted, not null: the guest type says `platform?`"
        );
    }

    // The shared field is named `platform_details` in Rust and `platform` on the wire.
    let failure = Failure {
        domain: FailureDomain::Operation,
        code: "code".to_owned(),
        message: "message".to_owned(),
        platform_details: Some(PlatformErrorDetails {
            platform: Platform::Test,
            code: Some("4".to_owned()),
            name: None,
            message: None,
            status: Some(4),
            att_code: None,
        }),
    };
    let payload = json(&failure);
    assert_eq!(payload["platform"]["platform"], "test");
    assert_eq!(payload["platform"]["status"], 4);
}

#[test]
fn delayed_shutdown_waiter_keeps_its_receipt_across_reopen() {
    let app = assembled();
    let handle = handle(&app);
    block(async {
        let mut shutdown = std::pin::pin!(super::shutdown(&handle));
        let first_poll = shutdown
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
        let receipt = super::shutdown(&handle).await.unwrap();
        super::reopen(&handle).await.unwrap();
        let delayed = match first_poll {
            std::task::Poll::Ready(result) => result,
            std::task::Poll::Pending => tokio::time::timeout(Duration::from_secs(1), shutdown)
                .await
                .expect("an old caller must not wait for another retirement"),
        };
        assert_eq!(json(&delayed.unwrap()), json(&receipt));
        assert!(!super::is_retired(&handle));
        super::shutdown(&handle).await.unwrap();
    });
}

#[test]
fn parked_adapter_pulls_close_across_reopen_under_load() {
    let app = assembled();
    let handle = handle(&app);
    block(async {
        let after = commands::status(state(&app)).await.unwrap().adapter_version;
        let mut pulls = Vec::new();
        for _ in 0..256 {
            let mut pull = Box::pin(super::adapter_next(&handle, after, Some(5_000)));
            assert!(
                pull.as_mut()
                    .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
                    .is_pending()
            );
            pulls.push(pull);
        }
        super::reopen(&handle).await.unwrap();
        for pull in pulls {
            let failure = pull
                .await
                .expect_err("old pull saw the next owner snapshot");
            assert_eq!(failure.code, "bleng.closed");
        }
        assert!(
            super::adapter_next(&handle, after, Some(500))
                .await
                .unwrap()
                .version
                > after
        );
        super::shutdown(&handle).await.unwrap();
    });
}

#[test]
fn reopen_never_reuses_resource_ids_from_an_earlier_window() {
    let app = assembled();
    let old = link(&app);
    disconnect(&app, &old);
    block(super::reopen(&handle(&app))).expect("reopen after disconnect");
    let current = link(&app);
    assert_ne!(current, old);
    let stale = block(commands::begin_disconnect(state(&app), old)).expect("bounded submission");
    assert!(
        block(commands::wait_operation(
            state(&app),
            stale.operation,
            Some(5_000)
        ))
        .is_err()
    );
    assert!(state(&app).links.live().contains(&current.parse().unwrap()));
    disconnect(&app, &current);
    block(super::shutdown(&handle(&app))).expect("reopened owner retires");
}

fn retiring_backend(
    callbacks: u64,
    reject_init: bool,
    release: std::sync::mpsc::Receiver<()>,
    disposing: Arc<tokio::sync::Notify>,
) -> Arc<dyn BleBackend> {
    use bleng_core::{
        BackendEventIngressHandle, BleCommand, CancelOperationRequest, CancelOutcome,
        CommandDispatchError,
    };

    struct ResidualBackend {
        inner: Arc<dyn BleBackend>,
        callbacks: u64,
        reject_init: bool,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        disposing: Arc<tokio::sync::Notify>,
    }

    impl BleBackend for ResidualBackend {
        fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
            self.inner.capabilities()
        }

        fn bind_event_ingress(
            &self,
            ingress: Arc<BackendEventIngressHandle>,
        ) -> Result<(), BackendError> {
            self.inner.bind_event_ingress(ingress)
        }

        fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
            if self.reject_init && matches!(command, BleCommand::Initialize(_)) {
                return Err(CommandDispatchError::InvalidState {
                    detail: "replacement initialization refused".into(),
                });
            }
            self.inner.dispatch(command)
        }

        fn cancel_operation(
            &self,
            request: CancelOperationRequest,
        ) -> Result<CancelOutcome, CommandDispatchError> {
            self.inner.cancel_operation(request)
        }

        fn dispose(&self) -> Result<(), BackendError> {
            self.disposing.notify_one();
            self.release.lock().unwrap().recv_timeout(WAIT).unwrap();
            self.inner.dispose()
        }

        fn active_resource_counts(&self) -> Vec<(String, u64)> {
            vec![("callbacks".into(), self.callbacks), ("timers".into(), 0)]
        }
    }

    Arc::new(ResidualBackend {
        inner: bleng::provider::backend(BackendChoice::InMemory).unwrap(),
        callbacks,
        reject_init,
        release: std::sync::Mutex::new(release),
        disposing,
    })
}

#[test]
fn reopen_refuses_residual_resources_and_preserves_the_shutdown_receipt() {
    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let handle = handle(&app);
    let choice = BackendChoice::InMemory;
    let (release, blocked) = channel();
    let backend = retiring_backend(2, false, blocked, Arc::default());
    let scope = bleng::ResourceScope::default();
    let (owner, _) = block(scope.open(backend, WAIT)).unwrap();
    let capabilities = owner.capabilities().unwrap();
    install(&handle, owner, capabilities, Arc::new(|| {}), choice, scope);

    // Abandon the first caller while disposal is blocked. The next caller must
    // wait for the same receipt even though admission has already closed.
    let mut first = Box::pin(super::reopen(&handle));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(super::is_retired(&handle));
    drop(first);
    let mut second = Box::pin(super::reopen(&handle));
    assert!(second.as_mut().poll(&mut cx).is_pending());
    release.send(()).unwrap();
    let error = block(async { tokio::time::timeout(WAIT, second).await })
        .expect("retirement stalled after the first caller was dropped")
        .expect_err("must prove zero before assembly");
    assert!(error.contains("callbacks"), "{error}");
    assert!(!error.contains("timers"), "{error}");
    assert!(super::is_retired(&handle));
    let generation = state(&app).owner_generation();
    let receipt = block(super::shutdown(&handle)).unwrap();
    assert_eq!(receipt["callbacks"], 2);
    assert_eq!(receipt["timers"], 0);
    assert_eq!(block(super::reopen(&handle)), Err(error));
    assert_eq!(state(&app).owner_generation(), generation);
    assert_eq!(block(super::shutdown(&handle)).unwrap(), receipt);
    assert!(state(&app).owner().is_err());
}

#[test]
fn reopen_after_failed_replacement_requires_its_own_zero_proof() {
    for callbacks in [0, 2] {
        let app = assembled();
        let handle = handle(&app);
        let host = state(&app);
        let receipt = block(super::shutdown(&handle)).unwrap();
        let generation = host.owner_generation();
        let (release, blocked) = channel();
        release.send(()).unwrap();
        let error = block(reopen_with(&host, |_| {
            Ok(retiring_backend(callbacks, true, blocked, Arc::default()))
        }))
        .unwrap_err();
        assert!(
            error.contains("replacement initialization refused"),
            "{error}"
        );
        assert_eq!(block(super::shutdown(&handle)).unwrap(), receipt);
        assert_eq!(host.owner_generation(), generation);
        if callbacks == 0 {
            block(super::reopen(&handle)).expect("verified rollback permits retry");
            assert_resource_zero(&app);
        } else {
            assert!(error.contains("callbacks"), "{error}");
            let retry = block(reopen_with(&host, |_| panic!("assembled a third owner")));
            assert!(retry.unwrap_err().contains("callbacks"));
            assert!(block(super::reopen(&handle)).is_err());
            assert_eq!(host.owner_generation(), generation);
            assert_eq!(block(super::shutdown(&handle)).unwrap(), receipt);
        }
    }
}

#[test]
fn reopen_dropped_during_replacement_rollback_cannot_reuse_previous_receipt() {
    let app = assembled();
    let handle = handle(&app);
    let host = state(&app);
    let receipt = block(super::shutdown(&handle)).unwrap();
    let generation = host.owner_generation();
    let (release, blocked) = channel();
    let disposing = Arc::new(tokio::sync::Notify::new());
    let backend = retiring_backend(2, true, blocked, Arc::clone(&disposing));
    let mut replacement = Box::pin(reopen_with(&host, |_| Ok(backend)));
    let mut entered = Box::pin(disposing.notified());
    block(async {
        tokio::time::timeout(
            WAIT,
            std::future::poll_fn(|cx| {
                assert!(replacement.as_mut().poll(cx).is_pending());
                entered.as_mut().poll(cx)
            }),
        )
        .await
        .expect("replacement disposal did not start");
    });
    drop(replacement);
    assert_eq!(block(super::shutdown(&handle)).unwrap(), receipt);
    let retry = block(super::reopen(&handle));
    release.send(()).unwrap();
    assert!(retry.unwrap_err().contains("unverified"));
    assert!(block(reopen_with(&host, |_| panic!("assembled a third owner"))).is_err());
    assert!(host.is_retired());
    assert_eq!(host.owner_generation(), generation);
    assert_eq!(block(super::shutdown(&handle)).unwrap(), receipt);
}

#[test]
fn reopen_after_shutdown_installs_fresh_owner_and_retires_cleanly() {
    let app = assembled();
    let app_handle = handle(&app);
    assert!(!super::is_retired(&app_handle));

    let first = block(super::shutdown(&app_handle)).expect("first owner retires");
    assert_eq!(first.get("callbacks").copied().unwrap_or(0), 0);
    assert!(super::is_retired(&app_handle));

    block(super::reopen(&app_handle)).expect("retired owner can be reopened");
    assert!(!super::is_retired(&app_handle));

    let start = block(commands::initialize(state(&app))).expect("reopened owner is live");
    assert_eq!(start.adapter.state, bleng_core::AdapterState::PoweredOn);

    let second = block(super::shutdown(&app_handle)).expect("reopened owner retires");
    assert_eq!(second.get("callbacks").copied().unwrap_or(0), 0);
    assert!(super::is_retired(&app_handle));
}

#[test]
fn lifecycle_stale_stop_preserves_reopened_scan_end() {
    let app = assembled();
    let old = scan(&app, None);
    block(super::reopen(&handle(&app))).unwrap();
    let current = scan(&app, None);
    assert_ne!(old, current);
    stop_scan(&app);
    let failure = block(commands::begin_scan_stop(state(&app), Some(old))).unwrap_err();
    assert_eq!(failure.code, "no_scan");
    assert_eq!(drain_scan(&app)["session"], current);
    assert_resource_zero(&app);
}

#[test]
fn lifecycle_stale_stop_preserves_unclaimed_scan_start() {
    let app = assembled();
    let old = scan(&app, None);
    block(super::reopen(&handle(&app))).unwrap();
    let start = block(commands::begin_scan(state(&app), None, None)).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while state(&app).pending_scan_session().is_none() {
        assert!(std::time::Instant::now() < deadline, "scan did not start");
        std::thread::yield_now();
    }
    stop_scan(&app);
    let failure = block(commands::begin_scan_stop(state(&app), Some(old))).unwrap_err();
    assert_eq!(failure.code, "no_scan");
    let current = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        None,
    ))
    .unwrap();
    assert_eq!(drain_scan(&app)["session"], current.session);
    assert_resource_zero(&app);
}

#[test]
fn scan_next_batch_and_session_scoping_work() {
    let app = assembled();
    let session = scan(&app, None);

    // A mismatched session id must not read or stop the active scan.
    let stale_session = Some("999999".to_owned());
    assert_eq!(
        block(commands::scan_next(
            state(&app),
            stale_session.clone(),
            Some(500)
        ))
        .expect_err("mismatched session id is refused")
        .code,
        "no_scan"
    );
    assert_eq!(
        block(commands::begin_scan_stop(state(&app), stale_session))
            .expect_err("mismatched session id cannot stop another scan")
            .code,
        "no_scan"
    );

    let batch = block(commands::scan_next_batch(
        state(&app),
        Some(session.clone()),
        Some(8),
        Some(5_000),
    ))
    .expect("batch pull delivers advertisement");
    assert!(!batch.is_empty());
    assert_eq!(json(&batch[0])["kind"], "advertisement");

    block(commands::detach_scan(state(&app), Some(session.clone()))).expect("detach_scan succeeds");
    // Detaching local observation keeps control metadata intact until the radio scan is stopped.
    assert_eq!(
        block(commands::scan_next(
            state(&app),
            Some(session.clone()),
            Some(100)
        ))
        .expect_err("detached scan reports delivery.detached")
        .code,
        "delivery.detached"
    );
    assert!(matches!(
        block(commands::status(state(&app)))
            .expect("status is available")
            .scan,
        ScanState::Active { session: ref active } if active == &session
    ));
    let stop = block(commands::begin_scan_stop(state(&app), Some(session)))
        .expect("begin_scan_stop still works after detach_scan");
    terminal(&app, stop);
    assert!(matches!(
        block(commands::status(state(&app)))
            .expect("status is available after stopping detached scan")
            .scan,
        ScanState::Idle
    ));
}

#[test]
fn buffered_notifications_drain_after_disconnect_and_batch_pull_works() {
    let app = assembled();
    let connection = link(&app);
    let discover = block(commands::begin_discover_gatt(
        state(&app),
        connection.clone(),
    ))
    .expect("discovery accepted");
    let gatt = terminal(&app, discover);
    let session = gatt["session"].as_str().expect("session").to_owned();

    let enable = block(commands::begin_subscription(
        state(&app),
        connection.clone(),
        session,
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .expect("subscription submitted");
    let enabled = block(commands::wait_subscription_enabled(
        state(&app),
        enable.operation,
        Some(5_000),
    ))
    .expect("subscription enabled");

    // Disconnect BEFORE pulling the buffered notification: `install_link` must NOT drop the
    // subscription entry prematurely, so the buffered value and `Ended(ConnectionClosed)` both
    // drain in order via `subscription_next_batch`.
    disconnect(&app, &connection);
    let _ = block(commands::connection_end(
        state(&app),
        connection.clone(),
        Some(5_000),
    ))
    .expect("connection end observed");

    let mut saw_value = false;
    let mut saw_ended = false;
    for _ in 0..4 {
        let batch = block(commands::subscription_next_batch(
            state(&app),
            enabled.subscription.clone(),
            Some(16),
            Some(2_000),
        ))
        .expect("buffered items and terminal must drain after disconnect");
        for item in batch {
            let v = json(&item);
            if v["kind"] == "value" {
                saw_value = true;
            } else if v["kind"] == "ended" {
                assert_eq!(v["reason"], "connectionClosed");
                saw_ended = true;
            }
        }
        if saw_ended {
            break;
        }
    }
    assert!(
        saw_value,
        "buffered notification must not be lost on disconnect"
    );
    assert!(
        saw_ended,
        "ended(connectionClosed) must follow buffered values"
    );
}

#[test]
fn detach_companion_presence_retires_local_lane() {
    let app = assembled();
    block(commands::begin_companion_presence(state(&app))).expect("opens lane");
    block(commands::detach_companion_presence(state(&app), None)).expect("detaches lane");
    assert_eq!(
        block(commands::companion_presence_next(
            state(&app),
            Some(50),
            None
        ))
        .expect_err("detached companion presence lane is gone")
        .code,
        "no_companion_presence"
    );
}

#[test]
fn stale_companion_handle_cannot_pull_or_detach_its_replacement() {
    let app = assembled();
    let first = block(commands::begin_companion_presence(state(&app))).unwrap();
    block(commands::detach_companion_presence(
        state(&app),
        Some(first.clone()),
    ))
    .unwrap();
    let second = block(commands::begin_companion_presence(state(&app))).unwrap();
    assert_ne!(first, second);

    let stale = block(commands::companion_presence_next(
        state(&app),
        Some(50),
        Some(first.clone()),
    ))
    .expect_err("stale cursor is detached, not idle on the new lane");
    assert_eq!(stale.code, "delivery.detached");
    block(commands::detach_companion_presence(
        state(&app),
        Some(first),
    ))
    .unwrap();
    let idle = block(commands::companion_presence_next(
        state(&app),
        Some(50),
        Some(second),
    ))
    .expect_err("the replacement must still be live");
    assert_eq!(idle.code, "bleng.timeout");
}

/// C4: installing, taking and detaching a timed lane must never deadlock under contention.
#[test]
fn install_scan_and_take_scan_if_never_deadlock_under_contention() {
    let app = assembled();
    let host = Arc::clone(state(&app).inner());
    let bleng = host.owner().expect("owner is live");
    let handoff = bleng
        .begin_scan_lane(bleng_core::ScanOptions::default())
        .expect("scan lane opens");
    let delivery = handoff.delivery;
    let timer =
        crate::host::ScanTimer::start(&host, &bleng, handoff.operation, Arc::clone(&delivery), 50);
    let session = bleng_core::ScanSessionId { value: 42 };

    let (done_tx, done_rx) = channel();
    let host_a = Arc::clone(&host);
    let delivery_a = Arc::clone(&delivery);
    let thread_a = std::thread::spawn(move || {
        for i in 0..200u64 {
            let sid = bleng_core::ScanSessionId {
                value: 42 + (i % 4),
            };
            host_a.install_scan(sid, Arc::clone(&delivery_a), Some(Arc::clone(&timer)));
        }
    });
    let host_b = Arc::clone(&host);
    let thread_b = std::thread::spawn(move || {
        for i in 0..200u64 {
            let sid = bleng_core::ScanSessionId {
                value: 42 + (i % 4),
            };
            let _ = host_b.take_scan_if(sid);
            host_b.detach_scan_if(Some(session));
        }
    });
    std::thread::spawn(move || {
        thread_a.join().expect("installer thread did not panic");
        thread_b.join().expect("remover thread did not panic");
        let _ = done_tx.send(());
    });

    done_rx
        .recv_timeout(WAIT)
        .expect("concurrent install_scan and take_scan_if must never deadlock");
    delivery.detach();
}

#[test]
fn lifecycle_expired_refusals_release_capacity_without_consuming_live_receipts() {
    let app = assembled();
    let host = state(&app);
    let deadline = std::time::Instant::now() + WAIT;
    for _ in 0..256 {
        let op = block(commands::begin_connect(
            state(&app),
            REFUSING_PEER.to_owned(),
        ))
        .unwrap();
        let (command, _) = host
            .submission_or_unknown(op.operation)
            .unwrap()
            .into_connect()
            .unwrap();
        while !command.has_definitive_failure() {
            assert!(std::time::Instant::now() < deadline, "missing refusal");
            std::thread::yield_now();
        }
    }
    assert_eq!(host.prune_submissions_older_than(WAIT), 0);
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 256);
    let op = block(commands::begin_connect(
        state(&app),
        REFUSING_PEER.to_owned(),
    ))
    .unwrap();
    let failure = block(commands::wait_connect(state(&app), op.operation, None)).unwrap_err();
    assert!(failure.message.contains("the peer refused the connection"));
    assert_resource_zero(&app);
}

#[test]
fn lifecycle_pruning_requires_a_retained_connection_end() {
    let app = assembled();
    let host = state(&app);
    let pending = block(commands::begin_connect(
        state(&app),
        BLOCKED_PEER.to_owned(),
    ))
    .unwrap();
    let ended = block(commands::begin_connect(state(&app), FLAKY_PEER.to_owned())).unwrap();
    let (_, lane) = host
        .submission_or_unknown(ended.operation)
        .unwrap()
        .into_connect()
        .unwrap();
    block(async { tokio::time::timeout(WAIT, lane.next_end()).await.unwrap() }).unwrap();
    assert_eq!(host.prune_submissions_older_than(WAIT), 0);
    let (guard, _) = host
        .begin_wait_matching(ended.operation, "wait_connect", |submitted| {
            submitted.into_connect()
        })
        .unwrap();
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 0);
    drop(guard);
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 1);
    assert!(host.submission_or_unknown(ended.operation).is_err());
    block(commands::cancel_operation(state(&app), pending.operation)).unwrap();
    assert_resource_zero(&app);
}

#[test]
fn lifecycle_pruning_preserves_unclaimed_resources() {
    let app = assembled();
    let host = state(&app);
    let connect = block(commands::begin_connect(state(&app), PEER.to_owned())).unwrap();
    let start = block(commands::begin_scan(state(&app), None, None)).unwrap();
    // Independent backend dispatches can complete in either order. Observe both
    // resources without claiming either operation's result before pruning.
    let (_, lane) = host
        .submission_or_unknown(connect.operation)
        .unwrap()
        .into_connect()
        .unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while !lane.is_connected() || host.pending_scan_session().is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "unclaimed resources did not become live"
        );
        std::thread::yield_now();
    }
    drop(lane);
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 0);
    let link = block(commands::wait_connect(state(&app), connect.operation, None)).unwrap();
    block(commands::wait_scan_started(
        state(&app),
        start.operation,
        None,
    ))
    .unwrap();
    stop_scan(&app);
    drain_scan(&app);
    let enable = block(commands::begin_subscription(
        state(&app),
        link.connection.clone(),
        session_of(&app, &link.connection),
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .unwrap();
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 0);
    let subscription = block(commands::wait_subscription_enabled(
        state(&app),
        enable.operation,
        None,
    ))
    .unwrap();
    let disable = block(commands::begin_disable_subscription(
        state(&app),
        subscription.subscription,
    ))
    .unwrap();
    terminal(&app, disable);
    assert!(host.subscription_views().is_empty());
    disconnect(&app, &link.connection);
    assert_resource_zero(&app);
}

fn assert_resource_zero(app: &TestApp) {
    let receipt = block(super::shutdown(&handle(app))).unwrap();
    for key in ["callbacks", "connections", "pending_io"] {
        assert_eq!(receipt.get(key), Some(&0), "{receipt:?}");
    }
    assert!(receipt.values().all(|count| *count == 0));
    let host = state(app);
    assert!(host.scan_lane().is_none());
    assert!(host.subscription_views().is_empty());
}

#[test]
fn lifecycle_observation_failure_preserves_scan_stop_control() {
    let app = assembled();
    let start = block(commands::begin_scan(state(&app), None, None)).unwrap();
    let pending = state(&app)
        .submission_or_unknown(start.operation)
        .unwrap()
        .into_scan_start()
        .unwrap();
    assert!(pending.timer.is_none(), "unbounded scans need no timer");
    // Terminate only the delivery endpoint, without the host recording a local detach.
    pending.delivery.detach();
    assert!(!pending.delivery.is_native_ended());
    assert_eq!(state(&app).prune_submissions_older_than(Duration::ZERO), 0);
    let started = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        None,
    ))
    .unwrap();
    let stop = block(commands::begin_scan_stop(
        state(&app),
        Some(started.session),
    ))
    .expect("control survives delivery failure");
    terminal(&app, stop);
    assert_resource_zero(&app);
}

#[test]
fn lifecycle_reopen_rejects_late_reservation_commit() {
    let app = assembled();
    let host = state(&app);
    let old = host.owner().unwrap();
    let reservation = host.reserve_submission(&old).unwrap();
    let handoff = old
        .begin_connect_lane(bleng_core::PeripheralId { value: 1 }, false)
        .unwrap();
    block(super::reopen(&handle(&app))).unwrap();
    assert!(host.reserve_submission(&old).is_err());
    let result = reservation.commit(crate::pending::Submitted::Connect {
        command: handoff.operation,
        lane: handoff.lane,
    });
    assert_eq!(result.unwrap_err().code, "bleng.closed");
    assert!(host.links.live().is_empty());
    block(host.retire()).unwrap();
}

// Stop polling after the runtime signals completion, before the IPC future can consume it.
fn abandon_ready_wait<T>(wait: impl Future<Output = Result<T, Failure>>) {
    struct Signal(std::sync::mpsc::Sender<()>);
    impl std::task::Wake for Signal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }
    let (tx, rx) = channel();
    let waker = std::task::Waker::from(Arc::new(Signal(tx)));
    let mut wait = std::pin::pin!(wait);
    match wait
        .as_mut()
        .poll(&mut std::task::Context::from_waker(&waker))
    {
        std::task::Poll::Pending => rx.recv_timeout(WAIT).expect("native wait completes"),
        std::task::Poll::Ready(answer) => {
            answer.unwrap();
        }
    }
}

#[test]
fn lifecycle_abandoned_wait_publishes_control_handles() {
    let app = assembled();
    let host = state(&app);
    let connect = block(commands::begin_connect(state(&app), PEER.to_owned())).unwrap();
    abandon_ready_wait(commands::wait_connect(state(&app), connect.operation, None));
    let [id] = host.links.live()[..] else {
        panic!("lost the successful connect")
    };
    let connection = id.to_string();
    let start = block(commands::begin_scan(state(&app), None, None)).unwrap();
    abandon_ready_wait(commands::wait_scan_started(
        state(&app),
        start.operation,
        None,
    ));
    assert!(host.scan_lane().is_some());
    stop_scan(&app);
    drain_scan(&app);
    let enable = block(commands::begin_subscription(
        state(&app),
        connection.clone(),
        session_of(&app, &connection),
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .unwrap();
    abandon_ready_wait(commands::wait_subscription_enabled(
        state(&app),
        enable.operation,
        None,
    ));
    let mut subscriptions = host.subscription_views();
    assert_eq!(subscriptions.len(), 1);
    let disable = block(commands::begin_disable_subscription(
        state(&app),
        subscriptions.pop().unwrap().subscription,
    ))
    .unwrap();
    terminal(&app, disable);
    disconnect(&app, &connection);
    assert_resource_zero(&app);
}

#[test]
fn lifecycle_reopen_rejects_delayed_bond_lane() {
    let app = assembled();
    let host = state(&app);
    let generation = host.owner_generation();
    let op = block(commands::begin_bond(state(&app), link(&app), None))
        .unwrap()
        .operation;
    let old_lane = host.bond_lane(op).unwrap();
    block(super::reopen(&handle(&app))).unwrap();
    // Replay the publication step after the old submission table was drained.
    let failure = host.put_bond_lane(generation, op, old_lane).unwrap_err();
    assert_eq!(failure.code, "bleng.closed");
    assert!(host.bond_lane(op).is_none());
    assert_resource_zero(&app);
}

#[test]
fn lifecycle_reopen_rejects_old_wait_publication() {
    let app = assembled();
    let host = state(&app);
    let operation = block(commands::begin_connect(state(&app), PEER.to_owned()))
        .unwrap()
        .operation;
    let (guard, (command, lane)) = host
        .begin_wait_matching(operation, "wait_connect", |submitted| {
            submitted.into_connect()
        })
        .unwrap();
    // Prove the old link actually succeeded before retiring it with its result unclaimed.
    let query = block(commands::begin_device_query(
        state(&app),
        bleng_core::DeviceQueryKind::Connected,
        None,
    ))
    .unwrap();
    assert_eq!(terminal(&app, query).as_array().unwrap().len(), 1);
    block(super::reopen(&handle(&app))).unwrap();
    let current = link(&app);
    let failure = block(
        guard.wait_and_install(command, 5_000, move |state, connection| {
            state.install_link(connection, lane);
        }),
    )
    .unwrap_err();
    assert_eq!(failure.code, "bleng.closed");
    assert_eq!(host.links.live(), vec![current.parse::<u64>().unwrap()]);
    assert_resource_zero(&app);
}

#[test]
fn lifecycle_dropped_pending_wait_keeps_one_claim_and_cancel_control() {
    let app = assembled();
    let host = state(&app);
    let op = block(commands::begin_connect(
        state(&app),
        BLOCKED_PEER.to_owned(),
    ))
    .unwrap()
    .operation;
    {
        let mut wait = std::pin::pin!(commands::wait_connect(state(&app), op, Some(5_000)));
        assert!(
            wait.as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
                .is_pending()
        );
    }
    assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 0);
    let second = block(commands::wait_connect(state(&app), op, Some(100))).unwrap_err();
    assert_eq!(second.code, "bleng.operation_result_consumed");
    let cancel = block(commands::cancel_operation(state(&app), op)).unwrap();
    assert_eq!(cancel.outcome, bleng_core::CancelOutcome::Requested);
    let deadline = std::time::Instant::now() + WAIT;
    while host.submission_or_unknown(op).is_ok() {
        assert!(
            std::time::Instant::now() < deadline,
            "cancelled waiter retained its slot"
        );
        std::thread::yield_now();
    }
    assert!(host.links.live().is_empty());
    assert_resource_zero(&app);
}

#[test]
#[ignore = "offline: repeated owner teardown and submission pressure"]
fn offline_stress_reopen_preserves_capacity_and_reclaims_lane_resources() {
    let app = assembled();
    let host = state(&app);
    for round in 0..128 {
        let old = host.owner().unwrap();
        let stale = host.reserve_submission(&old).unwrap();
        let start = block(commands::begin_scan(state(&app), None, None)).unwrap();
        let connect = block(commands::begin_connect(state(&app), PEER.to_owned())).unwrap();
        abandon_ready_wait(commands::wait_scan_started(
            state(&app),
            start.operation,
            None,
        ));
        abandon_ready_wait(commands::wait_connect(state(&app), connect.operation, None));
        let [id] = host.links.live()[..] else {
            panic!("round {round}: expected one live link")
        };
        let link = id.to_string();
        let enable = block(commands::begin_subscription(
            state(&app),
            link.clone(),
            session_of(&app, &link),
            CHARACTERISTIC.to_owned(),
            bleng_core::NotificationModeRequest::PlatformDefault,
        ))
        .unwrap();
        abandon_ready_wait(commands::wait_subscription_enabled(
            state(&app),
            enable.operation,
            None,
        ));
        assert_eq!(host.subscription_views().len(), 1);
        assert!(host.scan_lane().is_some());
        let pending = block(commands::begin_connect(
            state(&app),
            BLOCKED_PEER.to_owned(),
        ))
        .unwrap();
        assert_eq!(host.prune_submissions_older_than(Duration::ZERO), 0);
        assert_resource_zero(&app);
        assert!(host.submission_or_unknown(pending.operation).is_err());
        block(super::reopen(&handle(&app))).unwrap();
        assert!(host.links.live().is_empty());
        let current = host.owner().unwrap();
        let full: Vec<_> = (0..256)
            .map(|_| host.reserve_submission(&current).unwrap())
            .collect();
        drop(stale);
        let refused = block(commands::begin_scan(state(&app), None, None)).unwrap_err();
        assert_eq!(refused.code, "too_many_pending_operations");
        drop(full);
        assert!(host.pending_scan_session().is_none());
    }
    assert_resource_zero(&app);
}

/// H11: Submission capacity is reserved BEFORE submitting native operations, abandoned slots can
/// be pruned, and `bleng.operation_result_consumed` retires slots once no primary wait is active.
#[test]
fn submission_cap_rejects_before_native_submit_and_prunes_abandoned() {
    let app = assembled();
    let mut ops = Vec::new();
    // `bleng`'s actor command channel (`COMMAND_CHANNEL_CAPACITY = 64`) and waiter registry
    // (`MAX_PENDING = 64`) are bounded, so pace submissions in batches of 32 and await one
    // barrier query between batches. That drains the FIFO actor queue deterministically under
    // heavy CI load while leaving all 256 table slots occupied and unwaited.
    for i in 0..256 {
        let view = block(commands::begin_device_query(
            state(&app),
            bleng_core::DeviceQueryKind::Connected,
            None,
        ))
        .expect("within submission capacity");
        ops.push(view.operation);
        if (i + 1) % 32 == 0 && i + 1 < 256 {
            let barrier = block(commands::begin_device_query(
                state(&app),
                bleng_core::DeviceQueryKind::Connected,
                None,
            ))
            .expect("barrier within submission capacity");
            // Whether the barrier wins the query slot (`Ok`) or is immediately refused by
            // single-flight admission (`bleng.busy.operation`), settling proves the FIFO actor
            // has popped all 32 preceding items and retires the barrier's submission slot.
            match block(commands::wait_operation(
                state(&app),
                barrier.operation,
                Some(5_000),
            )) {
                Ok(_) => {}
                Err(failure) if failure.code == "bleng.busy.operation" => {}
                Err(other) => panic!("unexpected barrier failure: {other:?}"),
            }
        }
    }

    // 257th submission must be rejected BEFORE submitting native work (so `begin_scan` never
    // starts a native scan when the submission table is full).
    let refusal = block(commands::begin_scan(state(&app), None, None))
        .expect_err("257th submission must fail with too_many_pending_operations");
    assert_eq!(refusal.domain, FailureDomain::Submission);
    assert_eq!(refusal.code, "too_many_pending_operations");
    assert!(
        matches!(
            block(commands::status(state(&app)))
                .expect("status is available")
                .scan,
            ScanState::Idle
        ),
        "failed scan reservation must not leave a native scan active"
    );

    // Pruning expired unwaited submissions frees capacity.
    let pruned = state(&app).prune_submissions_older_than(Duration::ZERO);
    assert_eq!(pruned, 256);

    // Verify `bleng.operation_result_consumed` behavior with and without an active wait.
    let op = block(commands::begin_device_query(
        state(&app),
        bleng_core::DeviceQueryKind::Connected,
        None,
    ))
    .expect("fresh submission after prune")
    .operation;

    // With an active primary wait guard held, a concurrent secondary wait that observes
    // `bleng.operation_result_consumed` must NOT delete the slot — even if the primary wait
    // times out and restores the ticket before the secondary wait calls `finish_submission`.
    {
        let app_state = state(&app);
        let (primary, _) = app_state
            .begin_wait_matching(op, "wait_operation", |submitted| {
                submitted.into_generic_wait()
            })
            .expect("primary wait claims guard");
        let (secondary_guard, _) = app_state
            .begin_wait_matching(op, "wait_operation", |submitted| {
                submitted.into_generic_wait()
            })
            .expect("secondary wait claims concurrent guard");
        // Primary times out first (restoring the ticket in `bleng`).
        let timeout: Result<(), Failure> = Err(Failure::terminal(
            bleng_core::OperationKind::QueryDevices,
            bleng::BlengError::Timeout,
        ));
        let _ = app_state.finish_submission(primary, timeout);
        // Stale secondary wait now finishes with `operation_result_consumed`: must NOT delete `op`.
        let secondary: Result<(), Failure> = Err(Failure::operation(
            "bleng.operation_result_consumed",
            "already consumed",
        ));
        let _ = app_state.finish_submission(secondary_guard, secondary);
        assert!(
            app_state.submission_or_unknown(op).is_ok(),
            "slot must survive stale concurrent operation_result_consumed after primary timeout"
        );
    }

    // Once a solo wait observes `bleng.operation_result_consumed` with no overlapping wait,
    // `finish_submission` MUST retire the slot so it never leaks forever.
    let app_state = state(&app);
    let (solo, _) = app_state
        .begin_wait_matching(op, "wait_operation", |submitted| {
            submitted.into_generic_wait()
        })
        .expect("solo wait claims guard");
    let consumed: Result<(), Failure> = Err(Failure::operation(
        "bleng.operation_result_consumed",
        "already consumed",
    ));
    let _ = app_state.finish_submission(solo, consumed);
    assert_eq!(
        state(&app)
            .submission_or_unknown(op)
            .err()
            .expect("slot must be retired once solo wait sees operation_result_consumed")
            .code,
        "unknown_operation"
    );
}

/// H12: `detach_scan` ends observation only; `status().scan` remains active, a second `begin_scan`
/// is refused while the radio is still scanning, and `begin_scan_stop` stops and retires it.
#[test]
fn detach_scan_preserves_control_state_until_stopped() {
    let app = assembled();
    let session = scan(&app, None);

    block(commands::detach_scan(state(&app), Some(session.clone()))).expect("detach_scan succeeds");

    // Control state stays accurate: scan is still active on the radio.
    let status = block(commands::status(state(&app))).expect("status is available");
    assert!(
        matches!(status.scan, ScanState::Active { session: ref active } if active == &session),
        "status().scan must stay active after detach_scan: {:?}",
        status.scan
    );

    // Local observation is detached, without erasing control metadata.
    assert_eq!(
        block(commands::scan_next(
            state(&app),
            Some(session.clone()),
            Some(100)
        ))
        .expect_err("detached scan cannot pull events")
        .code,
        "delivery.detached"
    );

    // Radio is still scanning, so starting a second scan is refused.
    assert_eq!(
        block(commands::begin_scan(state(&app), None, None))
            .expect_err("cannot start second scan while detached scan is still running")
            .code,
        "scan_active"
    );

    // Stopping the detached scan succeeds and transitions status().scan to Idle.
    let stop = block(commands::begin_scan_stop(state(&app), Some(session)))
        .expect("begin_scan_stop succeeds on detached scan");
    terminal(&app, stop);
    assert!(matches!(
        block(commands::status(state(&app)))
            .expect("status after stopping detached scan")
            .scan,
        ScanState::Idle
    ));

    // A fresh scan can now start cleanly.
    let next_session = scan(&app, None);
    assert!(!next_session.is_empty());
    stop_scan(&app);
    drain_scan(&app);
}

/// H12: `detach_subscription` ends observation only; `begin_disable_subscription` still disables
/// the remote CCCD and retires the entry.
#[test]
fn detach_subscription_preserves_control_state_for_disable() {
    let app = assembled();
    let connection = link(&app);
    let session = session_of(&app, &connection);

    let enable = block(commands::begin_subscription(
        state(&app),
        connection.clone(),
        session,
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .expect("subscription submitted");
    let subscribed = block(commands::wait_subscription_enabled(
        state(&app),
        enable.operation,
        Some(5_000),
    ))
    .expect("subscription enabled");

    block(commands::detach_subscription(
        state(&app),
        subscribed.subscription.clone(),
    ))
    .expect("detach_subscription succeeds");

    // Local observation is detached, without erasing control metadata.
    assert_eq!(
        block(commands::subscription_next(
            state(&app),
            subscribed.subscription.clone(),
            Some(100),
        ))
        .expect_err("detached subscription cannot pull values")
        .code,
        "delivery.detached"
    );

    // Live subscription is still enabled remotely, so `status()` still reports it and
    // `begin_disable_subscription` still succeeds!
    assert_eq!(
        block(commands::status(state(&app)))
            .expect("status is available")
            .subscriptions
            .len(),
        1
    );
    let disable = block(commands::begin_disable_subscription(
        state(&app),
        subscribed.subscription.clone(),
    ))
    .expect("begin_disable_subscription must succeed after detach_subscription");
    terminal(&app, disable);

    assert!(
        block(commands::status(state(&app)))
            .expect("status after disable")
            .subscriptions
            .is_empty()
    );
    assert_eq!(
        block(commands::subscription_next(
            state(&app),
            subscribed.subscription,
            Some(100),
        ))
        .expect_err("disabled subscription is retired")
        .code,
        "no_subscription"
    );
}

/// H13: Disconnected subscriptions are excluded from `status()`/`initialize()` while still
/// drainable up to `MAX_DRAINING_SUBSCRIPTIONS`, and oldest draining entries are evicted past cap.
#[test]
fn disconnected_subscriptions_are_excluded_from_status_and_bounded() {
    let app = assembled();
    let connection = link(&app);
    let session = session_of(&app, &connection);

    let enable = block(commands::begin_subscription(
        state(&app),
        connection.clone(),
        session.clone(),
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .expect("subscription submitted");
    let subscribed = block(commands::wait_subscription_enabled(
        state(&app),
        enable.operation,
        Some(5_000),
    ))
    .expect("subscription enabled");

    assert_eq!(
        block(commands::status(state(&app)))
            .expect("status while connected")
            .subscriptions
            .len(),
        1
    );

    // Disconnect and wait for the link end watcher to mark subscriptions disconnected.
    disconnect(&app, &connection);
    let _ = block(commands::connection_end(
        state(&app),
        connection.clone(),
        Some(5_000),
    ))
    .expect("connection end observed");

    // `status()` and `initialize()` must NOT report dead disconnected draining subscriptions.
    assert!(
        block(commands::status(state(&app)))
            .expect("status after disconnect")
            .subscriptions
            .is_empty(),
        "status() must exclude disconnected draining subscriptions"
    );
    assert!(
        block(commands::initialize(state(&app)))
            .expect("initialize after disconnect")
            .subscriptions
            .is_empty(),
        "initialize() must exclude disconnected draining subscriptions"
    );

    // Attempting `begin_disable_subscription` on a disconnected entry cleans it up cleanly after
    // failing rather than leaving a zombie entry behind.
    let sub_id: u64 = subscribed.subscription.parse().expect("numeric sub id");
    if let Ok(disable) = block(commands::begin_disable_subscription(
        state(&app),
        subscribed.subscription.clone(),
    )) {
        let _ = block(commands::wait_operation(
            state(&app),
            disable.operation,
            Some(5_000),
        ));
    }
    assert!(
        state(&app).subscription(sub_id).is_none(),
        "disconnected subscription entry must be cleaned up after disable attempt"
    );

    // Verify draining cap (64): install 80 subscriptions on dead links and assert oldest 16 are evicted.
    let bleng = state(&app).owner().expect("owner is live");
    let conn2 = link(&app);
    let sess2 = session_of(&app, &conn2);
    let enable2 = block(commands::begin_subscription(
        state(&app),
        conn2.clone(),
        sess2,
        CHARACTERISTIC.to_owned(),
        bleng_core::NotificationModeRequest::PlatformDefault,
    ))
    .expect("subscription submitted");
    let sub2 = block(commands::wait_subscription_enabled(
        state(&app),
        enable2.operation,
        Some(5_000),
    ))
    .expect("subscription enabled");
    let template_delivery = state(&app)
        .subscription(sub2.subscription.parse().expect("numeric id"))
        .expect("entry exists")
        .delivery;
    drop(bleng);

    for i in 1..=80u64 {
        let synthetic_conn = 10_000 + i;
        let synthetic_sub = 20_000 + i;
        state(&app).install_subscription(
            synthetic_sub,
            crate::host::SubscriptionEntry {
                actual_mode: None,
                delivery: Arc::clone(&template_delivery),
                target: crate::pending::SubscriptionTarget {
                    connection: synthetic_conn,
                    session: 1,
                    characteristic: 2,
                },
                detached: false,
                draining_since: None,
            },
        );
    }

    // Oldest 16 (20_001..=20_016) must have been evicted; newest 64 (20_017..=20_080) retained.
    for i in 1..=16u64 {
        assert!(
            state(&app).subscription(20_000 + i).is_none(),
            "oldest draining subscription {} should be evicted",
            20_000 + i
        );
    }
    for i in 17..=80u64 {
        assert!(
            state(&app).subscription(20_000 + i).is_some(),
            "newest draining subscription {} should be retained within cap",
            20_000 + i
        );
    }
    // `status()` still reports ONLY the 1 live subscription (`sub2`).
    let views = block(commands::status(state(&app)))
        .expect("status with draining entries")
        .subscriptions;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].subscription, sub2.subscription);
}

/// M13: `retire_on_exit` never panics when plugin state is absent or when invoked inside an active
/// Tokio runtime, and `reopen` waits for any in-flight `retire()` before assembling a new owner.
#[test]
fn retire_on_exit_is_safe_without_state_and_inside_runtime() {
    // App without the plugin installed: must not panic on exit hook.
    let bare = mock_builder()
        .build(mock_context(noop_assets()))
        .expect("bare mock app builds");
    super::retire_on_exit(bare.handle());
    assert!(super::is_retired(bare.handle()));

    // Assembled app: invoking `retire_on_exit` from inside an active Tokio runtime must not panic
    // on nested `block_on` and must retire the owner cleanly.
    let app = assembled();
    let app_handle = handle(&app);
    block(async {
        super::retire_on_exit(&app_handle);
    });
    assert!(super::is_retired(&app_handle));

    // Concurrent `shutdown` + `reopen`: `reopen` must wait for the in-flight retirement to finish
    // before installing the fresh owner.
    let app2 = assembled();
    let h2 = handle(&app2);
    let h2_shutdown = h2.clone();
    let h2_reopen = h2.clone();
    let (shutdown_res, reopen_res) = block(async move {
        let shutdown_task =
            tauri::async_runtime::spawn(async move { super::shutdown(&h2_shutdown).await });
        let reopen_task =
            tauri::async_runtime::spawn(async move { super::reopen(&h2_reopen).await });
        (
            shutdown_task.await.expect("shutdown task joins"),
            reopen_task.await.expect("reopen task joins"),
        )
    });
    shutdown_res.expect("shutdown succeeds");
    reopen_res.expect("reopen succeeds after waiting for in-flight retire");
    assert!(!super::is_retired(&h2));
    block(commands::initialize(state(&app2))).expect("reopened owner is live");
    block(super::shutdown(&h2)).expect("reopened owner retires cleanly");
}

/// M16: `companion_presence_next` retires the failed lane on non-`PullBusy` terminal delivery errors.
#[test]
fn companion_presence_next_retires_lane_on_terminal_delivery_error() {
    let app = assembled();
    block(commands::begin_companion_presence(state(&app))).expect("opens lane");
    let lane = state(&app)
        .companion_presence_lane(None)
        .expect("lane is installed");
    // Simulate a terminal delivery failure without removing the HostState slot directly.
    lane.detach();

    let first = block(commands::companion_presence_next(
        state(&app),
        Some(500),
        None,
    ))
    .expect_err("detached lane fails with delivery.detached");
    assert_eq!(first.code, "delivery.detached");

    // The failed lane must now be retired so subsequent pulls report `no_companion_presence`.
    let second = block(commands::companion_presence_next(
        state(&app),
        Some(500),
        None,
    ))
    .expect_err("failed lane was retired");
    assert_eq!(second.code, "no_companion_presence");
}

/// P2-1: Detached `install_link` and `watch_adapter` tasks from a retired owner generation must
/// never clobber a reopened owner's link registry, subscriptions, or adapter snapshot.
#[test]
fn stale_generation_tasks_cannot_clobber_reopened_owner() {
    let (old_bleng, capabilities) =
        block(assemble_owner(BackendChoice::InMemory, &Default::default()))
            .expect("old owner assembles");
    let state = Arc::new(HostState::new(Arc::clone(&old_bleng), capabilities));
    let old_gen = state.owner_generation();

    // Start a real connection lane on `old_bleng` (connection id 1) and install its link watcher
    // under `old_gen`. Keep `old_bleng` alive separately so its lane end fires *after* reopen.
    let old_handoff = old_bleng
        .begin_connect_lane(bleng_core::PeripheralId { value: 1 }, false)
        .expect("old connect starts");
    let old_conn = block(old_handoff.operation.wait(5_000)).expect("old connect confirms");
    assert_eq!(old_conn.value, 1);
    state.install_link(old_conn, Arc::clone(&old_handoff.lane));

    // Also attach a stale adapter watcher bound to `old_gen`.
    let (stale_tx, stale_rx) = tokio::sync::watch::channel(old_bleng.adapter_snapshot());
    spawn_adapter_watcher(&state, stale_rx, old_gen);

    // Retire the host's owner slot (leaving `old_bleng` still connected via our extra Arc) and
    // reopen with a fresh owner whose connection id also starts at 1.
    let _taken = state.take_owner().0.expect("takes old owner");
    let (new_bleng, _) = block(assemble_owner(BackendChoice::InMemory, &Default::default()))
        .expect("new owner assembles");
    let new_gen = state
        .install_reopened(Arc::clone(&new_bleng))
        .expect("reopen installs fresh owner");
    assert!(new_gen > old_gen);

    let new_handoff = new_bleng
        .begin_connect_lane(bleng_core::PeripheralId { value: 1 }, false)
        .expect("new connect starts");
    let new_conn = block(new_handoff.operation.wait(5_000)).expect("new connect confirms");
    assert_eq!(new_conn.value, 1);
    state.install_link(new_conn, Arc::clone(&new_handoff.lane));

    let gatt_op = new_bleng
        .begin_discover_gatt(new_conn)
        .expect("new gatt discovery starts");
    let gatt = block(gatt_op.wait(5_000)).expect("new gatt discovery completes");
    let sub_handoff = new_bleng
        .begin_enable_notifications_lane(
            new_conn,
            gatt.gatt_session_id,
            bleng_core::GattCharacteristicId { value: 2 },
            bleng_core::NotificationModeRequest::PlatformDefault,
        )
        .expect("new subscription starts");
    let sub_enabled = block(sub_handoff.operation.wait(5_000)).expect("new subscription confirms");
    state.install_subscription(
        1,
        crate::host::SubscriptionEntry {
            actual_mode: sub_enabled.actual_mode,
            delivery: Arc::clone(&sub_handoff.delivery),
            target: crate::pending::SubscriptionTarget {
                connection: new_conn.value,
                session: gatt.gatt_session_id.value,
                characteristic: 2,
            },
            detached: false,
            draining_since: None,
        },
    );

    // Trigger both stale gen-1 tasks *after* reopen:
    // 1. Shut down `old_bleng` so `old_handoff.lane.next_end()` resolves with ConnectionId(1).
    // 2. Push a `PoweredOff` snapshot through `stale_tx`.
    block(old_bleng.shutdown()).expect("old owner retires");
    let stale_off = AdapterSnapshot {
        state: AdapterState::PoweredOff,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: Some("Stale".to_owned()),
    };
    let _ = stale_tx.send(stale_off);
    block(async {
        tokio::time::sleep(Duration::from_millis(50)).await;
    });

    // Reopened owner's state must be untouched.
    assert!(
        state.links.live().contains(&new_conn.value),
        "stale install_link must not end reopened owner's connection 1"
    );
    assert!(
        state.links.retained(new_conn.value).is_none(),
        "stale install_link must not record retained end on reopened owner's connection 1"
    );
    assert_eq!(
        state.subscription_views().len(),
        1,
        "stale install_link must not mark reopened owner's subscription disconnected"
    );
    let (latest_adapter, _) = state.adapter.snapshot().expect("adapter snapshot present");
    assert_eq!(
        latest_adapter.state,
        AdapterState::PoweredOn,
        "stale watch_adapter must not overwrite reopened owner's adapter state"
    );

    // Clean up reopened owner.
    block(state.retire()).expect("reopened owner retires cleanly");
}

#[test]
fn shutdown_retires_open_scan_lane_as_owner_retired_not_detached() {
    let app = assembled();
    let app_handle = handle(&app);
    block(commands::initialize(state(&app))).expect("initialized");
    let start = block(commands::begin_scan(state(&app), None, None)).expect("scan begins");
    let started = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        Some(5_000),
    ))
    .expect("scan starts");
    let lane = state(&app).scan_lane().expect("scan lane installed");
    assert_eq!(lane.session.value.to_string(), started.session);
    // Drain the initial fake advertisement so the next pull blocks waiting for scan events.
    let first = block(lane.delivery.next_event()).expect("initial advertisement");
    assert!(matches!(
        first,
        bleng::lanes::ScanEvent::Advertisement { .. }
    ));

    // Start a pull on the delivery, then retire the host owner. Because `take_owner` no longer
    // detaches observation deliveries prematurely, `Bleng::shutdown()` must revoke the lane as
    // `OwnerRetired` instead of misreporting `Detached`.
    let ended = block(async {
        let delivery = Arc::clone(&lane.delivery);
        let pull = tokio::spawn(async move { delivery.next_event().await });
        tokio::task::yield_now().await;
        super::shutdown(&app_handle)
            .await
            .expect("owner retires cleanly");
        pull.await.expect("pull join")
    });
    assert!(
        matches!(ended, Err(bleng::lanes::ScanDeliveryError::OwnerRetired)),
        "expected OwnerRetired across owner shutdown, got {ended:?}"
    );
}

#[test]
fn adapter_next_without_installed_state_returns_shutting_down() {
    let app = tauri::test::mock_app();
    let failure = block(super::adapter_next(app.handle(), 0, Some(100)))
        .expect_err("adapter_next before plugin install must fail closed, not panic");
    assert_eq!(failure.code, Failure::shutting_down().code);
}

#[test]
fn invalid_timeout_or_wrong_wait_verb_does_not_disturb_submission_slot() {
    let app = assembled();
    let start = block(commands::begin_scan(state(&app), None, None)).expect("scan begins");
    // Wrong verb (`wait_connect`) and invalid timeout (0 ms) must reject before mutating wait_epoch.
    let bad_timeout = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        Some(0),
    ))
    .expect_err("zero timeout rejected");
    assert_eq!(bad_timeout.code, "invalid_timeout");
    let wrong_verb = block(commands::wait_connect(
        state(&app),
        start.operation,
        Some(5_000),
    ))
    .expect_err("wrong wait verb rejected");
    assert_eq!(wrong_verb.code, "wrong_operation");

    // The submission remains intact for the matching wait verb.
    let started = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        Some(5_000),
    ))
    .expect("matching wait_scan_started still succeeds");
    assert!(!started.session.is_empty());
}

#[test]
fn dropped_wait_operation_for_stop_scan_is_cancel_safe_and_retires_scan() {
    let app = assembled();
    let start = block(commands::begin_scan(state(&app), None, None)).expect("scan begins");
    let started = block(commands::wait_scan_started(
        state(&app),
        start.operation,
        Some(5_000),
    ))
    .expect("scan starts");
    let stop = block(commands::begin_scan_stop(
        state(&app),
        Some(started.session.clone()),
    ))
    .expect("scan stop submits");

    // Poll the IPC wait future once so it spawns the detached wait task, then drop it to simulate
    // a webview reload mid-wait; the spawned task must still settle the host scan state.
    block(async {
        {
            let mut wait = std::pin::pin!(commands::wait_operation(
                state(&app),
                stop.operation,
                Some(5_000),
            ));
            let waker = std::task::Waker::noop();
            let mut cx = std::task::Context::from_waker(waker);
            let _ = std::future::Future::poll(wait.as_mut(), &mut cx);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    });

    // A follow-up `begin_scan` succeeds because `StopScan` marked the prior scan natively ended.
    let next = block(commands::begin_scan(state(&app), None, None))
        .expect("scan slot retired cleanly even after IPC wait future drop");
    let _ = block(commands::wait_scan_started(
        state(&app),
        next.operation,
        Some(5_000),
    ))
    .expect("second scan starts");
}

#[test]
fn multi_webview_isolation_prevents_observer_from_waiting_or_cancelling_privileged_operations() {
    let app = assembled();
    block(commands::initialize(state(&app))).unwrap();
    let host = state(&app);

    // Privileged webview submits a device query operation.
    let privileged_op = block(commands::begin_device_query_for_webview(
        &host,
        Some("admin"),
        bleng_core::DeviceQueryKind::Connected,
        None,
    ))
    .expect("privileged submission succeeds");

    // Unprivileged observer webview cannot wait on or cancel admin's operation ID.
    let stolen = block(commands::wait_operation_for_webview(
        &host,
        Some("observer"),
        privileged_op.operation,
        Some(5_000),
    ))
    .expect_err("observer must not steal privileged operation result");
    assert_eq!(stolen.code, "unknown_operation");

    let cancelled = block(commands::cancel_operation_for_webview(
        &host,
        Some("observer"),
        privileged_op.operation,
    ))
    .expect_err("observer must not cancel privileged operation");
    assert_eq!(cancelled.code, "unknown_operation");

    // Privileged webview still consumes its own operation cleanly.
    let value = block(commands::wait_operation_for_webview(
        &host,
        Some("admin"),
        privileged_op.operation,
        Some(5_000),
    ))
    .expect("admin can wait on its own operation");
    assert!(value.is_array());
}

#[test]
fn begin_adopt_platform_rejects_oversized_identity_with_input_error() {
    let app = assembled();
    block(commands::initialize(state(&app))).unwrap();
    let oversized = "x".repeat(bleng_core::MAX_PLATFORM_ID_BYTES + 1);
    let err = block(commands::begin_adopt_platform(state(&app), oversized))
        .expect_err("oversized platform id must fail input validation");
    assert_eq!(err.domain, FailureDomain::Input);
    assert_eq!(err.code, "invalid_platform_id");
}

#[test]
fn failed_begin_scan_preserves_unread_ended_scan_lane_and_fresh_ended_start_not_pruned() {
    let app = assembled();
    block(commands::initialize(state(&app))).unwrap();
    let started = scan(&app, None);
    let stop = block(commands::begin_scan_stop(state(&app), Some(started))).unwrap();
    block(commands::wait_operation(
        state(&app),
        stop.operation,
        Some(5_000),
    ))
    .unwrap();

    // A rejected replacement begin_scan (invalid filter) must leave the ended scan lane intact so
    // the caller can still drain its final Ended event.
    let bad = bleng_core::ScanFilters {
        service_uuids: vec!["not-a-uuid".to_owned()],
        ..bleng_core::ScanFilters::default()
    };
    let err = block(commands::begin_scan(state(&app), None, Some(bad))).unwrap_err();
    assert_eq!(err.code, "invalid_filter");
    assert!(
        state(&app).scan_lane().is_some(),
        "failed begin_scan must not destroy unread ended scan lane"
    );

    // A fresh (< TTL) ended ScanStart slot must not be pruned prematurely by prune_locked.
    let unwaited = block(commands::begin_scan(state(&app), Some(1), None)).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(
        state(&app).prune_submissions_older_than(Duration::from_secs(300)),
        0,
        "fresh ScanStart below TTL must not be pruned"
    );
    assert!(
        state(&app)
            .submission_or_unknown(unwaited.operation)
            .is_ok()
    );
}
