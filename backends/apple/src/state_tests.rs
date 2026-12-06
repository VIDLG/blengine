//! Offline host unit tests for Apple backend state transitions, cancellation, watchdogs, and
//! capability rules (no Bluetooth controller required).

use std::time::Duration;

use bleng_backend_kit::scan::StopScanCheck;
use bleng_core::{
    BleErrorCategory, BleEvent, CancelOutcome, CharacteristicProperties, CommandId, ConnectionId,
    ConnectionState, ConnectionStateResult, GattCharacteristicId, GattSessionId, NotificationMode,
    NotificationModeRequest, PeripheralId, ReadCharacteristicCommand, ReadRssiCommand, ScanOptions,
    ScanSessionId, ScanStopResult, SubscriptionId, WriteCharacteristicCommand, WriteType,
};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_bluetooth::{
    CBAttributePermissions, CBCharacteristic, CBCharacteristicProperties, CBManagerAuthorization,
    CBManagerState, CBMutableCharacteristic, CBUUID,
};
use objc2_foundation::NSString;

use crate::connection::{
    ConnectTransition, handle_adapter_state_change, handle_connect_failed, handle_connected,
    handle_disconnected, handle_services_modified, take_restored_scan_stop,
};
use crate::gatt::{cancel_operation, handle_characteristic_value};
use crate::model::{
    Connection, ConnectionPhase, IoOperation, PendingReconnect, State, Subscription, WatchdogKind,
    select_notification_mode,
};
use crate::native::NativeRetained;
use crate::shared::{expire, expire_locked, fail_closed_after_panic, shared};

fn connected_link(state: &mut State, value: u64) -> ConnectionId {
    let id = ConnectionId { value };
    let mut link = Connection::new(
        id,
        PeripheralId { value },
        format!("peer-{value}"),
        CommandId { value: 100 + value },
    );
    link.phase = ConnectionPhase::Connected;
    link.connect_command = None;
    state.insert_connection(link);
    id
}

fn rssi_op(connection_id: ConnectionId, command: u64) -> IoOperation {
    IoOperation::Rssi {
        command: ReadRssiCommand {
            command_id: CommandId { value: command },
            connection_id,
        },
    }
}

fn props(notifiable: bool, indicatable: bool) -> CharacteristicProperties {
    CharacteristicProperties {
        readable: false,
        writable_with_response: false,
        writable_without_response: false,
        notifiable,
        indicatable,
    }
}

#[test]
fn select_notification_mode_respects_corebluetooth_indication_exclusivity() {
    let notify_only = props(true, false);
    let indicate_only = props(false, true);
    let both = props(true, true);
    let neither = props(false, false);

    assert_eq!(
        select_notification_mode(NotificationModeRequest::PlatformDefault, notify_only),
        Ok(NotificationMode::Notification)
    );
    assert_eq!(
        select_notification_mode(NotificationModeRequest::PlatformDefault, indicate_only),
        Ok(NotificationMode::Indication)
    );
    assert_eq!(
        select_notification_mode(NotificationModeRequest::PlatformDefault, both),
        Ok(NotificationMode::Notification)
    );
    assert!(select_notification_mode(NotificationModeRequest::PlatformDefault, neither).is_err());

    assert_eq!(
        select_notification_mode(NotificationModeRequest::RequireNotification, both),
        Ok(NotificationMode::Notification)
    );
    assert!(
        select_notification_mode(NotificationModeRequest::RequireNotification, indicate_only)
            .is_err()
    );

    assert_eq!(
        select_notification_mode(NotificationModeRequest::RequireIndication, indicate_only),
        Ok(NotificationMode::Indication)
    );
    assert!(
        select_notification_mode(NotificationModeRequest::RequireIndication, both).is_err(),
        "CoreBluetooth cannot force indications when Notify is also advertised"
    );
}

