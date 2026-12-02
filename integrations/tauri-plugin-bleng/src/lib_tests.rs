//! The adapter is a **typed command surface**, not a frame tunnel: every test drives one named
//! command and asserts on the typed answer or on the items its channel carried.
//!
//! These tests run through `tauri::test::MockRuntime`, so the plugin's setup hook, the managed
//! state, the command bodies and the channel/emit paths are the production ones. What they cannot
//! prove is the JS bridge itself (ACL resolution, a real `invoke` from a webview) and the radio —
//! those need a launched app.

use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use bleng_host::{AdapterSnapshot, AdapterState, AuthorizationState, Host};
use serde_json::Value as Json;
use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};
use tauri::{AppHandle, Manager, State};

use super::*;
use crate::commands;
use crate::host::HostState;

/// How long a lane may take to produce its next item before the test calls it a hang.
const WAIT: Duration = Duration::from_secs(10);

type TestApp = tauri::App<MockRuntime>;

/// The fake backend's one peer, its service, characteristic and descriptor. These are the ids
/// `testkits/blehub-testkit`'s `environment` half publishes; a change there must change this test.
const PEER: &str = "1";
const CHARACTERISTIC: &str = "2";
const BLOCKED_PEER: &str = "98";
/// The fake's peer that drops its own link inside the connect.
const FLAKY_PEER: &str = "99";
/// The fake's one descriptor: the characteristic's own CCCD, which a subscription flips.
const DESCRIPTOR: &str = "3";

fn assembled() -> TestApp {
    mock_builder()
        .plugin(init(Backend::Fake))
        .build(mock_context(noop_assets()))
        .expect("the plugin assembles a BLE owner")
}

