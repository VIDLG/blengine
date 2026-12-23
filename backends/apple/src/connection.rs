//! Adapter availability and connection lifecycle transitions for CoreBluetooth.

use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, ConnectionId, ConnectionState,
    ConnectionStateResult, ScanStopResult,
};
use objc2_core_bluetooth::{CBManager, CBManagerAuthorization, CBManagerState};
use objc2_foundation::NSError;

use crate::mapper;
use crate::model::{Connection, ConnectionPhase, PendingReconnect, Recovery, State};
use crate::shared::command_completed;

/// Action a delegate must perform on CoreBluetooth after `handle_connected`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectTransition {
    /// Attach the peripheral delegate: the link is now live.
    SetDelegate,
    /// The caller already started disconnecting while connecting: cancel again.
    CancelLink,
    /// No native action needed.
    None,
}

/// Updates the adapter snapshot and retires active scans/connections when unavailable.
/// Returns any cached `CBPeripheral` handles invalidated by states below `PoweredOff`
/// (e.g., `Resetting`) so the caller drops them outside the state mutex.
pub(crate) fn handle_adapter_state_change(
    state: &mut State,
    code: CBManagerState,
    authorization: CBManagerAuthorization,
    events: &mut Vec<BleEvent>,
) -> Vec<crate::model::PeripheralEntry> {
    if state.disposed {
        return Vec::new();
    }
    // If `CBCentralManager::initWithDelegate:queue:options:` has not yet installed `state.manager`,
    // defer completing `init_command` until `initialize()` finishes storing the manager so a caller
    // unblocked by `init_command` never observes `state.manager == None`.
    if state.initializing {
        state.deferred_init_state = Some((code, authorization));
        return Vec::new();
    }
    // Until the replacement reports its first state, the snapshot belongs to its predecessor.
    let previous = std::mem::take(&mut state.recovery);
    let was_known = previous != Recovery::AwaitingState
        && state.adapter.state != bleng_core::AdapterState::Unknown;
    state.recovery_watchdog.disarm(state.timers.as_ref(), 0);
    let recovering = matches!(previous, Recovery::Lost | Recovery::Queued);
    let was_usable = state.adapter.state == bleng_core::AdapterState::PoweredOn
        && state.adapter.connection_authorization == bleng_core::AuthorizationState::Authorized;
    let snapshot = mapper::adapter_snapshot(code, authorization);
    state.adapter = snapshot.clone();
    let init_command = state.init_command.take();
    events.push(BleEvent::AdapterSnapshotChanged {
        command_id: init_command,
        snapshot,
    });
    if let Some(command) = init_command {
        events.push(command_completed(command, None));
    }
    let Some(error) = mapper::availability_error(code, authorization, "scan") else {
        return Vec::new();
    };
    if let Some(scan) = state.scans.take_active() {
        state.scans.finish_stop(scan.session_id);
        events.push(BleEvent::ScanStopped {
            scan_id: scan.session_id,
            result: ScanStopResult::Err {
                error: error.clone(),
            },
        });
    }
    let timers = state.timers.clone();
    let connection_ids: Vec<u64> = state.connections.keys().copied().collect();
    for id in connection_ids {
        let connection_id = ConnectionId { value: id };
        // Even an idle link can have a queued didDisconnect. The callback identifies only
        // the peer, so reusing it after power returns could retire the next connection.
        let Some(mut connection) = state.quarantine_connection(connection_id) else {
            continue;
        };
        connection.retire_discovery(timers.as_ref(), &error, events);
        let link_error = if error.category == BleErrorCategory::Permission {
            bleng_backend_kit::event_error(
                BleErrorCategory::Permission,
                "CoreBluetooth connection authorization lost",
            )
        } else {
            mapper::connection_error(
                None,
                "the CoreBluetooth adapter became unavailable during the link",
            )
        };
        connection.retire_io(timers.as_ref(), &link_error, &link_error, events);
        // A per-peripheral callback is not guaranteed once the adapter is gone.
        match connection.phase {
            ConnectionPhase::Connecting => push_connect_failure(&connection, link_error, events),
            ConnectionPhase::CancellingConnect { pending_reconnect } => {
                if let Some(pending) = pending_reconnect {
                    push_pending_reconnect_failure(pending, link_error, events);
                }
            }
            ConnectionPhase::Disconnecting {
                pending_connect: true,
                ..
            } => push_connect_failure(&connection, link_error, events),
            ConnectionPhase::Disconnecting {
                command,
                pending_connect: false,
            } => {
                // The caller asked for the link to end, and it has.
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command),
                    connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                });
                events.push(command_completed(command, None));
            }
            ConnectionPhase::Connected | ConnectionPhase::Retiring => {
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: None,
                    connection_id,
                    result: ConnectionStateResult::Err { error: link_error },
                });
            }
        }
    }
    // CBCentralManager.h: a transition below PoweredOff invalidates every CBPeripheral and any
    // restored scan state. Run this before checking `can_replace_manager()` so unadopted restored
    // handles invalidated by `Resetting` do not permanently block manager replacement.
    // Initial Unknown is not a transition and may follow willRestoreState.
    let invalidated = if matches!(
        code,
        CBManagerState::Resetting | CBManagerState::Unsupported | CBManagerState::Unauthorized
    ) || (code == CBManagerState::Unknown && was_known)
    {
        state.clear_invalidated_peripherals()
    } else {
        Vec::new()
    };
    let authorized_loss = (was_usable || recovering)
        && matches!(code, CBManagerState::PoweredOff | CBManagerState::Resetting)
        && authorization == CBManagerAuthorization::AllowedAlways;
    // Unknown can interrupt a loss or a queued replacement. Require a fresh authorized
    // PoweredOn before queueing again, even if an earlier queue turn is still pending.
    let transient_unknown = recovering
        && code == CBManagerState::Unknown
        && matches!(
            authorization,
            CBManagerAuthorization::AllowedAlways | CBManagerAuthorization::NotDetermined
        );
    if (authorized_loss || transient_unknown) && state.can_replace_manager() {
        state.recovery = Recovery::Lost;
    }
    invalidated
}

