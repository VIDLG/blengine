//! Watchdog expiry, link retirement, and panic containment for CoreBluetooth.

use bleng_backend_kit::lane::QueuedOperation;
use bleng_core::{BleErrorCategory, BleEvent, ConnectionId};

use crate::gatt::drive_io;
use crate::mapper;
use crate::model::{ConnectionPhase, State, WatchdogKind};
use crate::shared::{Shared, command_completed};

/// Expires one armed watchdog, if its token is still current. Runs on the timer thread.
///
/// * A GATT operation or discovery CoreBluetooth accepted and never answered retires the link
///   fail-closed: the active operation (or discovery) reports a timeout, queued work reports an
///   abort, and the link is marked `Retiring` before CoreBluetooth is asked to drop it, so a late
///   callback cannot complete a new operation.
/// * A write parked for write capacity was never handed to CoreBluetooth, so nothing native can
///   answer late: only that write times out and the lane moves on; the link stays up.
/// * An unanswered orphan retires the link too: a deadline cannot drain a native callback.
///
/// Every CoreBluetooth message is sent inside the same state-lock section that decided it, so a
/// command that reuses the peer (a new `connect`) is ordered strictly before or after the cancel.
pub(crate) fn expire(shared: &Shared, connection_value: u64, token: u64) {
    objc2::rc::autoreleasepool(|_| {
        shared.act(|state, events| expire_locked(state, connection_value, token, events));
    });
}

/// [`expire`]'s lock section, separated so the state machine can be tested without a sink.
pub(crate) fn expire_locked(
    state: &mut State,
    connection_value: u64,
    token: u64,
    events: &mut Vec<BleEvent>,
) {
    if state.disposed {
        return;
    }
    if connection_value == 0 && state.recovery_watchdog.take_if_matching(token).is_some() {
        events.push(BleEvent::BackendError {
            error: bleng_backend_kit::event_error(
                BleErrorCategory::Timeout,
                "the replacement CoreBluetooth manager did not report its state before the deadline",
            ),
        });
        return;
    }
    let connection_id = ConnectionId {
        value: connection_value,
    };
    let Some(connection) = state.connection_mut(connection_id) else {
        return;
    };
    let kind = if connection.orphans.expire_matching(token) {
        WatchdogKind::Io
    } else if let Some(kind) = connection.watchdog.take_if_matching(token) {
        kind
    } else {
        return;
    };
    let timeout = bleng_backend_kit::event_error(
        BleErrorCategory::Timeout,
        "the Apple GATT operation watchdog expired",
    );
    match kind {
        WatchdogKind::WriteCapacity(command) => {
            connection.waiting_for_capacity = false;
            if connection
                .io
                .front()
                .is_some_and(|operation| operation.command_id() == command)
            {
                let _ = connection.io.pop_front();
                events.push(command_completed(
                    command,
                    Some(bleng_backend_kit::event_error(
                        BleErrorCategory::Timeout,
                        "CoreBluetooth reported no write-without-response capacity before the watchdog expired",
                    )),
                ));
            }
            drive_io(state, connection_id, events);
        }
        WatchdogKind::CancelConnectDrain | WatchdogKind::Disconnect => {
            cancel_native_link(state, connection_id);
            let Some(connection) = state.quarantine_connection(connection_id) else {
                return;
            };
            let disconnect_timeout = bleng_backend_kit::event_error(
                BleErrorCategory::Timeout,
                "CoreBluetooth never reported disconnect before the watchdog expired",
            );
            fail_quarantined_link(connection, disconnect_timeout, events);
        }
        WatchdogKind::Io | WatchdogKind::Discovery => {
            let aborted = bleng_backend_kit::event_error(
                BleErrorCategory::OperationAborted,
                "the Apple link retired a queued operation after its watchdog expired",
            );
            let discovery_error = if kind == WatchdogKind::Discovery {
                &timeout
            } else {
                &aborted
            };
            if state.retire_link(connection_id, discovery_error, &timeout, &aborted, events) {
                cancel_native_link(state, connection_id);
            }
        }
    }
}