#[test]
fn connect_command_can_be_cancelled_while_connecting() {
    let mut state = State::new(Duration::from_secs(30));
    let conn_id = ConnectionId { value: 1 };
    let connect_cmd = CommandId { value: 42 };
    state.insert_connection(Connection::new(
        conn_id,
        PeripheralId { value: 7 },
        "peer-7".to_owned(),
        connect_cmd,
    ));

    let mut events = Vec::new();
    assert_eq!(
        cancel_operation(&mut state, connect_cmd, &mut events),
        CancelOutcome::Requested
    );
    // The link stays fenced in `CancellingConnect` until CoreBluetooth delivers disconnect or
    // the cancel-drain watchdog expires, preventing stale callbacks from corrupting a fresh connect.
    assert!(matches!(
        state.connection(conn_id).unwrap().phase,
        ConnectionPhase::CancellingConnect {
            pending_reconnect: None
        }
    ));
    assert!(state.connection_by_identifier.contains_key("peer-7"));
    assert!(matches!(
        &events[..],
        [
            BleEvent::ConnectionStateChanged {
                command_id: Some(changed_cmd),
                connection_id,
                result: ConnectionStateResult::Err { error: changed_err },
            },
            BleEvent::CommandCompleted {
                command_id: completed_cmd,
                error: Some(completed_err),
            },
        ] if *changed_cmd == connect_cmd
            && *connection_id == conn_id
            && changed_err.category == BleErrorCategory::Cancelled
            && *completed_cmd == connect_cmd
            && completed_err.category == BleErrorCategory::Cancelled
    ));
    // Racing didConnectPeripheral: during CancellingConnect must ask CoreBluetooth to cancel again.
    events.clear();
    assert_eq!(
        handle_connected(&mut state, conn_id, &mut events),
        ConnectTransition::CancelLink
    );
    assert!(events.is_empty());
    // When didDisconnectPeripheral: arrives, the fence clears without emitting duplicate terminals.
    handle_disconnected(&mut state, conn_id, None, &mut events);
    assert!(state.connection(conn_id).is_none());
    assert!(!state.connection_by_identifier.contains_key("peer-7"));
    assert!(events.is_empty());
    assert_eq!(
        cancel_operation(&mut state, connect_cmd, &mut events),
        CancelOutcome::NotInFlight
    );
}

#[test]
fn connect_command_is_not_in_flight_after_connected() {
    let mut state = State::new(Duration::from_secs(30));
    let conn_id = ConnectionId { value: 1 };
    let connect_cmd = CommandId { value: 42 };
    state.insert_connection(Connection::new(
        conn_id,
        PeripheralId { value: 7 },
        "peer-7".to_owned(),
        connect_cmd,
    ));

    let mut events = Vec::new();
    let transition = handle_connected(&mut state, conn_id, &mut events);
    assert_eq!(transition, ConnectTransition::SetDelegate);
    assert_eq!(state.connection(conn_id).unwrap().connect_command, None);
    assert_eq!(
        cancel_operation(&mut state, connect_cmd, &mut events),
        CancelOutcome::NotInFlight
    );
}

#[test]
fn init_and_disconnect_commands_report_not_cancellable() {
    let mut state = State::new(Duration::from_secs(30));
    let init_cmd = CommandId { value: 1 };
    state.init_command = Some(init_cmd);
    let conn_id = connected_link(&mut state, 2);
    let disc_cmd = CommandId { value: 99 };
    state.connection_mut(conn_id).unwrap().phase = ConnectionPhase::Disconnecting {
        command: disc_cmd,
        pending_connect: false,
    };

    let mut events = Vec::new();
    assert_eq!(
        cancel_operation(&mut state, init_cmd, &mut events),
        CancelOutcome::NotCancellable
    );
    assert_eq!(
        cancel_operation(&mut state, disc_cmd, &mut events),
        CancelOutcome::NotCancellable
    );
}

#[test]
fn cancel_withdraws_queued_operation_and_disarms_write_capacity_watchdog() {
    let mut state = State::new(Duration::from_secs(30));
    let conn_id = connected_link(&mut state, 1);
    let active_cmd = CommandId { value: 10 };
    let queued_cmd = CommandId { value: 11 };

    let link = state.connection_mut(conn_id).unwrap();
    link.io.set_active(rssi_op(conn_id, active_cmd.value));
    link.io.push_back(rssi_op(conn_id, queued_cmd.value));

    let mut events = Vec::new();
    assert_eq!(
        cancel_operation(&mut state, active_cmd, &mut events),
        CancelOutcome::NotCancellable
    );
    assert_eq!(
        cancel_operation(&mut state, queued_cmd, &mut events),
        CancelOutcome::Requested
    );
    assert!(matches!(
        &events[..],
        [BleEvent::CommandCompleted {
            command_id,
            error: Some(err),
        }] if *command_id == queued_cmd && err.category == BleErrorCategory::Cancelled
    ));

    // Also test cancelling a front-of-queue operation waiting on write capacity.
    events.clear();
    let cap_cmd = CommandId { value: 12 };
    let link = state.connection_mut(conn_id).unwrap();
    let _ = link.io.take_active();
    link.io.push_back(rssi_op(conn_id, cap_cmd.value));
    link.waiting_for_capacity = true;
    state.arm_watchdog(conn_id, WatchdogKind::WriteCapacity(cap_cmd));

    assert_eq!(
        cancel_operation(&mut state, cap_cmd, &mut events),
        CancelOutcome::Requested
    );
    let link = state.connection(conn_id).unwrap();
    assert!(!link.waiting_for_capacity);
    assert!(link.watchdog.active().is_none());
}

