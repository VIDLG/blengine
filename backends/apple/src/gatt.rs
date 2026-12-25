//! Serialized per-link CoreBluetooth GATT I/O lane, callbacks, and cancellation.

use bleng_backend_kit::lane::QueuedOperation;
use bleng_core::{
    BleEvent, CancelOutcome, CommandId, ConnectionId, GattSessionId, NotificationMode,
    NotificationState,
};
use objc2_core_bluetooth::{CBCharacteristic, CBCharacteristicWriteType, CBDescriptor};
use objc2_foundation::{NSData, NSError, NSNumber};

use crate::mapper;
use crate::model::{
    ConnectionPhase, IoOperation, State, WatchdogKind, write_type_is_without_response,
};
use crate::shared::command_completed;

/// Takes the active operation when it is the one the native callback terminates.
fn take_active_for(
    state: &mut State,
    connection_id: ConnectionId,
    predicate: impl Fn(&IoOperation) -> bool,
) -> Option<IoOperation> {
    let matches = state
        .connection(connection_id)
        .and_then(|connection| connection.io.active())
        .is_some_and(predicate);
    if !matches {
        return None;
    }
    state.cancel_watchdog(connection_id);
    state
        .connection_mut(connection_id)
        .and_then(|connection| connection.io.take_active())
}

/// Absorbs the native reply owed to the lane's orphan (an operation whose command was already
/// retired with its GATT session) and restarts the lane. Returns whether the callback was consumed.
///
/// The match is by native object, because the orphan's attribute id died with its session.
fn absorb_orphan(
    state: &mut State,
    connection_id: ConnectionId,
    events: &mut Vec<BleEvent>,
    predicate: impl Fn(&IoOperation) -> bool,
) -> bool {
    let timers = state.timers.clone();
    let Some(connection) = state.connection_mut(connection_id) else {
        return false;
    };
    if !connection.orphans.io().is_some_and(predicate) {
        return false;
    }
    connection.clear_orphan_io(timers.as_ref());
    drive_io(state, connection_id, events);
    true
}

