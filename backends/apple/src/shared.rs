//! Shared backend state wrapper, watchdog expiry, and scan matching helpers.

use std::sync::Arc;
use std::time::Duration;

use bleng_backend_kit::lane::QueuedOperation;
use bleng_core::{AdvertisementObservation, BleErrorCategory, BleEvent, ConnectionId};
use objc2_core_bluetooth::CBPeripheral;

use crate::gatt::drive_io;
use crate::mapper;
use crate::model::{State, WatchdogKind};

/// The backend's shared state: [`bleng_backend_kit::shared::Shared`] over this platform's `State`,
/// which is where the "mutate under the lock, deliver after it" rule lives.
pub(crate) type Shared = bleng_backend_kit::shared::Shared<State>;

impl bleng_backend_kit::shared::EventSink for State {
    fn ingress(&self) -> Option<Arc<bleng_core::BackendEventIngressHandle>> {
        self.ingress.clone()
    }

    fn observe_emitted(&mut self, events: &[BleEvent]) {
        self.completed.observe_events(events);
    }
}

/// One backend's state, ready to share.
pub(crate) fn shared(io_timeout: Duration) -> Shared {
    Shared::new(State::new(io_timeout))
}

/// Expires one armed watchdog, if its token is still current. Runs on the timer thread.
///
/// * A GATT operation or discovery CoreBluetooth accepted and never answered retires the link
///   fail-closed: the active operation (or discovery) reports a timeout, queued work reports an
///   abort, and the link is marked `Retiring` before CoreBluetooth is asked to drop it, so a late
///   callback cannot complete a new operation.
/// * A write parked for write capacity was never handed to CoreBluetooth, so nothing native can
///   answer late: only that write times out and the lane moves on; the link stays up.
/// * An orphan fence (see `Connection::orphan`) whose native reply never came is lifted.
///
/// Every CoreBluetooth message is sent inside the same state-lock section that decided it, so a
/// command that reuses the peer (a new `connect`) is ordered strictly before or after the cancel.
pub(crate) fn expire(shared: &Shared, connection_value: u64, token: u64) {
    shared.act(|state, events| expire_locked(state, connection_value, token, events));
}

/// [`expire`]'s lock section, separated so the state machine can be tested without a sink.
pub(crate) fn expire_locked(
    state: &mut State,
    connection_value: u64,
    token: u64,
    events: &mut Vec<BleEvent>,
) {
    let connection_id = ConnectionId {
        value: connection_value,
    };
    let timers = state.timers.clone();
    let Some(connection) = state.connection_mut(connection_id) else {
        return;
    };
    if connection.orphan_watchdog.take_if_matching(token).is_some() {
        tracing::warn!(
            target: "bleng_backend_apple::watchdog",
            connection = connection_value,
            "CoreBluetooth never answered a request whose GATT session was invalidated; lifting the lane fence"
        );
        connection.clear_orphan(timers.as_ref());
        drive_io(state, connection_id, events);
        return;
    }
    let Some(kind) = connection.watchdog.take_if_matching(token) else {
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
        WatchdogKind::CancelConnectDrain => {
            let has_pending_reconnect = matches!(
                state.connection(connection_id).map(|c| c.phase),
                Some(crate::model::ConnectionPhase::CancellingConnect {
                    pending_reconnect: Some(_),
                })
            );
            if !has_pending_reconnect {
                cancel_native_link(state, connection_id);
            }
            let Some(connection) = state.remove_connection(connection_id) else {
                return;
            };
            if let crate::model::ConnectionPhase::CancellingConnect {
                pending_reconnect: Some(pending),
            } = connection.phase
            {
                crate::connection::promote_pending_reconnect(
                    state,
                    pending,
                    connection.identifier,
                    events,
                );
            }
        }
        WatchdogKind::Disconnect => {
            cancel_native_link(state, connection_id);
            let Some(connection) = state.remove_connection(connection_id) else {
                return;
            };
            let disconnect_timeout = bleng_backend_kit::event_error(
                BleErrorCategory::Timeout,
                "CoreBluetooth never reported disconnect before the watchdog expired",
            );
            match connection.phase {
                crate::model::ConnectionPhase::CancellingConnect { pending_reconnect } => {
                    if let Some(pending) = pending_reconnect {
                        crate::connection::promote_pending_reconnect(
                            state,
                            pending,
                            connection.identifier,
                            events,
                        );
                    }
                }
                crate::model::ConnectionPhase::Disconnecting {
                    command,
                    pending_connect,
                } => {
                    if pending_connect && let Some(connect_cmd) = connection.connect_command {
                        events.push(command_completed(
                            connect_cmd,
                            Some(disconnect_timeout.clone()),
                        ));
                    }
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: None,
                        connection_id,
                        result: bleng_core::ConnectionStateResult::Err {
                            error: disconnect_timeout.clone(),
                        },
                    });
                    events.push(command_completed(command, Some(disconnect_timeout)));
                }
                crate::model::ConnectionPhase::Retiring => {
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: None,
                        connection_id,
                        result: bleng_core::ConnectionStateResult::Err {
                            error: disconnect_timeout,
                        },
                    });
                }
                crate::model::ConnectionPhase::Connecting
                | crate::model::ConnectionPhase::Connected => {}
            }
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
        manager
            .as_ref()
            .cancelPeripheralConnection(peripheral.as_ref());
    }
}