#[test]
fn expire_write_capacity_watchdog_fails_only_the_parked_write_and_keeps_the_link() {
    let mut state = State::new(Duration::from_secs(30));
    let conn_id = connected_link(&mut state, 1);
    let front_cmd = CommandId { value: 20 };
    let tail_cmd = CommandId { value: 21 };
    let link = state.connection_mut(conn_id).unwrap();
    link.io.push_back(rssi_op(conn_id, front_cmd.value));
    link.io.push_back(rssi_op(conn_id, tail_cmd.value));
    link.waiting_for_capacity = true;
    state.arm_watchdog(conn_id, WatchdogKind::WriteCapacity(front_cmd));
    let (token, _) = state
        .connection(conn_id)
        .unwrap()
        .watchdog
        .active()
        .unwrap();

    let mut events = Vec::new();
    expire_locked(&mut state, conn_id.value, token, &mut events);

    let link = state.connection(conn_id).unwrap();
    assert!(matches!(link.phase, ConnectionPhase::Connected));
    assert!(!link.waiting_for_capacity);
    assert!(link.watchdog.active().is_none());
    assert!(matches!(
        events.first(),
        Some(BleEvent::CommandCompleted { command_id, error: Some(err) })
            if *command_id == front_cmd && err.category == BleErrorCategory::Timeout
    ));
    // The lane moved on to the next operation instead of aborting it: offline there is no native
    // peripheral, so it is refused as internal, which proves it was dispatched.
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CommandCompleted { command_id, error: Some(err) }
            if *command_id == tail_cmd && err.category == BleErrorCategory::Internal
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BleEvent::ConnectionStateChanged { .. }))
    );
}

#[test]
fn expire_io_watchdog_still_retires_the_link_fail_closed() {
    let shared = shared(Duration::from_secs(30));
    let mut state = shared.lock();
    let conn_id = connected_link(&mut state, 1);
    let link = state.connection_mut(conn_id).unwrap();
    link.io.set_active(rssi_op(conn_id, 22));
    link.io.push_back(rssi_op(conn_id, 23));
    state.arm_watchdog(conn_id, WatchdogKind::Io);
    let (token, _) = state
        .connection(conn_id)
        .unwrap()
        .watchdog
        .active()
        .unwrap();
    drop(state);

    expire(&shared, conn_id.value, token);

    let state = shared.lock();
    let link = state.connection(conn_id).unwrap();
    assert!(matches!(link.phase, ConnectionPhase::Retiring));
    assert!(!link.has_pending_io());
    assert!(matches!(
        link.watchdog.active(),
        Some((_, WatchdogKind::Disconnect))
    ));
}

fn native_characteristic() -> NativeRetained<CBCharacteristic> {
    let uuid = unsafe { CBUUID::UUIDWithString(&NSString::from_str("FFF1")) };
    let characteristic = unsafe {
        CBMutableCharacteristic::initWithType_properties_value_permissions(
            CBMutableCharacteristic::alloc(),
            &uuid,
            CBCharacteristicProperties::Read
                | CBCharacteristicProperties::Write
                | CBCharacteristicProperties::Notify,
            None,
            CBAttributePermissions::Readable | CBAttributePermissions::Writeable,
        )
    };
    NativeRetained(Retained::into_super(characteristic))
}

fn read_op(
    connection_id: ConnectionId,
    command: u64,
    characteristic_id: GattCharacteristicId,
    native: &NativeRetained<CBCharacteristic>,
) -> IoOperation {
    IoOperation::Read {
        command: ReadCharacteristicCommand {
            command_id: CommandId { value: command },
            connection_id,
            gatt_session_id: GattSessionId { value: 5 },
            characteristic_id,
        },
        characteristic_id,
        characteristic: native.clone(),
    }
}