/// Whether a scan iOS restored should be stopped now: once the adapter is powered on (stopping
/// earlier is API misuse), and only when no scan session has claimed the radio since. Clears the
/// mark either way once powered on, so the decision is taken exactly once.
pub(crate) fn take_restored_scan_stop(state: &mut State, code: CBManagerState) -> bool {
    if state.disposed || !state.restored_scan || code != CBManagerState::PoweredOn {
        return false;
    }
    state.restored_scan = false;
    !state.scans.is_active()
}

pub(crate) fn handle_connected(
    state: &mut State,
    connection_id: ConnectionId,
    events: &mut Vec<BleEvent>,
) -> ConnectTransition {
    let Some(connection) = state.connection_mut(connection_id) else {
        return ConnectTransition::None;
    };
    match connection.phase {
        ConnectionPhase::Connecting => {
            connection.phase = ConnectionPhase::Connected;
            let command = connection.connect_command.take();
            events.push(BleEvent::ConnectionStateChanged {
                command_id: command,
                connection_id,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            });
            if let Some(command) = command {
                events.push(command_completed(command, None));
            }
            ConnectTransition::SetDelegate
        }
        // Repeat the native cancel, but keep the deadline set by the original cancellation.
        ConnectionPhase::CancellingConnect { .. }
        | ConnectionPhase::Disconnecting { .. }
        | ConnectionPhase::Retiring => ConnectTransition::CancelLink,
        ConnectionPhase::Connected => ConnectTransition::None,
    }
}

pub(crate) fn handle_connect_failed(
    state: &mut State,
    connection_id: ConnectionId,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    let timers = state.timers.clone();
    let Some(mut connection) = state.remove_connection(connection_id) else {
        return;
    };
    if let ConnectionPhase::CancellingConnect { pending_reconnect } = connection.phase {
        if let Some(pending) = pending_reconnect {
            promote_pending_reconnect(state, pending, connection.identifier, events);
        }
        return;
    }
    let failure =
        mapper::connection_error(error, "CoreBluetooth failed to connect to the peripheral");
    connection.retire_io(timers.as_ref(), &failure, &failure, events);
    push_connect_failure(&connection, failure, events);
}

pub(crate) fn handle_disconnected(
    state: &mut State,
    connection_id: ConnectionId,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    let timers = state.timers.clone();
    let Some(mut connection) = state.remove_connection(connection_id) else {
        return;
    };
    connection.retire_discovery(
        timers.as_ref(),
        &mapper::gatt_error(
            error,
            "the CoreBluetooth connection ended during GATT discovery",
        ),
        events,
    );
    let link_error = mapper::connection_error(
        error,
        "the CoreBluetooth connection ended during native activity",
    );
    let aborted = bleng_backend_kit::event_error(
        BleErrorCategory::OperationAborted,
        "the CoreBluetooth connection ended and retired a pending operation",
    );
    connection.retire_io(timers.as_ref(), &link_error, &aborted, events);
    match connection.phase {
        ConnectionPhase::Connecting => {
            push_connect_failure(&connection, link_error, events);
        }
        ConnectionPhase::CancellingConnect { pending_reconnect } => {
            if let Some(pending) = pending_reconnect {
                promote_pending_reconnect(state, pending, connection.identifier, events);
            }
        }
        ConnectionPhase::Connected | ConnectionPhase::Retiring => {
            if error.is_some() && !matches!(connection.phase, ConnectionPhase::Retiring) {
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: None,
                    connection_id,
                    result: ConnectionStateResult::Err { error: link_error },
                });
            } else {
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: None,
                    connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                });
            }
        }
        ConnectionPhase::Disconnecting {
            command,
            pending_connect,
        } => {
            if pending_connect && let Some(connect_command) = connection.connect_command {
                events.push(command_completed(
                    connect_command,
                    Some(mapper::cancelled_error(
                        "the pending CoreBluetooth connect was cancelled by disconnect",
                    )),
                ));
            }
            events.push(BleEvent::ConnectionStateChanged {
                command_id: Some(command),
                connection_id,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
            });
            events.push(command_completed(command, None));
        }
    }
}