/// Contains a panic raised while handling one CoreBluetooth delegate callback.
///
/// The callback's own events are already lost (its state section unwound), so the backend fails
/// closed instead of guessing what was half-done: the panic is reported as a `BackendError`, and
/// when the callback named a connected peer, that link is retired like a watchdog expiry so every
/// command still pending on it receives a terminal. A connecting or disconnecting link is left to
/// the platform callback it is already waiting for.
pub(crate) fn fail_closed_after_panic(
    state: &mut State,
    callback: &str,
    peripheral: Option<&CBPeripheral>,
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
    let Some(connection_id) = peripheral.and_then(|peripheral| {
        state
            .connection_by_identifier
            .get(&identifier_of(peripheral))
            .copied()
    }) else {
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
    // If a `didConnect`/`didFailToConnect` callback panicked during `Connecting` (or while
    // draining a cancelled connect with a parked reconnect), no other platform callback may arrive
    // to settle the pending connect; fail it closed now.
    let phase = state.connection(connection_id).map(|link| link.phase);
    match phase {
        Some(crate::model::ConnectionPhase::Connecting) => {
            cancel_native_link(state, connection_id);
            if let Some(connection) = state.remove_connection(connection_id) {
                crate::connection::push_connect_failure(&connection, failure, events);
            }
        }
        Some(crate::model::ConnectionPhase::CancellingConnect {
            pending_reconnect: Some(_),
        }) => {
            cancel_native_link(state, connection_id);
            if let Some(connection) = state.remove_connection(connection_id)
                && let crate::model::ConnectionPhase::CancellingConnect {
                    pending_reconnect: Some(pending),
                } = connection.phase
            {
                crate::connection::push_pending_reconnect_failure(pending, failure, events);
            }
        }
        _ => {}
    }
}

pub(crate) use bleng_backend_kit::command_completed;

pub(crate) fn identifier_of(peripheral: &CBPeripheral) -> String {
    let uuid = unsafe { peripheral.identifier() };
    mapper::ns_uuid_string(&uuid)
}

/// The Apple scan predicate.
///
/// CoreBluetooth already applied the native service filter, so a non-empty `service_uuids` is not
/// re-checked against the advertised payload: an overflow advertisement can omit the service even
/// though it matched. The predicates themselves live in `bleng-backend-kit`, so this backend and the
/// Android one cannot disagree about a name prefix or an absent RSSI.
pub(crate) fn matches_options(
    options: &bleng_core::ScanOptions,
    observation: &AdvertisementObservation,
) -> bool {
    bleng_backend_kit::scan::matches(
        options,
        bleng_backend_kit::scan::Facts {
            local_name: observation.local_name.as_deref(),
            rssi: observation.rssi,
            manufacturer_data: &observation.manufacturer_data,
        },
    )
}