fn write_op(
    connection_id: ConnectionId,
    command: u64,
    characteristic_id: GattCharacteristicId,
    native: &NativeRetained<CBCharacteristic>,
) -> IoOperation {
    IoOperation::Write {
        command: WriteCharacteristicCommand {
            command_id: CommandId { value: command },
            connection_id,
            gatt_session_id: GattSessionId { value: 5 },
            characteristic_id,
            value: vec![1],
            write_type: WriteType::WithResponse,
        },
        characteristic_id,
        characteristic: native.clone(),
    }
}

/// A connected link with a committed session 5, characteristic 9 discovered and subscribed.
fn link_with_session(
    state: &mut State,
    native: &NativeRetained<CBCharacteristic>,
) -> (ConnectionId, GattCharacteristicId) {
    let conn_id = connected_link(state, 1);
    let characteristic_id = GattCharacteristicId { value: 9 };
    let link = state.connection_mut(conn_id).unwrap();
    link.gatt_session = Some(GattSessionId { value: 5 });
    link.characteristics
        .insert(characteristic_id, native.clone());
    link.subscriptions.insert(
        characteristic_id,
        Subscription {
            id: SubscriptionId { value: 3 },
            mode: NotificationMode::Notification,
        },
    );
    (conn_id, characteristic_id)
}

#[test]
fn did_modify_services_retires_session_io_then_publishes_gatt_invalidated_once() {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (conn_id, characteristic_id) = link_with_session(&mut state, &native);
    let link = state.connection_mut(conn_id).unwrap();
    link.io
        .set_active(read_op(conn_id, 30, characteristic_id, &native));
    link.io
        .push_back(write_op(conn_id, 31, characteristic_id, &native));
    link.io.push_back(rssi_op(conn_id, 32));
    state.arm_watchdog(conn_id, WatchdogKind::Io);

    let mut events = Vec::new();
    handle_services_modified(&mut state, conn_id, &mut events);

    // Terminals first (active, then queue order), the invalidation last, RSSI untouched.
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(matches!(
        &events[0],
        BleEvent::CommandCompleted { command_id, error: Some(err) }
            if command_id.value == 30 && err.category == BleErrorCategory::Gatt
    ));
    assert!(matches!(
        &events[1],
        BleEvent::CommandCompleted { command_id, error: Some(err) }
            if command_id.value == 31 && err.category == BleErrorCategory::Gatt
    ));
    assert_eq!(
        events[2],
        BleEvent::GattInvalidated {
            connection_id: conn_id,
            gatt_session_id: GattSessionId { value: 5 },
        }
    );
    let link = state.connection(conn_id).unwrap();
    assert!(matches!(link.phase, ConnectionPhase::Connected));
    assert!(link.gatt_session.is_none());
    assert!(link.subscriptions.is_empty());
    assert!(link.characteristics.is_empty());
    assert!(link.descriptors.is_empty());
    // The read is still executing at CoreBluetooth: the lane is fenced on it, RSSI waits behind.
    assert!(link.orphan.is_some());
    assert!(link.orphan_watchdog.active().is_some());
    assert!(link.watchdog.active().is_none());
    assert_eq!(link.io.len(), 1);
    assert!(!link.lane_is_free());

    // A second invalidation with no committed session publishes nothing more.
    events.clear();
    handle_services_modified(&mut state, conn_id, &mut events);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BleEvent::GattInvalidated { .. })),
        "{events:?}"
    );
}

#[test]
fn late_value_updates_after_invalidation_are_absorbed_or_dropped_never_delivered() {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (conn_id, characteristic_id) = link_with_session(&mut state, &native);
    let link = state.connection_mut(conn_id).unwrap();
    link.io
        .set_active(read_op(conn_id, 40, characteristic_id, &native));
    link.io.push_back(rssi_op(conn_id, 41));
    state.arm_watchdog(conn_id, WatchdogKind::Io);
    let mut events = Vec::new();
    handle_services_modified(&mut state, conn_id, &mut events);

    // The old read's native reply is absorbed by the fence, which then restarts the lane.
    events.clear();
    handle_characteristic_value(&mut state, conn_id, native.as_ref(), None, &mut events);
    let link = state.connection(conn_id).unwrap();
    assert!(link.orphan.is_none());
    assert!(link.orphan_watchdog.active().is_none());
    assert!(!events.iter().any(|event| matches!(
        event,
        BleEvent::CharacteristicRead { .. } | BleEvent::NotificationReceived { .. }
    )));
    assert!(
        events.iter().any(|event| matches!(
            event,
            BleEvent::CommandCompleted { command_id, .. } if command_id.value == 41
        )),
        "the RSSI read queued behind the fence must be dispatched: {events:?}"
    );

    // A notification for the dead subscription resolves to no attribute and is dropped.
    events.clear();
    handle_characteristic_value(&mut state, conn_id, native.as_ref(), None, &mut events);
    assert!(events.is_empty(), "{events:?}");
}