/// Drives one link's serialized GATT lane until it blocks on a native callback or runs dry.
pub(crate) fn drive_io(state: &mut State, connection_id: ConnectionId, events: &mut Vec<BleEvent>) {
    loop {
        let (connected, lane_is_free) = match state.connection(connection_id) {
            Some(connection) => (
                matches!(connection.phase, ConnectionPhase::Connected),
                connection.lane_is_free(),
            ),
            None => return,
        };
        if !connected || !lane_is_free {
            return;
        }
        let Some(operation) = state
            .connection_mut(connection_id)
            .and_then(|connection| connection.io.pop_front())
        else {
            return;
        };
        let peripheral_id = match state.connection(connection_id) {
            Some(connection) => connection.peripheral_id,
            None => return,
        };
        let Some(peripheral) = state.peripheral_owned(peripheral_id) else {
            events.push(command_completed(
                operation.command_id(),
                Some(mapper::internal_error(
                    "the link's native peripheral is missing",
                )),
            ));
            continue;
        };

        let without_response = matches!(
            &operation,
            IoOperation::Write { command, .. } if write_type_is_without_response(command)
        );
        if without_response {
            if let IoOperation::Write { command, .. } = &operation {
                let max_len = unsafe {
                    peripheral
                        .as_ref()
                        .maximumWriteValueLengthForType(CBCharacteristicWriteType::WithoutResponse)
                };
                if command.value.len() > max_len {
                    events.push(command_completed(
                        command.command_id,
                        Some(mapper::event_error(
                            bleng_core::BleErrorCategory::Protocol,
                            None,
                            &format!(
                                "write without response payload ({} bytes) exceeds CoreBluetooth maximum ({max_len} bytes)",
                                command.value.len()
                            ),
                        )),
                    ));
                    if let Some(connection) = state.connection_mut(connection_id) {
                        connection.waiting_for_capacity = false;
                    }
                    continue;
                }
            }
            if !unsafe { peripheral.as_ref().canSendWriteWithoutResponse() } {
                let command = operation.command_id();
                if let Some(connection) = state.connection_mut(connection_id) {
                    connection.io.requeue_front(operation);
                    connection.waiting_for_capacity = true;
                }
                state.arm_watchdog(connection_id, WatchdogKind::WriteCapacity(command));
                return;
            }
            if let IoOperation::Write {
                command,
                characteristic,
                ..
            } = &operation
            {
                let data = NSData::with_bytes(&command.value);
                unsafe {
                    peripheral.as_ref().writeValue_forCharacteristic_type(
                        &data,
                        characteristic.as_ref(),
                        CBCharacteristicWriteType::WithoutResponse,
                    )
                };
                events.push(BleEvent::CharacteristicWritten {
                    command_id: command.command_id,
                    connection_id,
                    gatt_session_id: command.gatt_session_id,
                    characteristic_id: command.characteristic_id,
                });
                events.push(command_completed(command.command_id, None));
            }
            if let Some(connection) = state.connection_mut(connection_id) {
                connection.waiting_for_capacity = false;
            }
            continue;
        }

        // CoreBluetooth optimizes away a redundant `setNotifyValue(_:for:)` when
        // `CBCharacteristic.isNotifying` already equals the requested state (e.g. after a
        // Service Changed on a surviving characteristic, iOS state restoration, or retrying a
        // disable after an errored callback already cleared `isNotifying`), never delivering
        // `didUpdateNotificationStateForCharacteristic:error:`. Settle locally instead of
        // waiting 30s for the watchdog to kill a healthy link.
        if let IoOperation::SetNotifications {
            command,
            characteristic,
            characteristic_id,
            enable,
            mode,
        } = &operation
            && unsafe { characteristic.as_ref().isNotifying() } == *enable
        {
            let session = state
                .connection(connection_id)
                .and_then(|connection| connection.gatt_session)
                .unwrap_or(GattSessionId { value: 0 });
            let notification_state = if *enable {
                let actual = mode.unwrap_or(NotificationMode::Notification);
                if let Some(connection) = state.connection_mut(connection_id) {
                    connection
                        .subscriptions
                        .insert(*characteristic_id, command.subscription_id);
                    connection.waiting_for_capacity = false;
                }
                NotificationState::Enabled {
                    actual_mode: Some(actual),
                }
            } else {
                if let Some(connection) = state.connection_mut(connection_id) {
                    connection.subscriptions.remove(characteristic_id);
                    connection.read_fences.remember(characteristic.as_ref());
                    connection.waiting_for_capacity = false;
                }
                NotificationState::Disabled
            };
            events.push(BleEvent::NotificationStateChanged {
                command_id: command.command_id,
                connection_id,
                gatt_session_id: session,
                subscription_id: command.subscription_id,
                characteristic_id: *characteristic_id,
                state: notification_state,
            });
            events.push(command_completed(command.command_id, None));
            continue;
        }

        // One active operation; the watchdog covers its callback.
        if let Some(connection) = state.connection_mut(connection_id) {
            connection.waiting_for_capacity = false;
            connection.io.set_active(operation);
        }
        state.arm_watchdog(connection_id, WatchdogKind::Io);
        let Some(active) = state
            .connection(connection_id)
            .and_then(|connection| connection.io.active())
        else {
            return;
        };
        match active {
            IoOperation::Read { characteristic, .. } => unsafe {
                peripheral
                    .as_ref()
                    .readValueForCharacteristic(characteristic.as_ref())
            },
            IoOperation::Write {
                command,
                characteristic,
                ..
            } => {
                let data = NSData::with_bytes(&command.value);
                unsafe {
                    peripheral.as_ref().writeValue_forCharacteristic_type(
                        &data,
                        characteristic.as_ref(),
                        CBCharacteristicWriteType::WithResponse,
                    )
                };
            }
            IoOperation::ReadDescriptor { descriptor, .. } => unsafe {
                peripheral
                    .as_ref()
                    .readValueForDescriptor(descriptor.as_ref())
            },
            IoOperation::WriteDescriptor {
                command,
                descriptor,
                ..
            } => {
                let data = NSData::with_bytes(&command.value);
                unsafe {
                    peripheral
                        .as_ref()
                        .writeValue_forDescriptor(&data, descriptor.as_ref())
                };
            }
            IoOperation::Rssi { .. } => unsafe { peripheral.as_ref().readRSSI() },
            IoOperation::SetNotifications {
                characteristic,
                enable,
                ..
            } => unsafe {
                peripheral
                    .as_ref()
                    .setNotifyValue_forCharacteristic(*enable, characteristic.as_ref())
            },
        }
        return;
    }
}