fn deferred() -> TestApp {
    mock_builder()
        .plugin(init_deferred())
        .build(mock_context(noop_assets()))
        .expect("the deferred plugin installs an empty state")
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

/// Polls `probe` until it reports `expected`.
///
/// Adapter observations are pushed by the fake backend and fan out on a spawned pump, so the
/// command that asked for the change returns before the plugin's bookkeeping has recorded it.
fn eventually<T: PartialEq + std::fmt::Debug>(
    mut probe: impl FnMut() -> Option<T>,
    expected: T,
    what: &str,
) -> T {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        match probe() {
            Some(actual) if actual == expected => return actual,
            Some(actual) if std::time::Instant::now() >= deadline => {
                panic!("{what}: still {actual:?} after {WAIT:?}, expected {expected:?}")
            }
            None if std::time::Instant::now() >= deadline => {
                panic!("{what}: never answered within {WAIT:?}")
            }
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// Connects to the fake's only peer and returns its connection id.
fn link(app: &TestApp) -> String {
    let operation = block(commands::begin_connect(
        handle(app),
        state(app),
        PEER.to_owned(),
    ))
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
    let submitted = block(commands::begin_scan(handle(app), state(app), millis, None))
        .expect("the fake accepts a scan");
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
    let submitted =
        block(commands::begin_scan_stop(state(app))).expect("a scan lane is open in this window");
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
        let item = json(&block(commands::scan_next(state(app), Some(1_000))).expect("a lane item"));
        if item["kind"] == "ended" {
            return item;
        }
    }
    panic!("the scan lane never reported its end");
}

#[test]
fn initialize_reports_the_live_owner() {
    let app = assembled();
    let start = block(commands::initialize(handle(&app), state(&app))).expect("the owner is live");
    assert_eq!(
        start.platform.to_string(),
        "test",
        "the fake reports the test platform"
    );
    assert!(!start.scanning);
    assert!(start.connections.is_empty());
    assert!(start.subscriptions.is_empty());
    assert!(
        ["powered_on", "powered_off", "unavailable", "unknown"]
            .contains(&start.adapter.state.to_string().as_str()),
        "the adapter state is one of the contract's labels: {}",
        start.adapter.state
    );
}

#[test]
fn status_reports_the_adapter_the_owner_last_observed() {
    let app = assembled();
    // `initialize` powers the fake radio on, so assembly's seed is `powered_on`.
    let start = block(commands::status(state(&app))).expect("status is available");
    assert_eq!(
        start.adapter.state.to_string(),
        "powered_on",
        "the fake starts powered on"
    );

    block(commands::begin_adapter_control(
        handle(&app),
        state(&app),
        false,
    ))
    .expect("the fake accepts a power change");

    // `Host::adapter_snapshot` is the state at assembly and would still say `powered_on`;
    // the plugin's adapter lane is what keeps the reported radio current.
    let state_label = eventually(
        || {
            block(commands::status(state(&app)))
                .ok()
                .map(|view| view.adapter.state.to_string())
        },
        "powered_off".to_owned(),
        "status after a power toggle",
    );
    assert_eq!(state_label, "powered_off");
}

#[test]
fn a_scan_pulls_advertisements_from_its_lane() {
    let app = assembled();
    let session = scan(&app, None);

    let advertisement = json(
        &block(commands::scan_next(state(&app), Some(5_000)))
            .expect("the lane delivers the peer's advertisement"),
    );
    assert_eq!(advertisement["kind"], "advertisement");
    assert_eq!(advertisement["peripheral"], PEER);
    assert_eq!(advertisement["name"], "FakePeripheral");
    assert!(
        block(commands::status(state(&app)))
            .expect("status is available while scanning")
            .scanning
    );
    assert!(!session.is_empty());

    stop_scan(&app);

    // The stop receipt is not the lane's terminal: `isScanning` stays true until the window
    // observes the end, exactly as the React Native surface reports it.
    assert!(
        block(commands::status(state(&app)))
            .expect("status is available after the stop receipt")
            .scanning
    );
    let ended = drain_scan(&app);
    assert_eq!(ended["kind"], "ended");
    assert_eq!(ended["reason"], "requested");

    // The observed terminal retires the lane, so nothing can pull it twice.
    assert_eq!(
        block(commands::scan_next(state(&app), Some(1_000)))
            .expect_err("a stopped scan has no lane")
            .code,
        "no_scan"
    );
    assert!(
        !block(commands::status(state(&app)))
            .expect("status is available after a scan")
            .scanning
    );
}

/// A bounded scan ends without anybody calling `begin_scan_stop`, so its terminal has to be
/// *pullable*.
#[test]
fn a_bounded_scan_reports_its_end_through_the_lane() {
    let app = assembled();
    scan(&app, Some(30));

    let mut ended = false;
    for _ in 0..20 {
        match block(commands::scan_next(state(&app), Some(1_000))) {
            Ok(view) if json(&view)["kind"] == "ended" => {
                ended = true;
                break;
            }
            Ok(_) => continue,
            Err(error) => panic!("the lane failed before its terminal: {}", error.message),
        }
    }
    assert!(ended, "a bounded scan must report its own end");
    assert!(
        !block(commands::status(state(&app)))
            .expect("status is available")
            .scanning,
        "an observed terminal retires the lane"
    );
}

#[test]
fn a_second_scan_is_refused_while_one_is_open() {
    let app = assembled();
    scan(&app, None);
    let refusal = block(commands::begin_scan(handle(&app), state(&app), None, None))
        .expect_err("one scan lane per window");
    assert_eq!(refusal.code, "scan_active");
    assert_eq!(refusal.domain, FailureDomain::Submission);
    stop_scan(&app);
    // Drain the lane's terminal so the entry retires, then the window owns no scan at all.
    drain_scan(&app);
    let no_lane =
        block(commands::begin_scan_stop(state(&app))).expect_err("already stopped and observed");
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
    assert_eq!(read["value"], bleng_protocol::base64_encode(b"hello"));

    terminal(
        &app,
        block(commands::begin_write_characteristic(
            state(&app),
            connection.clone(),
            session.clone(),
            CHARACTERISTIC.to_owned(),
            bleng_protocol::base64_encode(b"world"),
            bleng_protocol::WriteTypeDto::WithResponse,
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
    assert_eq!(reread["value"], bleng_protocol::base64_encode(b"world"));

    let enabled = block(commands::begin_subscription(
        state(&app),
        connection.clone(),
        session.clone(),
        CHARACTERISTIC.to_owned(),
        bleng_protocol::NotificationModeDto::PlatformDefault,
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
            connection.clone(),
            session.clone(),
            subscribed.subscription.clone(),
            CHARACTERISTIC.to_owned(),
            Some(5_000),
        ))
        .expect("the lane delivers the peer's value"),
    );
    assert_eq!(value["kind"], "value");
    assert_eq!(value["subscription"], subscribed.subscription.as_str());
    assert_eq!(value["value"], bleng_protocol::base64_encode(b"notify"));

    terminal(
        &app,
        block(commands::begin_disable_subscription(
            state(&app),
            connection.clone(),
            session.clone(),
            subscribed.subscription.clone(),
        ))
        .expect("the fake submits a disable"),
    );

    assert_eq!(
        block(commands::subscription_next(
            state(&app),
            connection.clone(),
            session.clone(),
            subscribed.subscription.clone(),
            CHARACTERISTIC.to_owned(),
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
            bleng_protocol::DeviceQueryKindDto::Connected,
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
    let operation = block(commands::begin_connect(
        handle(&app),
        state(&app),
        FLAKY_PEER.to_owned(),
    ))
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
    .by
    .to_string();
    assert_eq!(first, "operator");
    // Retained: the same answer again, not a timeout.
    let second = json(
        &block(commands::connection_end(
            state(&app),
            connection.clone(),
            Some(1_000),
        ))
        .expect("a second pull reads the same retained end"),
    );
    assert_eq!(second["by"], "operator");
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
        assert_eq!(end.by.to_string(), "operator");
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
        let _ = sender.send(answer.map(|end| end.by.to_string()));
    });

    // The link is still up and nothing has ended: the pull is waiting, not refusing.
    assert!(matches!(
        receiver.recv_timeout(Duration::from_millis(200)),
        Err(RecvTimeoutError::Timeout)
    ));

    disconnect(&app, &connection);

    let answered = receiver.recv_timeout(WAIT).expect("the pull settles");
    assert_eq!(answered.expect("the pull returns the end"), "operator");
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
        handle(&app),
        state(&app),
        BLOCKED_PEER.to_owned(),
    ))
    .expect("the fake accepts the submission")
    .operation;
    let cancelled =
        block(commands::cancel_operation(state(&app), operation)).expect("the fake accepts cancel");
    assert_eq!(cancelled.outcome, "requested");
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
fn shutdown_without_a_link_retires() {
    let app = assembled();
    let retired = block(super::shutdown(&handle(&app))).expect("the owner retires");
    assert!(retired.get("callbacks").copied().unwrap_or(0) == 0);
}

#[test]
fn shutdown_after_disconnect_retires() {
    let app = assembled();
    let connection = link(&app);
    disconnect(&app, &connection);
    let retired = block(super::shutdown(&handle(&app))).expect("the owner retires");
    assert!(retired.get("callbacks").copied().unwrap_or(0) == 0);
}

#[test]
fn shutdown_with_a_live_link_retires() {
    let app = assembled();
    link(&app);
    let retired = block(super::shutdown(&handle(&app))).expect("the owner retires");
    assert!(retired.get("callbacks").copied().unwrap_or(0) == 0);
}

#[test]
fn shutdown_retires_the_owner_once() {
    let app = assembled();
    let retired = block(super::shutdown(&handle(&app))).expect("the owner retires");
    assert!(
        retired.get("callbacks").copied().unwrap_or(0) == 0,
        "no callbacks survive retirement: {retired:?}"
    );
    let again = block(super::shutdown(&handle(&app))).expect("a second shutdown is a no-op");
    assert_eq!(
        again, retired,
        "a redundant shutdown repeats the retirement evidence instead of an empty map"
    );
    let refusal = block(commands::status(state(&app))).expect_err("the owner is gone");
    assert_eq!(refusal.code, "bleng.closed");
}

#[test]
fn a_deferred_host_waits_for_its_backend() {
    let app = deferred();
    let shared = state(&app).inner().clone();
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let start = block(commands::initialize_owner(&shared));
        let _ = sender.send(start.map(|view| view.platform.to_string()));
    });

    // Nothing has answered yet: the command is waiting, not refusing.
    assert!(matches!(
        receiver.recv_timeout(Duration::from_millis(200)),
        Err(RecvTimeoutError::Timeout)
    ));

    let owner = block(Host::assemble_with(
        Arc::new(blehub_testkit::environment::FakeBackend::new()),
        "fake",
    ))
    .expect("the fake owner assembles");
    crate::deliver_backend(&handle(&app), owner).expect("the first delivery is accepted");
    let answered = receiver.recv_timeout(WAIT).expect("initialize resolves");
    assert_eq!(
        answered.map_err(|failure| failure.code),
        Ok("test".to_owned())
    );
}

#[test]
fn the_command_surface_is_pinned() {
    // Guest-js pins the same names. A rename on either side fails here instead of in a window,
    // and a window that fails looks exactly like a radio that failed.
    assert_eq!(PLUGIN_NAME, "bleng");
    let names: Vec<&str> = commands().collect();
    assert_eq!(names.len(), 39);
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "no duplicate command names");
    for required in [
        "status",
        "adapter_next",
        "connection_end",
        "scan_next",
        "subscription_next",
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
#[test]
fn adapter_next_reports_the_latest_snapshot_with_its_version() {
    let app = assembled();
    let first = block(commands::adapter_next(state(&app), 0, Some(5_000)))
        .expect("the seeded snapshot is readable");
    assert!(first.version >= 1);

    let changed = AdapterSnapshot {
        state: AdapterState::PoweredOff,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: None,
    };
    state(&app).adapter.track(&changed);

    let second = block(commands::adapter_next(
        state(&app),
        first.version,
        Some(5_000),
    ))
    .expect("the recorded change is readable");
    assert!(second.version > first.version);
    assert_eq!(json(&second.adapter)["state"], "powered_off");

    let idle = block(commands::adapter_next(state(&app), u64::MAX, Some(50)))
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
// `testkits/blehub-testkit`'s `environment` half is the source of both ids.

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
        bleng_protocol::base64_encode(&[0, 0])
    );

    terminal(
        &app,
        block(commands::begin_write_descriptor(
            state(&app),
            connection.clone(),
            session.clone(),
            CHARACTERISTIC.to_owned(),
            DESCRIPTOR.to_owned(),
            bleng_protocol::base64_encode(&[1, 0]),
        ))
        .expect("the fake submits a descriptor write"),
    );
    assert_eq!(
        read_descriptor()["value"],
        bleng_protocol::base64_encode(&[1, 0])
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

    terminal(
        &app,
        block(commands::begin_set_connection_priority(
            state(&app),
            connection.clone(),
            bleng_protocol::ConnectionPriorityDto::High,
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

    // A refresh drops the discovered topology on both sides, so the next discovery is a new
    // session and the old one is no longer addressable.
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
        steps.push((
            json(&step)["state"]
                .as_str()
                .expect("a state label")
                .to_owned(),
            step.ended,
        ));
        if step.ended {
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

    let auto = block(commands::begin_auto_connect(
        handle(&app),
        state(&app),
        PEER.to_owned(),
    ))
    .expect("the submission is accepted")
    .operation;
    let refusal = block(commands::wait_connect(state(&app), auto, Some(5_000)))
        .expect_err("the fake cannot model a standing link");
    assert_eq!(refusal.domain, FailureDomain::Operation);
    assert_eq!(refusal.code, "bleng.dispatch_rejected.not_supported");

    let companion = block(commands::begin_companion_association(
        state(&app),
        Some(vec!["fff0".to_owned()]),
        None,
    ))
    .expect("the submission is accepted")
    .operation;
    let refusal = block(commands::wait_operation(
        state(&app),
        companion,
        Some(5_000),
    ))
    .expect_err("the fake has no companion model");
    assert_eq!(refusal.domain, FailureDomain::Operation);
    assert_eq!(refusal.code, "bleng.dispatch_rejected.not_supported");
}

/// An inventory key is adopted explicitly; a key that is not one is an input refusal.
#[test]
fn an_adopted_inventory_key_is_addressable() {
    let app = assembled();
    let adopted =
        block(commands::adopt_peripheral(PEER.to_owned())).expect("a decimal owner-scoped key");
    assert_eq!(adopted.peripheral, PEER);

    // Adoption connects nothing: the key still submits a normal connect.
    let operation = block(commands::begin_connect(
        handle(&app),
        state(&app),
        adopted.peripheral.clone(),
    ))
    .expect("the adopted key is addressable")
    .operation;
    let connection = block(commands::wait_connect(state(&app), operation, Some(5_000)))
        .expect("the fake confirms the link")
        .connection;
    assert_eq!(connection, PEER);

    let refusal = block(commands::adopt_peripheral("not-a-key".to_owned())).expect_err("not a key");
    assert_eq!(refusal.domain, FailureDomain::Input);
    assert_eq!(refusal.code, "invalid_peripheral_key");
}

/// A submission answered by the wrong `wait_*` is refused, and the submission survives: the caller
/// used the wrong verb, not a stale id.
#[test]
fn a_wait_of_the_wrong_kind_does_not_consume_the_submission() {
    let app = assembled();
    let operation = block(commands::begin_connect(
        handle(&app),
        state(&app),
        PEER.to_owned(),
    ))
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
        block(commands::companion_presence_next(state(&app), Some(10)))
            .expect_err("no lane is open")
            .code,
        "no_companion_presence"
    );

    block(commands::begin_companion_presence(state(&app))).expect("the fake installs a lane");
    let idle = block(commands::companion_presence_next(state(&app), Some(50)))
        .expect_err("the fake reports no associations");
    assert_eq!(idle.domain, FailureDomain::Operation);
    assert_eq!(idle.code, "bleng.timeout");
}

/// A cancel must reach the operation whose own `wait_*` is in flight: the wait clones the
/// submission out of the table and only spends the id after a terminal, so the id stays addressable.
#[test]
fn a_cancel_during_a_wait_reaches_the_same_operation() {
    let app = assembled();
    let operation = block(commands::begin_connect(
        handle(&app),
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
    assert_eq!(cancelled.outcome, "requested");

    let terminal = receiver
        .recv_timeout(WAIT)
        .expect("the parked wait settles")
        .expect_err("a cancelled connect never reports a link");
    assert_eq!(terminal.code, "bleng.cancelled");
}

/// A caller's deadline is not a terminal: the id survives so the operation can still be withdrawn,
/// and the retry that learns the result is gone is what spends it.
#[test]
fn a_deadline_does_not_spend_the_submission() {
    let app = assembled();
    let operation = block(commands::begin_connect(
        handle(&app),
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
    assert_eq!(cancelled.outcome, "requested");

    // The wait itself is one-shot: a retry learns the result is gone, and *that* spends the id.
    let retried = block(commands::wait_connect(
        state(&app),
        operation,
        Some(WAIT.as_millis() as u64),
    ))
    .expect_err("the single wait was already consumed");
    assert_eq!(retried.code, "bleng.operation_result_consumed");
    assert_eq!(
        block(commands::cancel_operation(state(&app), operation))
            .expect_err("the retry spent the id")
            .code,
        "unknown_operation"
    );
}