#[test]
fn did_modify_services_during_first_discovery_retires_it_without_an_invalidation() {
    let mut state = State::new(Duration::from_secs(30));
    let conn_id = connected_link(&mut state, 1);
    state
        .begin_discovery(bleng_core::DiscoverGattCommand {
            command_id: CommandId { value: 50 },
            connection_id: conn_id,
            gatt_session_id: GattSessionId { value: 6 },
        })
        .unwrap();

    let mut events = Vec::new();
    handle_services_modified(&mut state, conn_id, &mut events);

    assert_eq!(events.len(), 1, "{events:?}");
    assert!(matches!(
        &events[0],
        BleEvent::CommandCompleted { command_id, error: Some(_) } if command_id.value == 50
    ));
    let link = state.connection(conn_id).unwrap();
    assert!(link.discovery.is_none());
    assert!(link.watchdog.active().is_none());
    assert!(link.orphan.is_none());
}

#[test]
fn an_orphan_fence_that_never_hears_back_lifts_on_its_own_deadline_and_keeps_the_link() {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (conn_id, characteristic_id) = link_with_session(&mut state, &native);
    let link = state.connection_mut(conn_id).unwrap();
    link.io
        .set_active(read_op(conn_id, 60, characteristic_id, &native));
    link.io.push_back(rssi_op(conn_id, 61));
    state.arm_watchdog(conn_id, WatchdogKind::Io);
    let mut events = Vec::new();
    handle_services_modified(&mut state, conn_id, &mut events);
    let (token, ()) = state
        .connection(conn_id)
        .unwrap()
        .orphan_watchdog
        .active()
        .unwrap();

    events.clear();
    expire_locked(&mut state, conn_id.value, token, &mut events);

    let link = state.connection(conn_id).unwrap();
    assert!(matches!(link.phase, ConnectionPhase::Connected));
    assert!(link.orphan.is_none());
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CommandCompleted { command_id, .. } if command_id.value == 61
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BleEvent::ConnectionStateChanged { .. }))
    );
}

#[test]
fn a_failed_value_update_without_a_read_is_not_delivered_as_a_notification() {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (conn_id, _) = link_with_session(&mut state, &native);
    let error = objc2_foundation::NSError::new(-1, &NSString::from_str("CBATTErrorDomain"));

    let mut events = Vec::new();
    handle_characteristic_value(
        &mut state,
        conn_id,
        native.as_ref(),
        Some(&error),
        &mut events,
    );
    assert!(events.is_empty(), "{events:?}");

    handle_characteristic_value(&mut state, conn_id, native.as_ref(), None, &mut events);
    assert!(matches!(
        &events[..],
        [BleEvent::NotificationReceived { subscription_id, .. }] if subscription_id.value == 3
    ));
}

#[test]
fn a_contained_delegate_panic_reports_a_backend_error_and_retires_nothing_without_a_peer() {
    let mut state = State::new(Duration::from_secs(30));
    let conn_id = connected_link(&mut state, 1);
    state
        .connection_mut(conn_id)
        .unwrap()
        .io
        .set_active(rssi_op(conn_id, 70));

    let mut events = Vec::new();
    fail_closed_after_panic(
        &mut state,
        "centralManagerDidUpdateState:",
        None,
        &mut events,
    );
    assert!(matches!(
        &events[..],
        [BleEvent::BackendError { error }] if error.category == BleErrorCategory::Internal
    ));
    assert!(matches!(
        state.connection(conn_id).unwrap().phase,
        ConnectionPhase::Connected
    ));

    // A retired link gets every pending terminal; the path is the watchdog's.
    events.clear();
    let failure = crate::mapper::internal_error("contained panic");
    assert!(state.retire_link(conn_id, &failure, &failure, &failure, &mut events));
    assert!(matches!(
        &events[..],
        [BleEvent::CommandCompleted { command_id, error: Some(_) }] if command_id.value == 70
    ));
    assert!(matches!(
        state.connection(conn_id).unwrap().phase,
        ConnectionPhase::Retiring
    ));
    // Retiring is terminal for the link's own state: a second retire is a no-op.
    events.clear();
    assert!(!state.retire_link(conn_id, &failure, &failure, &failure, &mut events));
    assert!(events.is_empty());

    state.disposed = true;
    fail_closed_after_panic(
        &mut state,
        "centralManagerDidUpdateState:",
        None,
        &mut events,
    );
    assert!(events.is_empty(), "a disposed backend reports nothing");
}