/// Cancels a pending connect or queued GATT operation, or reports `NotCancellable`/`NotInFlight`.
pub(crate) fn cancel_operation(
    state: &mut State,
    target: CommandId,
    events: &mut Vec<BleEvent>,
) -> CancelOutcome {
    if state.init_command == Some(target) {
        return CancelOutcome::NotCancellable;
    }
    if let Some(pending) = state.take_pending_reconnect_by_command(target) {
        crate::connection::push_pending_reconnect_failure(
            pending,
            mapper::cancelled_error("the pending CoreBluetooth connect was cancelled"),
            events,
        );
        return CancelOutcome::Requested;
    }
    let pending_connect = state.connections.values().find_map(|connection| {
        (matches!(connection.phase, ConnectionPhase::Connecting)
            && connection.connect_command == Some(target))
        .then_some(connection.id)
    });
    if let Some(connection_id) = pending_connect {
        crate::watchdog::cancel_native_link(state, connection_id);
        if let Some(connection) = state.connection_mut(connection_id) {
            crate::connection::push_connect_failure(
                connection,
                mapper::cancelled_error("the pending CoreBluetooth connect was cancelled"),
                events,
            );
            connection.connect_command = None;
            connection.phase = ConnectionPhase::CancellingConnect {
                pending_reconnect: None,
            };
        }
        state.arm_watchdog(connection_id, WatchdogKind::CancelConnectDrain);
        return CancelOutcome::Requested;
    }
    for connection in state.connections.values() {
        let is_disconnect = matches!(
            connection.phase,
            ConnectionPhase::Disconnecting { command, .. } if command == target
        );
        if connection
            .io
            .active()
            .is_some_and(|operation| operation.command_id() == target)
            || connection
                .discovery
                .as_ref()
                .is_some_and(|draft| draft.command == target)
            || connection.connect_command == Some(target)
            || is_disconnect
        {
            return CancelOutcome::NotCancellable;
        }
    }
    let connection_ids: Vec<ConnectionId> = state
        .connections
        .values()
        .map(|connection| connection.id)
        .collect();
    for connection_id in connection_ids {
        let was_front_waiting = state.connection(connection_id).is_some_and(|connection| {
            connection.waiting_for_capacity
                && connection
                    .io
                    .front()
                    .is_some_and(|operation| operation.command_id() == target)
        });
        let outcome = state
            .connection_mut(connection_id)
            .and_then(|connection| connection.io.cancel(target, events));
        if let Some(outcome) = outcome {
            if outcome == CancelOutcome::Requested {
                if was_front_waiting {
                    if let Some(connection) = state.connection_mut(connection_id) {
                        connection.waiting_for_capacity = false;
                    }
                    state.cancel_watchdog(connection_id);
                }
                drive_io(state, connection_id, events);
            }
            return outcome;
        }
    }
    if state.was_recently_completed(target) {
        return CancelOutcome::AlreadyTerminal;
    }
    CancelOutcome::NotInFlight
}

/// `peripheral:didUpdateValueForCharacteristic:error:` — a read reply or a notification.
///
/// CoreBluetooth supplies no source discriminator. Admission keeps reads and subscriptions
/// mutually exclusive. A disabled native source stays fenced across handle reassignment.
pub(crate) fn handle_characteristic_value(
    state: &mut State,
    connection_id: ConnectionId,
    characteristic: &CBCharacteristic,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    if absorb_orphan(state, connection_id, events, |operation| {
        matches!(operation, IoOperation::Read { .. })
            && operation.targets_characteristic(characteristic)
    }) {
        return;
    }
    let Some(connection) = state.connection(connection_id) else {
        return;
    };
    let (Some(characteristic_id), Some(session)) = (
        connection.characteristic_id(characteristic),
        connection.gatt_session,
    ) else {
        return;
    };
    // The route owns values through disable completion. After that, a late value must
    // never be interpreted as a read reply on this session's handle.
    if let Some(&subscription_id) = connection.subscriptions.get(&characteristic_id) {
        if error.is_some() {
            // A failed update could replay the previous characteristic value.
            tracing::debug!(
                target: "bleng_backend_apple::gatt",
                connection = connection_id.value,
                "dropping a failed CoreBluetooth notification"
            );
            return;
        }
        let value = unsafe { characteristic.value() }
            .map(|data| data.to_vec())
            .unwrap_or_default();
        events.push(BleEvent::NotificationReceived {
            connection_id,
            gatt_session_id: session,
            subscription_id,
            characteristic_id,
            value,
        });
        return;
    }
    if connection.read_fences.contains(characteristic) {
        return;
    }
    let read = take_active_for(state, connection_id, |operation| {
        matches!(
            operation,
            IoOperation::Read {
                characteristic_id: expected,
                ..
            } if *expected == characteristic_id
        )
    });
    if let Some(operation) = read {
        let command = operation.command_id();
        if let Some(error) = error {
            events.push(command_completed(
                command,
                Some(mapper::gatt_error(
                    Some(error),
                    "CoreBluetooth characteristic value update failed",
                )),
            ));
        } else {
            let value = unsafe { characteristic.value() }
                .map(|data| data.to_vec())
                .unwrap_or_default();
            events.push(BleEvent::CharacteristicRead {
                command_id: command,
                connection_id,
                gatt_session_id: session,
                characteristic_id,
                value,
            });
            events.push(command_completed(command, None));
        }
        drive_io(state, connection_id, events);
    }
}

