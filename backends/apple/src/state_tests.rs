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
    Connection, ConnectionPhase, IoOperation, PendingReconnect, State, WatchdogKind,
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
    link.io
        .try_push_back(rssi_op(conn_id, queued_cmd.value))
        .unwrap();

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
    link.io
        .try_push_back(rssi_op(conn_id, cap_cmd.value))
        .unwrap();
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
    link.io
        .try_push_back(rssi_op(conn_id, front_cmd.value))
        .unwrap();
    link.io
        .try_push_back(rssi_op(conn_id, tail_cmd.value))
        .unwrap();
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
    link.io.try_push_back(rssi_op(conn_id, 23)).unwrap();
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

pub(crate) fn native_characteristic() -> NativeRetained<CBCharacteristic> {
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

pub(crate) fn read_op(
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
    link.subscriptions
        .insert(characteristic_id, SubscriptionId { value: 3 });
    (conn_id, characteristic_id)
}

// Same UUID as the subscribed characteristic, but a distinct handle and native object.
fn start_sibling_read(
    link: &mut Connection,
    command: u64,
) -> (GattCharacteristicId, NativeRetained<CBCharacteristic>) {
    let id = GattCharacteristicId { value: 10 };
    let native = native_characteristic();
    link.characteristics.insert(id, native.clone());
    link.validate_read(id).unwrap();
    link.io.set_active(read_op(link.id, command, id, &native));
    (id, native)
}

#[test]
fn reads_and_pending_enables_exclude_each_other_until_cancel_or_completion() {
    use bleng_core::{NotificationAction, SetNotificationsCommand};

    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (connection_id, characteristic_id) = link_with_session(&mut state, &native);
    let enable = SetNotificationsCommand {
        command_id: CommandId { value: 20 },
        connection_id,
        gatt_session_id: GattSessionId { value: 5 },
        subscription_id: SubscriptionId { value: 4 },
        characteristic_id,
        action: NotificationAction::Enable {
            mode: NotificationModeRequest::PlatformDefault,
        },
    };
    let link = state.connection_mut(connection_id).unwrap();
    assert!(link.validate_subscription(&enable).is_err());
    link.subscriptions.clear();
    link.io.set_active(rssi_op(connection_id, 18));
    link.io
        .try_push_back(read_op(connection_id, 19, characteristic_id, &native))
        .unwrap();
    assert!(link.validate_subscription(&enable).is_err());
    let mut events = Vec::new();
    assert_eq!(
        cancel_operation(&mut state, CommandId { value: 19 }, &mut events),
        CancelOutcome::Requested
    );
    events.clear();
    let link = state.connection_mut(connection_id).unwrap();
    link.validate_subscription(&enable).unwrap();
    link.io
        .try_push_back(IoOperation::SetNotifications {
            command: enable,
            characteristic_id,
            characteristic: native.clone(),
            enable: true,
            mode: Some(NotificationMode::Notification),
        })
        .unwrap();
    assert!(link.validate_read(characteristic_id).is_err());
    link.io.take_active();
    let operation = link.io.pop_front().unwrap();
    link.io.set_active(operation);
    assert!(link.validate_read(characteristic_id).is_err());
    handle_characteristic_value(
        &mut state,
        connection_id,
        native.as_ref(),
        None,
        &mut events,
    );
    assert!(events.is_empty());
    // The offline characteristic still reports isNotifying=false, so this enable fails.
    crate::gatt::handle_notification_state(
        &mut state,
        connection_id,
        native.as_ref(),
        None,
        &mut events,
    );
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { error: Some(_), .. }]
    ));
    state
        .connection(connection_id)
        .unwrap()
        .validate_read(characteristic_id)
        .unwrap();
}