#[test]
fn adapter_loss_settles_connect_and_disconnect_commands_still_in_flight() {
    let mut state = State::new(Duration::from_secs(30));
    let connecting = ConnectionId { value: 1 };
    state.insert_connection(Connection::new(
        connecting,
        PeripheralId { value: 1 },
        "peer-1".to_owned(),
        CommandId { value: 80 },
    ));
    let disconnecting = connected_link(&mut state, 2);
    state.connection_mut(disconnecting).unwrap().phase = ConnectionPhase::Disconnecting {
        command: CommandId { value: 81 },
        pending_connect: false,
    };

    let mut events = Vec::new();
    handle_adapter_state_change(
        &mut state,
        CBManagerState::PoweredOff,
        CBManagerAuthorization::AllowedAlways,
        &mut events,
    );

    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(_) } if command_id.value == 80
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::ConnectionStateChanged {
            command_id: Some(cmd),
            result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected },
            ..
        } if cmd.value == 81
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: None } if command_id.value == 81
    )));
    assert!(state.connections.is_empty());
}

#[test]
fn a_restored_scan_is_stopped_once_powered_on_and_only_if_no_session_owns_the_radio() {
    let mut state = State::new(Duration::from_secs(30));
    state.restored_scan = true;
    assert!(!take_restored_scan_stop(
        &mut state,
        CBManagerState::Unknown
    ));
    assert!(
        state.restored_scan,
        "stopping before power-on is API misuse"
    );
    assert!(take_restored_scan_stop(
        &mut state,
        CBManagerState::PoweredOn
    ));
    assert!(!take_restored_scan_stop(
        &mut state,
        CBManagerState::PoweredOn
    ));

    state.restored_scan = true;
    state
        .scans
        .start(ScanSessionId { value: 1 }, ScanOptions::default());
    assert!(!take_restored_scan_stop(
        &mut state,
        CBManagerState::PoweredOn
    ));
    assert!(!state.restored_scan);
}

#[test]
fn restored_peripherals_are_marked_and_pinned_exactly_once() {
    let mut state = State::new(Duration::from_secs(30));
    let peripheral_id = PeripheralId { value: 0 };
    assert!(state.pin_restored(peripheral_id));
    assert!(
        !state.pin_restored(peripheral_id),
        "a second restoration must not stack a pin (or attach the delegate again)"
    );
    let _ = state.take_peripherals();
    assert!(state.restored.is_empty());
}

#[test]
fn connect_failure_and_disconnect_during_connecting_settle_both_commands() {
    let mut state = State::new(Duration::from_secs(30));
    let conn_id = ConnectionId { value: 4 };
    let connect_cmd = CommandId { value: 40 };
    let disconnect_cmd = CommandId { value: 41 };
    let mut conn = Connection::new(
        conn_id,
        PeripheralId { value: 4 },
        "peer-4".to_owned(),
        connect_cmd,
    );
    conn.phase = ConnectionPhase::Disconnecting {
        command: disconnect_cmd,
        pending_connect: true,
    };
    state.insert_connection(conn);

    let mut events = Vec::new();
    handle_connect_failed(&mut state, conn_id, None, &mut events);
    assert!(state.connection(conn_id).is_none());
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(_) } if *command_id == connect_cmd
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: None } if *command_id == disconnect_cmd
    )));

    // Also test disconnect callback while disconnecting a pending connect.
    let mut conn = Connection::new(
        conn_id,
        PeripheralId { value: 4 },
        "peer-4".to_owned(),
        connect_cmd,
    );
    conn.phase = ConnectionPhase::Disconnecting {
        command: disconnect_cmd,
        pending_connect: true,
    };
    state.insert_connection(conn);
    events.clear();
    handle_disconnected(&mut state, conn_id, None, &mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(err) }
            if *command_id == connect_cmd && err.category == BleErrorCategory::Cancelled
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::ConnectionStateChanged {
            command_id: Some(cmd),
            result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected },
            ..
        } if *cmd == disconnect_cmd
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: None } if *command_id == disconnect_cmd
    )));
}