pub(crate) fn handle_characteristic_write(
    state: &mut State,
    connection_id: ConnectionId,
    characteristic: &CBCharacteristic,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    if absorb_orphan(state, connection_id, events, |operation| {
        matches!(operation, IoOperation::Write { .. })
            && operation.targets_characteristic(characteristic)
    }) {
        return;
    }
    let (characteristic_id, session) = {
        let Some(connection) = state.connection(connection_id) else {
            return;
        };
        let Some(characteristic_id) = connection.characteristic_id(characteristic) else {
            return;
        };
        (characteristic_id, connection.gatt_session)
    };
    let Some(operation) = take_active_for(state, connection_id, |operation| {
        matches!(
            operation,
            IoOperation::Write {
                characteristic_id: expected,
                ..
            } if *expected == characteristic_id
        )
    }) else {
        return;
    };
    let command = operation.command_id();
    if let Some(error) = error {
        events.push(command_completed(
            command,
            Some(mapper::gatt_error(
                Some(error),
                "CoreBluetooth characteristic write with response failed",
            )),
        ));
    } else {
        events.push(BleEvent::CharacteristicWritten {
            command_id: command,
            connection_id,
            gatt_session_id: session.unwrap_or(GattSessionId { value: 0 }),
            characteristic_id,
        });
        events.push(command_completed(command, None));
    }
    drive_io(state, connection_id, events);
}

pub(crate) fn handle_notification_state(
    state: &mut State,
    connection_id: ConnectionId,
    characteristic: &CBCharacteristic,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    if absorb_orphan(state, connection_id, events, |operation| {
        matches!(operation, IoOperation::SetNotifications { .. })
            && operation.targets_characteristic(characteristic)
    }) {
        return;
    }
    let (characteristic_id, session) = {
        let Some(connection) = state.connection(connection_id) else {
            return;
        };
        let Some(characteristic_id) = connection.characteristic_id(characteristic) else {
            return;
        };
        (characteristic_id, connection.gatt_session)
    };
    let Some(IoOperation::SetNotifications {
        command,
        enable,
        mode,
        ..
    }) = take_active_for(state, connection_id, |operation| {
        matches!(
            operation,
            IoOperation::SetNotifications {
                characteristic_id: expected,
                ..
            } if *expected == characteristic_id
        )
    })
    else {
        return;
    };
    let session = session.unwrap_or(GattSessionId { value: 0 });
    let is_notifying = unsafe { characteristic.isNotifying() };
    if let Some(error) = error {
        if is_notifying && let Some(connection) = state.connection_mut(connection_id) {
            connection.read_fences.remember(characteristic);
        }
        events.push(command_completed(
            command.command_id,
            Some(mapper::gatt_error(
                Some(error),
                "CoreBluetooth notification state update failed",
            )),
        ));
        drive_io(state, connection_id, events);
        return;
    }
    if is_notifying != enable {
        if is_notifying && let Some(connection) = state.connection_mut(connection_id) {
            connection.read_fences.remember(characteristic);
        }
        let detail = if enable {
            "CoreBluetooth reported isNotifying=false after enabling notifications"
        } else {
            "CoreBluetooth reported isNotifying=true after disabling notifications"
        };
        events.push(command_completed(
            command.command_id,
            Some(mapper::gatt_error(None, detail)),
        ));
        drive_io(state, connection_id, events);
        return;
    }
    let notification_state = if is_notifying {
        let mode = mode.unwrap_or(NotificationMode::Notification);
        if let Some(connection) = state.connection_mut(connection_id) {
            connection
                .subscriptions
                .insert(characteristic_id, command.subscription_id);
        }
        NotificationState::Enabled {
            actual_mode: Some(mode),
        }
    } else {
        if let Some(connection) = state.connection_mut(connection_id) {
            connection.subscriptions.remove(&characteristic_id);
            connection.read_fences.remember(characteristic);
        }
        NotificationState::Disabled
    };
    events.push(BleEvent::NotificationStateChanged {
        command_id: command.command_id,
        connection_id,
        gatt_session_id: session,
        subscription_id: command.subscription_id,
        characteristic_id,
        state: notification_state,
    });
    events.push(command_completed(command.command_id, None));
    drive_io(state, connection_id, events);
}