#[test]
fn successful_disable_fences_late_values_only_on_the_same_native_object() {
    use bleng_core::{CommandDispatchError, NotificationAction, SetNotificationsCommand};

    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (connection_id, characteristic_id) = link_with_session(&mut state, &native);
    let disable = SetNotificationsCommand {
        command_id: CommandId { value: 20 },
        connection_id,
        gatt_session_id: GattSessionId { value: 5 },
        subscription_id: SubscriptionId { value: 3 },
        characteristic_id,
        action: NotificationAction::Disable,
    };
    let link = state.connection_mut(connection_id).unwrap();
    assert!(matches!(
        link.validate_read(characteristic_id),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    link.validate_subscription(&disable).unwrap();
    link.io.set_active(IoOperation::SetNotifications {
        command: disable,
        characteristic_id,
        characteristic: native.clone(),
        enable: false,
        mode: None,
    });
    assert!(link.validate_subscription(&disable).is_err());
    let mut events = Vec::new();
    handle_characteristic_value(
        &mut state,
        connection_id,
        native.as_ref(),
        None,
        &mut events,
    );
    assert!(
        matches!(events.as_slice(), [BleEvent::NotificationReceived { subscription_id, .. }] if *subscription_id == disable.subscription_id)
    );
    events.clear();
    crate::gatt::handle_notification_state(
        &mut state,
        connection_id,
        native.as_ref(),
        None,
        &mut events,
    );
    assert!(matches!(
        events.as_slice(),
        [
            BleEvent::NotificationStateChanged {
                state: bleng_core::NotificationState::Disabled,
                ..
            },
            BleEvent::CommandCompleted { error: None, .. }
        ]
    ));
    events.clear();
    let link = state.connection_mut(connection_id).unwrap();
    assert!(link.validate_subscription(&disable).is_err());
    assert!(matches!(
        link.validate_read(characteristic_id),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    let (other, other_native) = start_sibling_read(link, 21);
    handle_characteristic_value(
        &mut state,
        connection_id,
        native.as_ref(),
        None,
        &mut events,
    );
    assert!(events.is_empty());
    handle_characteristic_value(
        &mut state,
        connection_id,
        other_native.as_ref(),
        None,
        &mut events,
    );
    assert!(
        matches!(events.first(), Some(BleEvent::CharacteristicRead { characteristic_id, .. }) if *characteristic_id == other)
    );
    handle_services_modified(&mut state, connection_id, &mut events);
    events.clear();
    let link = state.connection_mut(connection_id).unwrap();
    let fresh_id = GattCharacteristicId { value: 11 };
    let fresh = native_characteristic();
    link.gatt_session = Some(GattSessionId { value: 6 });
    link.characteristics.insert(fresh_id, fresh.clone());
    link.validate_read(fresh_id).unwrap();
    link.subscriptions
        .insert(fresh_id, SubscriptionId { value: 4 });
    handle_characteristic_value(
        &mut state,
        connection_id,
        native.as_ref(),
        None,
        &mut events,
    );
    assert!(events.is_empty());
    handle_characteristic_value(&mut state, connection_id, fresh.as_ref(), None, &mut events);
    assert!(
        matches!(events.as_slice(), [BleEvent::NotificationReceived {
        gatt_session_id, characteristic_id, subscription_id, ..
    }] if gatt_session_id.value == 6 && *characteristic_id == fresh_id && subscription_id.value == 4)
    );
}

fn rediscover_characteristic(
    state: &mut State,
    connection_id: ConnectionId,
    native: &NativeRetained<CBCharacteristic>,
) -> GattCharacteristicId {
    use crate::model::{CharacteristicDraft, DiscoveryStage, ServiceDraft};
    use objc2_core_bluetooth::CBMutableService;

    state
        .begin_discovery(bleng_core::DiscoverGattCommand {
            command_id: 21.into(),
            connection_id,
            gatt_session_id: 6.into(),
        })
        .unwrap();
    let mut draft = state
        .connection_mut(connection_id)
        .unwrap()
        .discovery
        .take()
        .unwrap();
    let uuid = unsafe { CBUUID::UUIDWithString(&NSString::from_str("FFF0")) };
    let service =
        unsafe { CBMutableService::initWithType_primary(CBMutableService::alloc(), &uuid, true) };
    let id = GattCharacteristicId { value: 11 };
    draft.services.push(ServiceDraft {
        id: 10.into(),
        native: NativeRetained(service.into_super()),
        uuid: crate::mapper::canonical_uuid(&uuid),
        primary: true,
        characteristics: vec![CharacteristicDraft {
            id,
            native: native.clone(),
            uuid: crate::mapper::canonical_uuid(&*unsafe { native.as_ref().UUID() }),
            properties: crate::mapper::properties(unsafe { native.as_ref().properties() }),
            descriptors: Vec::new(),
        }],
    });
    draft.stage = DiscoveryStage::Complete;
    crate::discovery::finish_discovery(draft, state, &mut Vec::new());
    id
}

fn disabled_characteristic() -> (State, ConnectionId, NativeRetained<CBCharacteristic>) {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (connection_id, characteristic_id) = link_with_session(&mut state, &native);
    let command = bleng_core::SetNotificationsCommand {
        command_id: 20.into(),
        connection_id,
        gatt_session_id: 5.into(),
        subscription_id: 3.into(),
        characteristic_id,
        action: bleng_core::NotificationAction::Disable,
    };
    let link = state.connection_mut(connection_id).unwrap();
    link.validate_subscription(&command).unwrap();
    link.io.set_active(IoOperation::SetNotifications {
        command,
        characteristic_id,
        characteristic: native.clone(),
        enable: false,
        mode: None,
    });
    crate::gatt::handle_notification_state(
        &mut state,
        connection_id,
        native.as_ref(),
        None,
        &mut Vec::new(),
    );
    assert!(
        state
            .connection(connection_id)
            .unwrap()
            .subscriptions
            .is_empty()
    );
    unsafe {
        native
            .as_ref()
            .downcast_ref::<CBMutableCharacteristic>()
            .unwrap()
            .setValue(Some(&objc2_foundation::NSData::with_bytes(&[0xab])));
    }
    (state, connection_id, native)
}

#[test]
fn reused_native_after_disable_cannot_turn_a_late_value_into_a_new_read() {
    let (mut state, id, native) = disabled_characteristic();
    let characteristic_id = rediscover_characteristic(&mut state, id, &native);
    let link = state.connection_mut(id).unwrap();
    assert!(!unsafe { native.as_ref().isNotifying() });
    assert!(matches!(
        link.validate_read(characteristic_id),
        Err(bleng_core::CommandDispatchError::InvalidState { .. })
    ));
    // A real sibling read must survive the old object's callback even with the same UUID.
    let (other, fresh) = start_sibling_read(link, 22);
    state.arm_watchdog(id, WatchdogKind::Io);
    let mut events = Vec::new();
    handle_characteristic_value(&mut state, id, native.as_ref(), None, &mut events);
    assert!(events.is_empty(), "{events:?}");
    handle_characteristic_value(&mut state, id, fresh.as_ref(), None, &mut events);
    assert!(
        matches!(events.first(), Some(BleEvent::CharacteristicRead { characteristic_id, command_id, .. }) if *characteristic_id == other && command_id.value == 22)
    );
}

#[test]
fn reused_native_after_service_invalidation_keeps_the_read_fence() {
    for disabled in [false, true] {
        let (mut state, id, native) = if disabled {
            disabled_characteristic()
        } else {
            let mut state = State::new(Duration::from_secs(30));
            let native = native_characteristic();
            let (id, _) = link_with_session(&mut state, &native);
            (state, id, native)
        };
        handle_services_modified(&mut state, id, &mut Vec::new());
        let handle = rediscover_characteristic(&mut state, id, &native);
        let link = state.connection(id).unwrap();
        assert!(
            matches!(
                link.validate_read(handle),
                Err(bleng_core::CommandDispatchError::InvalidState { .. })
            ),
            "disabled={disabled}"
        );
    }
}

#[test]
fn reused_native_on_reenable_routes_the_first_value_to_the_active_owner() {
    for rediscover in [false, true] {
        let (mut state, id, native) = disabled_characteristic();
        if rediscover {
            handle_services_modified(&mut state, id, &mut Vec::new());
            rediscover_characteristic(&mut state, id, &native);
        }
        let link = state.connection_mut(id).unwrap();
        let handle = link.characteristic_id(native.as_ref()).unwrap();
        let session = link.gatt_session.unwrap();
        let owner = SubscriptionId { value: 4 };
        link.validate_subscription(&bleng_core::SetNotificationsCommand {
            command_id: 22.into(),
            connection_id: id,
            gatt_session_id: session,
            subscription_id: owner,
            characteristic_id: handle,
            action: bleng_core::NotificationAction::Enable {
                mode: NotificationModeRequest::PlatformDefault,
            },
        })
        .unwrap();
        // Offline CBMutableCharacteristic has no central. Seed the post-success route.
        link.subscriptions.insert(handle, owner);
        let mut events = Vec::new();
        handle_characteristic_value(&mut state, id, native.as_ref(), None, &mut events);
        assert_eq!(
            events,
            [BleEvent::NotificationReceived {
                connection_id: id,
                gatt_session_id: session,
                subscription_id: owner,
                characteristic_id: handle,
                value: vec![0xab],
            }]
        );
    }
}

#[test]
fn notification_identity_budget_reclaims_dead_objects_without_evicting_live_sources() {
    let mut state = State::new(Duration::from_secs(30));
    let id = connected_link(&mut state, 1);
    let link = state.connection_mut(id).unwrap();
    let mut sources: Vec<_> = (0..crate::model::MAXIMUM_DISCOVERED_CHARACTERISTICS)
        .map(|_| native_characteristic())
        .collect();
    for source in &sources {
        link.read_fences.remember(source.as_ref());
    }
    let handle = GattCharacteristicId { value: 9 };
    let enable = bleng_core::SetNotificationsCommand {
        command_id: 22.into(),
        connection_id: id,
        gatt_session_id: 6.into(),
        subscription_id: 4.into(),
        characteristic_id: handle,
        action: bleng_core::NotificationAction::Enable {
            mode: NotificationModeRequest::PlatformDefault,
        },
    };
    link.gatt_session = Some(6.into());
    link.characteristics.insert(handle, sources[0].clone());
    link.validate_subscription(&enable).unwrap();
    assert!(link.validate_read(handle).is_err());
    link.characteristics.insert(handle, native_characteristic());
    link.validate_read(handle).unwrap();
    assert!(matches!(
        link.validate_subscription(&enable),
        Err(bleng_core::CommandDispatchError::ResourceExhausted { .. })
    ));
    drop(sources.pop());
    link.validate_subscription(&enable).unwrap();
    link.clear_database();
    assert!(link.read_fences.contains(sources[0].as_ref()));
    assert_eq!(link.read_fences.len(), sources.len());
}

#[test]
fn rediscovery_after_cancelled_disable_preserves_the_live_ccc_owner() {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (id, characteristic) = link_with_session(&mut state, &native);
    let disable = bleng_core::SetNotificationsCommand {
        command_id: CommandId { value: 20 },
        connection_id: id,
        gatt_session_id: GattSessionId { value: 5 },
        subscription_id: SubscriptionId { value: 3 },
        characteristic_id: characteristic,
        action: bleng_core::NotificationAction::Disable,
    };
    let link = state.connection_mut(id).unwrap();
    link.io.set_active(rssi_op(id, 19));
    link.io
        .try_push_back(IoOperation::SetNotifications {
            command: disable,
            characteristic_id: characteristic,
            characteristic: native.clone(),
            enable: false,
            mode: None,
        })
        .unwrap();
    let mut events = Vec::new();
    assert_eq!(
        cancel_operation(&mut state, CommandId { value: 20 }, &mut events),
        CancelOutcome::Requested
    );
    crate::gatt::handle_rssi(
        &mut state,
        id,
        &objc2_foundation::NSNumber::new_i16(-45),
        None,
        &mut events,
    );
    events.clear();
    let discovery = bleng_core::DiscoverGattCommand {
        command_id: CommandId { value: 21 },
        connection_id: id,
        gatt_session_id: GattSessionId { value: 6 },
    };
    assert!(state.begin_discovery(discovery).is_err());
    let link = state.connection(id).unwrap();
    assert!(link.discovery.is_none() && link.watchdog.active().is_none());
    handle_characteristic_value(&mut state, id, native.as_ref(), None, &mut events);
    assert!(
        matches!(events.as_slice(), [BleEvent::NotificationReceived {
        subscription_id, gatt_session_id, characteristic_id, ..
    }] if subscription_id.value == 3 && gatt_session_id.value == 5 && *characteristic_id == characteristic)
    );
    handle_services_modified(&mut state, id, &mut events);
    state.begin_discovery(discovery).unwrap();
    assert_eq!(
        cancel_operation(&mut state, discovery.command_id, &mut events),
        CancelOutcome::NotCancellable
    );
    events.clear();
    handle_characteristic_value(&mut state, id, native.as_ref(), None, &mut events);
    assert!(events.is_empty());
    assert!(state.connection(id).unwrap().discovery.is_some());
}

#[test]
fn did_modify_services_retires_session_io_then_publishes_gatt_invalidated_once() {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (conn_id, characteristic_id) = link_with_session(&mut state, &native);
    let link = state.connection_mut(conn_id).unwrap();
    start_sibling_read(link, 30);
    link.io
        .try_push_back(write_op(conn_id, 31, characteristic_id, &native))
        .unwrap();
    link.io.try_push_back(rssi_op(conn_id, 32)).unwrap();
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
    assert!(link.orphans.has_io());
    assert!(link.orphans.watchdog_active().is_some());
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
    let (conn_id, _) = link_with_session(&mut state, &native);
    let link = state.connection_mut(conn_id).unwrap();
    let (_, read_native) = start_sibling_read(link, 40);
    link.io.try_push_back(rssi_op(conn_id, 41)).unwrap();
    state.arm_watchdog(conn_id, WatchdogKind::Io);
    let mut events = Vec::new();
    handle_services_modified(&mut state, conn_id, &mut events);

    // A late notification must not release the read's fence, even with the same UUID.
    events.clear();
    handle_characteristic_value(&mut state, conn_id, native.as_ref(), None, &mut events);
    assert!(events.is_empty());

    // Only the old read's native reply restarts the lane.
    handle_characteristic_value(&mut state, conn_id, read_native.as_ref(), None, &mut events);
    let link = state.connection(conn_id).unwrap();
    assert!(!link.orphans.has_io());
    assert!(link.orphans.watchdog_active().is_none());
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
fn orphan_discovery_timeout_and_missing_disconnect_keep_the_identifier_fenced() {
    let mut state = State::new(Duration::from_secs(30));
    let id = connected_link(&mut state, 1);
    let command = bleng_core::DiscoverGattCommand {
        command_id: CommandId { value: 50 },
        connection_id: id,
        gatt_session_id: GattSessionId { value: 6 },
    };
    state.begin_discovery(command).unwrap();
    let mut events = Vec::new();
    handle_services_modified(&mut state, id, &mut events);
    let token = state
        .connection(id)
        .unwrap()
        .orphans
        .watchdog_active()
        .unwrap();
    events.clear();
    expire_locked(&mut state, id.value, token, &mut events);
    assert!(state.begin_discovery(command).is_err());
    assert!(events.is_empty());
    let (token, kind) = state.connection(id).unwrap().watchdog.active().unwrap();
    assert_eq!(kind, WatchdogKind::Disconnect);
    expire_locked(&mut state, id.value, token, &mut events);
    assert!(state.connection(id).is_none());
    assert!(state.admit_new_link("peer-1").is_err());
    assert_eq!(state.route_link_terminal("peer-1"), None);
    assert!(state.admit_new_link("peer-1").is_ok());
}

#[test]
fn adapter_loss_during_watchdog_retirement_does_not_reopen_the_identifier() {
    let mut state = State::new(Duration::from_secs(30));
    let id = connected_link(&mut state, 1);
    state.arm_watchdog(id, WatchdogKind::Io);
    let token = state.connection(id).unwrap().watchdog.active().unwrap().0;
    let mut events = Vec::new();
    expire_locked(&mut state, id.value, token, &mut events);
    handle_adapter_state_change(
        &mut state,
        CBManagerState::PoweredOff,
        CBManagerAuthorization::AllowedAlways,
        &mut events,
    );
    assert!(state.connection(id).is_none());
    assert!(state.admit_new_link("peer-1").is_err());
    assert_eq!(state.route_link_terminal("peer-1"), None);
    assert!(state.admit_new_link("peer-1").is_ok());
}

#[test]
fn quarantine_reserves_space_for_live_links_and_never_evicts_undrained_peers() {
    let mut state = State::new(Duration::from_secs(30));
    for index in 1..=bleng_backend_kit::identity::DEFAULT_MAX_ENTRIES as u64 {
        let id = connected_link(&mut state, index);
        state.quarantine_connection(id).unwrap();
    }
    assert!(matches!(
        state.admit_new_link("new"),
        Err(bleng_core::CommandDispatchError::ResourceExhausted { .. })
    ));
    assert!(state.is_quarantined("peer-1"));
    assert_eq!(state.route_link_terminal("peer-2"), None);
    assert!(state.admit_new_link("new").is_ok());
    let _ = state.remove_all_connections();
    assert!(!state.is_quarantined("peer-1"));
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
    assert!(!link.orphans.has_io());
}

#[test]
fn orphan_io_timeout_retires_the_link_and_aborts_surviving_work() {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (conn_id, _) = link_with_session(&mut state, &native);
    let link = state.connection_mut(conn_id).unwrap();
    start_sibling_read(link, 60);
    link.io.try_push_back(rssi_op(conn_id, 61)).unwrap();
    state.arm_watchdog(conn_id, WatchdogKind::Io);
    let mut events = Vec::new();
    handle_services_modified(&mut state, conn_id, &mut events);
    let token = state
        .connection(conn_id)
        .unwrap()
        .orphans
        .watchdog_active()
        .unwrap();

    events.clear();
    expire_locked(&mut state, conn_id.value, token, &mut events);

    let link = state.connection(conn_id).unwrap();
    assert!(matches!(link.phase, ConnectionPhase::Retiring));
    assert!(!link.orphans.has_io());
    assert!(matches!(
        link.watchdog.active(),
        Some((_, WatchdogKind::Disconnect))
    ));
    assert!(matches!(events.as_slice(), [
        BleEvent::CommandCompleted { command_id, error: Some(error) }
    ] if command_id.value == 61 && error.category == BleErrorCategory::OperationAborted));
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
fn delegate_panic_quarantines_connecting_peer_until_native_terminal() {
    for parked in [false, true] {
        let mut state = State::new(Duration::from_secs(30));
        let mut events = Vec::new();
        let mut link = Connection::new(1.into(), 9.into(), "peer-9".into(), 51.into());
        if parked {
            link.phase = ConnectionPhase::CancellingConnect {
                pending_reconnect: Some(PendingReconnect {
                    connection_id: 2.into(),
                    peripheral_id: 9.into(),
                    connect_command: 52.into(),
                }),
            };
        }
        state.insert_connection(link);
        fail_closed_after_panic(&mut state, "didConnect", Some("peer-9"), &mut events);
        let expected = if parked { 52 } else { 51 };
        assert!(matches!(events.as_slice(), [
            BleEvent::BackendError { .. },
            BleEvent::ConnectionStateChanged { result: ConnectionStateResult::Err { .. }, .. },
            BleEvent::CommandCompleted { command_id, error: Some(_) }
        ] if command_id.value == expected));
        assert!(state.connections.is_empty());
        assert!(state.admit_new_link("peer-9").is_err(), "parked={parked}");
        assert!(state.admit_new_link("other").is_ok());
        assert_eq!(state.route_link_terminal("peer-9"), None);
        assert!(state.admit_new_link("peer-9").is_ok());
    }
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
fn adapter_loss_retires_ccc_and_orphan_work_once_without_reopening_old_callbacks() {
    let mut state = State::new(Duration::from_secs(30));
    let native = native_characteristic();
    let (a, _) = link_with_session(&mut state, &native);
    let b = connected_link(&mut state, 2);
    let mut events = Vec::new();
    state
        .begin_discovery(bleng_core::DiscoverGattCommand {
            command_id: CommandId { value: 70 },
            connection_id: b,
            gatt_session_id: GattSessionId { value: 12 },
        })
        .unwrap();
    handle_services_modified(&mut state, b, &mut events);
    let orphan = state
        .connection(b)
        .unwrap()
        .orphans
        .watchdog_active()
        .unwrap();
    let link = state.connection_mut(a).unwrap();
    let (_, read_native) = start_sibling_read(link, 71);
    link.io.try_push_back(rssi_op(a, 72)).unwrap();
    state.arm_watchdog(a, WatchdogKind::Io);
    let active = state.connection(a).unwrap().watchdog.active().unwrap().0;
    events.clear();
    handle_adapter_state_change(
        &mut state,
        CBManagerState::Unauthorized,
        CBManagerAuthorization::Denied,
        &mut events,
    );
    assert!(state.connections.is_empty() && state.connection_by_identifier.is_empty());
    let mut commands = Vec::new();
    let mut lost = Vec::new();
    for event in &events {
        match event {
            BleEvent::CommandCompleted {
                command_id,
                error: Some(error),
            } => {
                commands.push(command_id.value);
                assert_eq!(error.category, BleErrorCategory::Permission);
            }
            BleEvent::ConnectionStateChanged {
                connection_id,
                result: ConnectionStateResult::Err { error },
                ..
            } => {
                lost.push(connection_id.value);
                assert_eq!(error.category, BleErrorCategory::Permission);
            }
            BleEvent::AdapterSnapshotChanged { .. } => {}
            other => panic!("unexpected retirement: {other:?}"),
        }
    }
    lost.sort_unstable();
    assert_eq!(lost, [1, 2]);
    assert_eq!(commands, [71, 72]);
    handle_adapter_state_change(
        &mut state,
        CBManagerState::PoweredOn,
        CBManagerAuthorization::AllowedAlways,
        &mut events,
    );
    events.clear();
    expire_locked(&mut state, a.value, active, &mut events);
    expire_locked(&mut state, b.value, orphan, &mut events);
    handle_characteristic_value(&mut state, a, native.as_ref(), None, &mut events);
    handle_characteristic_value(&mut state, a, read_native.as_ref(), None, &mut events);
    assert!(events.is_empty());
    assert!(state.admit_new_link("peer-2").is_err());
    assert_eq!(state.route_link_terminal("peer-2"), None);
    assert!(state.admit_new_link("peer-2").is_ok());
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
        .try_push_back(rssi_op(conn_id, 1))
        .unwrap();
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
fn cancel_connect_drain_timeout_fails_parked_reconnect_and_quarantines_until_terminal() {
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

    // A racing didConnect must reissue cancellation without extending the original deadline.
    assert_eq!(
        handle_connected(&mut state, conn1, &mut events),
        ConnectTransition::CancelLink
    );
    assert!(events.is_empty());
    expire_locked(&mut state, conn1.value, token, &mut events);
    assert!(matches!(events.as_slice(), [
        BleEvent::ConnectionStateChanged { command_id: Some(id), connection_id, result: ConnectionStateResult::Err { .. } },
        BleEvent::CommandCompleted { command_id, error: Some(error) }
    ] if *id == cmd2 && *connection_id == conn2 && *command_id == cmd2 && error.category == BleErrorCategory::Timeout));
    assert!(state.connection(conn1).is_none());
    assert!(state.connection(conn2).is_none());
    assert!(state.admit_new_link("peer-9").is_err());
    assert!(state.admit_new_link("other").is_ok());
    events.clear();
    expire_locked(&mut state, conn1.value, token, &mut events);
    assert!(events.is_empty());
    assert_eq!(state.route_link_terminal("peer-9"), None);
    assert!(state.admit_new_link("peer-9").is_ok());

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

    // Adapter loss settles a parked reconnect too, but does not drain the native cancel.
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
    assert!(state.admit_new_link("peer-9").is_err());
    assert_eq!(state.route_link_terminal("peer-9"), None);
    assert!(state.admit_new_link("peer-9").is_ok());
}

#[test]
fn fail_closed_after_panic_settles_disconnecting_retiring_and_cancelling_connect_links() {
    for (idx, phase) in [
        (
            1,
            ConnectionPhase::Disconnecting {
                command: CommandId { value: 21 },
                pending_connect: false,
            },
        ),
        (2, ConnectionPhase::Retiring),
        (
            3,
            ConnectionPhase::CancellingConnect {
                pending_reconnect: None,
            },
        ),
    ] {
        let mut state = State::new(Duration::from_secs(30));
        let conn_id = ConnectionId { value: idx };
        let peer_name = format!("panic-peer-{idx}");
        let mut conn = Connection::new(
            conn_id,
            PeripheralId { value: idx },
            peer_name.clone(),
            CommandId { value: 10 + idx },
        );
        conn.connect_command = None;
        conn.phase = phase;
        state.insert_connection(conn);

        let mut events = Vec::new();
        fail_closed_after_panic(
            &mut state,
            "didDisconnectPeripheral:",
            Some(&peer_name),
            &mut events,
        );
        assert!(
            state.connection(conn_id).is_none(),
            "phase {idx} must be quarantined"
        );
        assert!(state.is_quarantined(&peer_name));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, BleEvent::BackendError { .. }))
        );
        match phase {
            ConnectionPhase::Disconnecting { command, .. } => {
                assert!(events.iter().any(|e| matches!(
                    e,
                    BleEvent::CommandCompleted { command_id, error: Some(_) } if *command_id == command
                )));
                assert!(events.iter().any(|e| matches!(
                    e,
                    BleEvent::ConnectionStateChanged {
                        connection_id,
                        result: ConnectionStateResult::Err { .. },
                        ..
                    } if *connection_id == conn_id
                )));
            }
            ConnectionPhase::Retiring => {
                assert!(events.iter().any(|e| matches!(
                    e,
                    BleEvent::ConnectionStateChanged {
                        connection_id,
                        result: ConnectionStateResult::Err { .. },
                        ..
                    } if *connection_id == conn_id
                )));
            }
            ConnectionPhase::CancellingConnect { .. } => {}
            _ => unreachable!(),
        }
    }
}

#[test]
fn push_connect_failure_during_pending_disconnect_emits_single_state_change() {
    let conn_id = ConnectionId { value: 44 };
    let connect_cmd = CommandId { value: 440 };
    let disconnect_cmd = CommandId { value: 441 };
    let mut conn = Connection::new(
        conn_id,
        PeripheralId { value: 44 },
        "peer-44".to_owned(),
        connect_cmd,
    );
    conn.phase = ConnectionPhase::Disconnecting {
        command: disconnect_cmd,
        pending_connect: true,
    };
    let mut events = Vec::new();
    crate::connection::push_connect_failure(
        &conn,
        crate::mapper::connection_error(None, "connect failed"),
        &mut events,
    );
    let state_changes: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, BleEvent::ConnectionStateChanged { .. }))
        .collect();
    assert_eq!(
        state_changes.len(),
        1,
        "must not emit duplicate ConnectionStateChanged: {events:?}"
    );
    assert!(matches!(
        state_changes[0],
        BleEvent::ConnectionStateChanged {
            command_id: Some(cmd),
            result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected },
            ..
        } if *cmd == disconnect_cmd
    ));
}

#[test]
fn promote_pending_reconnect_fails_cleanly_during_manager_recovery() {
    let mut state = State::new(Duration::from_secs(30));
    state.recovery = crate::model::Recovery::Lost;
    let pending = PendingReconnect {
        connection_id: ConnectionId { value: 88 },
        peripheral_id: PeripheralId { value: 88 },
        connect_command: CommandId { value: 880 },
    };
    let mut events = Vec::new();
    crate::connection::promote_pending_reconnect(
        &mut state,
        pending,
        "peer-88".to_owned(),
        &mut events,
    );
    assert!(
        state.connection(pending.connection_id).is_none(),
        "must not insert a zombie connection while manager recovery is active"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::ConnectionStateChanged {
            command_id: Some(cmd),
            connection_id,
            result: ConnectionStateResult::Err { .. },
        } if *cmd == pending.connect_command && *connection_id == pending.connection_id
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(_) } if *command_id == pending.connect_command
    )));
}