#[test]
fn adapter_power_off_stops_scan_idempotently_and_retires_connections() {
    let mut state = State::new(Duration::from_secs(30));
    let scan_id = ScanSessionId { value: 7 };
    state.scans.start(scan_id, ScanOptions::default());
    let conn_id = connected_link(&mut state, 3);
    state
        .connection_mut(conn_id)
        .unwrap()
        .io
        .set_active(rssi_op(conn_id, 50));

    let mut events = Vec::new();
    handle_adapter_state_change(
        &mut state,
        CBManagerState::PoweredOff,
        CBManagerAuthorization::AllowedAlways,
        &mut events,
    );

    assert_eq!(
        state.scans.stop_check(scan_id),
        StopScanCheck::AlreadyStopped
    );
    assert!(state.connections.is_empty());
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::ScanStopped {
            scan_id: id,
            result: ScanStopResult::Err { error }
        } if *id == scan_id && error.category == BleErrorCategory::AdapterUnavailable
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(_) } if command_id.value == 50
    )));
}

#[test]
fn active_resource_counts_reflect_live_state_and_drop_to_zero() {
    let mut state = State::new(Duration::from_secs(30));
    let conn_id = connected_link(&mut state, 1);
    state
        .connection_mut(conn_id)
        .unwrap()
        .io
        .push_back(rssi_op(conn_id, 1));
    let counts: std::collections::HashMap<_, _> =
        state.active_resource_counts().into_iter().collect();
    assert_eq!(counts["callbacks"], 0);
    assert_eq!(counts["connections"], 1);
    assert_eq!(counts["peripherals"], 0);
    assert_eq!(counts["pending_io"], 1);

    let _ = state.remove_all_connections();
    let counts: std::collections::HashMap<_, _> =
        state.active_resource_counts().into_iter().collect();
    assert_eq!(counts["connections"], 0);
    assert_eq!(counts["pending_io"], 0);
}

#[test]
fn stale_disconnect_and_fail_to_connect_promote_parked_reconnect_instead_of_killing_it() {
    let mut state = State::new(Duration::from_secs(30));
    let conn1 = ConnectionId { value: 1 };
    let conn2 = ConnectionId { value: 2 };
    let peripheral = PeripheralId { value: 7 };
    let cmd1 = CommandId { value: 41 };
    let cmd2 = CommandId { value: 42 };
    state.insert_connection(Connection::new(
        conn1,
        peripheral,
        "peer-7".to_owned(),
        cmd1,
    ));

    let mut events = Vec::new();
    assert_eq!(
        cancel_operation(&mut state, cmd1, &mut events),
        CancelOutcome::Requested
    );
    events.clear();

    // Park a superseding reconnect behind `CancellingConnect`.
    let pending = PendingReconnect {
        connection_id: conn2,
        peripheral_id: peripheral,
        connect_command: cmd2,
    };
    state.connection_mut(conn1).unwrap().phase = ConnectionPhase::CancellingConnect {
        pending_reconnect: Some(pending),
    };
    assert!(state.connection_id_in_use(conn2));

    // A racing `didConnectPeripheral:` from conn1 asks CoreBluetooth to cancel conn1 again and
    // leaves conn2 parked without prematurely marking conn2 connected.
    assert_eq!(
        handle_connected(&mut state, conn1, &mut events),
        ConnectTransition::CancelLink
    );
    assert!(events.is_empty());
    assert!(state.connection(conn2).is_none());

    // The stale `didDisconnectPeripheral:` from conn1 drains conn1 and promotes conn2 cleanly.
    handle_disconnected(&mut state, conn1, None, &mut events);
    assert!(
        events.is_empty(),
        "stale disconnect must not fail conn2: {events:?}"
    );
    assert!(state.connection(conn1).is_none());
    let promoted = state.connection(conn2).expect("conn2 must be promoted");
    assert!(matches!(promoted.phase, ConnectionPhase::Connecting));
    assert_eq!(promoted.connect_command, Some(cmd2));
    assert_eq!(state.connection_by_identifier.get("peer-7"), Some(&conn2));

    // conn2 now connects normally.
    assert_eq!(
        handle_connected(&mut state, conn2, &mut events),
        ConnectTransition::SetDelegate
    );
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: None } if *command_id == cmd2
    )));

    // Also verify `didFailToConnectPeripheral:` promotes a parked reconnect without killing it.
    let conn3 = ConnectionId { value: 3 };
    let conn4 = ConnectionId { value: 4 };
    let cmd3 = CommandId { value: 43 };
    let cmd4 = CommandId { value: 44 };
    let mut state = State::new(Duration::from_secs(30));
    state.insert_connection(Connection::new(
        conn3,
        peripheral,
        "peer-8".to_owned(),
        cmd3,
    ));
    events.clear();
    assert_eq!(
        cancel_operation(&mut state, cmd3, &mut events),
        CancelOutcome::Requested
    );
    events.clear();
    state.connection_mut(conn3).unwrap().phase = ConnectionPhase::CancellingConnect {
        pending_reconnect: Some(PendingReconnect {
            connection_id: conn4,
            peripheral_id: peripheral,
            connect_command: cmd4,
        }),
    };
    let native_err = objc2_foundation::NSError::new(-1, &NSString::from_str("CBErrorDomain"));
    handle_connect_failed(&mut state, conn3, Some(&native_err), &mut events);
    assert!(
        events.is_empty(),
        "stale fail_to_connect must not fail conn4: {events:?}"
    );
    assert!(state.connection(conn3).is_none());
    assert!(matches!(
        state.connection(conn4).unwrap().phase,
        ConnectionPhase::Connecting
    ));
}