/// Emits terminal link events for a quarantined non-`Connected` connection whose native terminal
/// timed out or unwound in a contained panic.
fn fail_quarantined_link(
    connection: crate::model::Connection,
    error: bleng_core::BleEventError,
    events: &mut Vec<BleEvent>,
) {
    let connection_id = connection.id;
    match connection.phase {
        ConnectionPhase::Connecting => {
            crate::connection::push_connect_failure(&connection, error, events);
        }
        ConnectionPhase::CancellingConnect { pending_reconnect } => {
            if let Some(pending) = pending_reconnect {
                crate::connection::push_pending_reconnect_failure(pending, error, events);
            }
        }
        ConnectionPhase::Disconnecting {
            command,
            pending_connect,
        } => {
            if pending_connect && let Some(connect_cmd) = connection.connect_command {
                events.push(command_completed(connect_cmd, Some(error.clone())));
            }
            bleng_backend_kit::push_disconnect_failed(events, command, connection_id, error);
        }
        ConnectionPhase::Retiring => {
            events.push(BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id,
                result: bleng_core::ConnectionStateResult::Err { error },
            });
        }
        ConnectionPhase::Connected => {}
    }
}

/// Asks CoreBluetooth to drop one link the state already retired. Call it under the state lock.
///
/// The peripheral's delegate is detached first, so nothing the peer still sends reaches the
/// retired link; `didDisconnectPeripheral:` is a central-manager callback and still arrives.
pub(crate) fn cancel_native_link(state: &State, connection_id: ConnectionId) {
    let Some(connection) = state.connection(connection_id) else {
        return;
    };
    let (Some(manager), Some(peripheral)) = (
        state.manager.as_ref(),
        state.peripheral(connection.peripheral_id),
    ) else {
        return;
    };
    unsafe {
        peripheral.as_ref().setDelegate(None);
        if manager.as_ref().state() == objc2_core_bluetooth::CBManagerState::PoweredOn {
            manager
                .as_ref()
                .cancelPeripheralConnection(peripheral.as_ref());
        }
    }
}

/// Contains a panic raised while handling one CoreBluetooth delegate callback.
///
/// The callback's own events are already lost (its state section unwound), so the backend fails
/// closed instead of guessing what was half-done: the panic is reported as a `BackendError`, and
/// when the callback named a peer, that link is retired or quarantined immediately so no command
/// or teardown phase is left stranded until the 30s watchdog.
pub(crate) fn fail_closed_after_panic(
    state: &mut State,
    callback: &str,
    identifier: Option<&str>,
    events: &mut Vec<BleEvent>,
) {
    if state.disposed {
        return;
    }
    let detail =
        format!("the Apple backend contained a panic in the CoreBluetooth {callback} callback");
    events.push(BleEvent::BackendError {
        error: mapper::internal_error(&detail),
    });
    let Some(connection_id) =
        identifier.and_then(|id| state.connection_by_identifier.get(id).copied())
    else {
        return;
    };
    let failure = mapper::internal_error(&detail);
    let aborted = bleng_backend_kit::event_error(
        BleErrorCategory::OperationAborted,
        "the Apple link retired a pending operation after a contained callback panic",
    );
    if state.retire_link(connection_id, &failure, &failure, &aborted, events) {
        cancel_native_link(state, connection_id);
        return;
    }
    // Any non-`Connected` lifecycle (`Connecting`, `CancellingConnect`, `Disconnecting`,
    // `Retiring`) may never receive another callback if its terminal callback just panicked;
    // quarantine it fail-closed now so no caller hangs waiting on the 30s watchdog.
    if state.connection(connection_id).is_some() {
        cancel_native_link(state, connection_id);
        if let Some(connection) = state.quarantine_connection(connection_id) {
            fail_quarantined_link(connection, failure, events);
        }
    }
}