fn resolve_descriptor_callback(
    state: &State,
    connection_id: ConnectionId,
    descriptor: &CBDescriptor,
) -> Option<(
    bleng_core::GattDescriptorId,
    GattSessionId,
    bleng_core::GattCharacteristicId,
)> {
    let connection = state.connection(connection_id)?;
    let descriptor_id = connection.descriptor_id(descriptor)?;
    let entry = connection.descriptors.get(&descriptor_id)?;
    Some((
        descriptor_id,
        connection
            .gatt_session
            .unwrap_or(GattSessionId { value: 0 }),
        entry.characteristic,
    ))
}

pub(crate) fn handle_descriptor_value(
    state: &mut State,
    connection_id: ConnectionId,
    descriptor: &CBDescriptor,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    if absorb_orphan(state, connection_id, events, |operation| {
        matches!(operation, IoOperation::ReadDescriptor { .. })
            && operation.targets_descriptor(descriptor)
    }) {
        return;
    }
    let Some((descriptor_id, session, characteristic_id)) =
        resolve_descriptor_callback(state, connection_id, descriptor)
    else {
        return;
    };
    let Some(operation) = take_active_for(state, connection_id, |operation| {
        matches!(
            operation,
            IoOperation::ReadDescriptor {
                descriptor_id: expected,
                ..
            } if *expected == descriptor_id
        )
    }) else {
        return;
    };
    let command = operation.command_id();
    if let Some(error) = error {
        events.push(command_completed(
            command,
            Some(mapper::gatt_error(
                Some(error),
                "CoreBluetooth descriptor value update failed",
            )),
        ));
        drive_io(state, connection_id, events);
        return;
    }
    let value = unsafe { descriptor.value() };
    match mapper::descriptor_value_bytes(value.as_deref()) {
        Some(value) => {
            events.push(BleEvent::DescriptorRead {
                command_id: command,
                connection_id,
                gatt_session_id: session,
                characteristic_id,
                descriptor_id,
                value,
            });
            events.push(command_completed(command, None));
        }
        None => events.push(command_completed(
            command,
            Some(mapper::gatt_error(
                None,
                "CoreBluetooth returned a descriptor value this backend cannot encode",
            )),
        )),
    }
    drive_io(state, connection_id, events);
}

pub(crate) fn handle_descriptor_write(
    state: &mut State,
    connection_id: ConnectionId,
    descriptor: &CBDescriptor,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    if absorb_orphan(state, connection_id, events, |operation| {
        matches!(operation, IoOperation::WriteDescriptor { .. })
            && operation.targets_descriptor(descriptor)
    }) {
        return;
    }
    let Some((descriptor_id, session, characteristic_id)) =
        resolve_descriptor_callback(state, connection_id, descriptor)
    else {
        return;
    };
    let Some(operation) = take_active_for(state, connection_id, |operation| {
        matches!(
            operation,
            IoOperation::WriteDescriptor {
                descriptor_id: expected,
                ..
            } if *expected == descriptor_id
        )
    }) else {
        return;
    };
    let command = operation.command_id();
    if let Some(error) = error {
        events.push(command_completed(
            command,
            Some(mapper::gatt_error(
                Some(error),
                "CoreBluetooth descriptor write with response failed",
            )),
        ));
    } else {
        events.push(BleEvent::DescriptorWritten {
            command_id: command,
            connection_id,
            gatt_session_id: session,
            characteristic_id,
            descriptor_id,
        });
        events.push(command_completed(command, None));
    }
    drive_io(state, connection_id, events);
}

pub(crate) fn handle_rssi(
    state: &mut State,
    connection_id: ConnectionId,
    rssi: &NSNumber,
    error: Option<&NSError>,
    events: &mut Vec<BleEvent>,
) {
    let Some(operation) = take_active_for(state, connection_id, |operation| {
        matches!(operation, IoOperation::Rssi { .. })
    }) else {
        return;
    };
    let command = operation.command_id();
    if let Some(error) = error {
        events.push(command_completed(
            command,
            Some(mapper::gatt_error(
                Some(error),
                "CoreBluetooth RSSI read failed",
            )),
        ));
    } else {
        events.push(BleEvent::RssiRead {
            command_id: command,
            connection_id,
            rssi: rssi.as_i16(),
        });
        events.push(command_completed(command, None));
    }
    drive_io(state, connection_id, events);
}

pub(crate) fn handle_write_ready(
    state: &mut State,
    connection_id: ConnectionId,
    events: &mut Vec<BleEvent>,
) {
    {
        let Some(connection) = state.connection_mut(connection_id) else {
            return;
        };
        if !connection.waiting_for_capacity {
            return;
        }
        connection.waiting_for_capacity = false;
    }
    state.cancel_watchdog(connection_id);
    drive_io(state, connection_id, events);
}