#[test]
fn cancel_connect_drain_watchdog_promotes_parked_reconnect_and_cancel_or_power_off_settles_it() {
    let mut state = State::new(Duration::from_secs(30));
    let conn1 = ConnectionId { value: 10 };
    let conn2 = ConnectionId { value: 11 };
    let peripheral = PeripheralId { value: 9 };
    let cmd1 = CommandId { value: 51 };
    let cmd2 = CommandId { value: 52 };
    state.insert_connection(Connection::new(
        conn1,
        peripheral,
        "peer-9".to_owned(),
        cmd1,
    ));

    let mut events = Vec::new();
    assert_eq!(
        cancel_operation(&mut state, cmd1, &mut events),
        CancelOutcome::Requested
    );
    let (token, kind) = state.connection(conn1).unwrap().watchdog.active().unwrap();
    assert_eq!(kind, WatchdogKind::CancelConnectDrain);
    state.connection_mut(conn1).unwrap().phase = ConnectionPhase::CancellingConnect {
        pending_reconnect: Some(PendingReconnect {
            connection_id: conn2,
            peripheral_id: peripheral,
            connect_command: cmd2,
        }),
    };
    events.clear();

    // If CoreBluetooth omits the cancel callback, the short drain watchdog promotes conn2.
    expire_locked(&mut state, conn1.value, token, &mut events);
    assert!(events.is_empty());
    assert!(state.connection(conn1).is_none());
    assert!(matches!(
        state.connection(conn2).unwrap().phase,
        ConnectionPhase::Connecting
    ));

    // Cancelling a parked reconnect settles it immediately while leaving conn1 draining.
    let mut state = State::new(Duration::from_secs(30));
    state.insert_connection(Connection::new(
        conn1,
        peripheral,
        "peer-9".to_owned(),
        cmd1,
    ));
    events.clear();
    assert_eq!(
        cancel_operation(&mut state, cmd1, &mut events),
        CancelOutcome::Requested
    );
    state.connection_mut(conn1).unwrap().phase = ConnectionPhase::CancellingConnect {
        pending_reconnect: Some(PendingReconnect {
            connection_id: conn2,
            peripheral_id: peripheral,
            connect_command: cmd2,
        }),
    };
    events.clear();
    assert_eq!(
        cancel_operation(&mut state, cmd2, &mut events),
        CancelOutcome::Requested
    );
    assert!(matches!(
        state.connection(conn1).unwrap().phase,
        ConnectionPhase::CancellingConnect {
            pending_reconnect: None
        }
    ));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(err) }
            if *command_id == cmd2 && err.category == BleErrorCategory::Cancelled
    )));

    // Adapter loss settles a parked reconnect too.
    state.connection_mut(conn1).unwrap().phase = ConnectionPhase::CancellingConnect {
        pending_reconnect: Some(PendingReconnect {
            connection_id: conn2,
            peripheral_id: peripheral,
            connect_command: cmd2,
        }),
    };
    events.clear();
    handle_adapter_state_change(
        &mut state,
        CBManagerState::PoweredOff,
        CBManagerAuthorization::AllowedAlways,
        &mut events,
    );
    assert!(state.connections.is_empty());
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(_) } if *command_id == cmd2
    )));
}