pub(crate) fn push_pending_reconnect_failure(
    pending: PendingReconnect,
    error: BleEventError,
    events: &mut Vec<BleEvent>,
) {
    events.push(BleEvent::ConnectionStateChanged {
        command_id: Some(pending.connect_command),
        connection_id: pending.connection_id,
        result: ConnectionStateResult::Err {
            error: error.clone(),
        },
    });
    events.push(command_completed(pending.connect_command, Some(error)));
}

/// Installs a parked superseding reconnect now that the cancelled connect has drained, and
/// dispatches `connectPeripheral:options:` when the native manager is available.
pub(crate) fn promote_pending_reconnect(
    state: &mut State,
    pending: PendingReconnect,
    identifier: String,
    events: &mut Vec<BleEvent>,
) {
    if state.disposed {
        return;
    }
    if let Some(manager) = state.manager.as_ref() {
        let authorization = unsafe { CBManager::authorization_class() };
        let adapter = unsafe { manager.as_ref().state() };
        if let Some(error) = mapper::availability_error(adapter, authorization, "connection") {
            push_pending_reconnect_failure(pending, error, events);
            return;
        }
    }
    state.insert_connection(Connection::new(
        pending.connection_id,
        pending.peripheral_id,
        identifier,
        pending.connect_command,
    ));
    if let (Some(manager), Some(peripheral)) = (
        state.manager.as_ref(),
        state.peripheral(pending.peripheral_id),
    ) {
        unsafe {
            manager
                .as_ref()
                .connectPeripheral_options(peripheral.as_ref(), None)
        };
    }
}

pub(crate) fn push_connect_failure(
    connection: &Connection,
    error: BleEventError,
    events: &mut Vec<BleEvent>,
) {
    events.push(BleEvent::ConnectionStateChanged {
        command_id: connection.connect_command,
        connection_id: connection.id,
        result: ConnectionStateResult::Err {
            error: error.clone(),
        },
    });
    if let Some(connect_command) = connection.connect_command {
        events.push(command_completed(connect_command, Some(error)));
    }
    if let ConnectionPhase::Disconnecting {
        command,
        pending_connect: true,
    } = connection.phase
    {
        events.push(BleEvent::ConnectionStateChanged {
            command_id: Some(command),
            connection_id: connection.id,
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        });
        events.push(command_completed(command, None));
    }
}

/// Invalidates the committed GATT session on `didModifyServices:` while the link stays up.
///
/// Order is the contract's: the session's in-flight discovery and I/O receive their own terminals
/// first, then every subscription ends and the attribute maps are cleared (so a late
/// `didUpdateValue` for an old subscription resolves to no attribute and is dropped, and commands
/// naming the session are refused), and finally one `GattInvalidated` is published, only when a
/// session had been committed.
///
/// The whole session is invalidated even when CoreBluetooth names only some services: attribute
/// ids are issued per session, and a partially valid session would let a caller keep addressing
/// handles the peer may have renumbered. Notifications CoreBluetooth still has enabled natively on
/// surviving characteristics are not disabled here: a `setNotifyValue(false)` reply could be taken
/// for the next subscription request on the same attribute, and with no subscription left their
/// values are dropped anyway.
pub(crate) fn handle_services_modified(
    state: &mut State,
    connection_id: ConnectionId,
    events: &mut Vec<BleEvent>,
) {
    let timers = state.timers.clone();
    let invalidation = mapper::gatt_error(
        None,
        "CoreBluetooth invalidated services during GATT activity",
    );
    let Some(connection) = state.connected_connection_mut(connection_id) else {
        return;
    };
    let fenced_discovery =
        connection.retire_discovery_with_fence(timers.as_ref(), &invalidation, events);
    let fenced_io = connection.retire_session_io(timers.as_ref(), &invalidation, events);
    connection.clear_database();
    let invalidated = connection.gatt_session.take();
    if fenced_discovery || fenced_io {
        state.arm_orphan_watchdog(connection_id);
    }
    if let Some(gatt_session_id) = invalidated {
        events.push(BleEvent::GattInvalidated {
            connection_id,
            gatt_session_id,
        });
    }
    // RSSI work survives the invalidation; restart the lane if it was parked behind a retired
    // write.
    crate::gatt::drive_io(state, connection_id, events);
}
