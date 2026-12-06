//! Host-side unit tests for Android backend state transitions (no JVM required).
//!
//! Because every state transition in `link`, `io`, `bond`, and `model` returns [`NativeAction`]s
//! instead of invoking JNI directly, the full Android BLE state machine is verified on macOS.

use bleng_backend_kit::notifications::is_client_configuration;
use bleng_backend_kit::scan::StopScanCheck;
use bleng_core::{
    BleErrorCategory, BleEvent, BondState, CancelOutcome, CharacteristicProperties, CommandId,
    ConnectionState, ConnectionStateResult, GattCharacteristicId, GattDescriptorId, GattServiceId,
    GattSessionId, NotificationMode, NotificationModeRequest, NotificationState, ScanOptions,
    ScanSessionId, ScanStopResult, SubscriptionId,
};

use crate::bond::{BondRequestKind, on_bond_state};
use crate::io::{
    Io, IoNativeCall, NativeAction, cancel_queued, on_characteristic_changed,
    on_characteristic_read, on_characteristic_write, on_descriptor_read, on_descriptor_write,
    on_dispatch_failed, on_mtu, on_rssi, select_notification_mode, take_next_to_dispatch,
};
use crate::link::{
    ClientId, GATT_SUCCESS, Link, LinkPhase, STATE_CONNECTED, STATE_DISCONNECTED, WatchdogKind,
    on_connect_dispatch_failed, on_connection_state, on_service_changed, on_services_discovered,
};
use crate::mapper::{BOND_BONDED, BOND_BONDING, BOND_NONE};
use crate::model::{State, expire_in_state};
use crate::scan::{
    SCAN_START_WINDOW, SCAN_STARTS_PER_WINDOW, ScanThrottle, begin_start, finish_start,
    on_scan_failed,
};
use crate::topology::{
    CharacteristicNode, DescriptorNode, DescriptorTarget, ServiceNode, Topology,
};

fn empty_properties() -> CharacteristicProperties {
    CharacteristicProperties {
        readable: false,
        writable_with_response: false,
        writable_without_response: false,
        notifiable: false,
        indicatable: false,
    }
}

fn connected_state(connection: u64, client: ClientId) -> State {
    let mut state = State::default();
    state.initialized = true;
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:FF").unwrap();
    let mut link = Link::new(
        client,
        peripheral,
        CommandId { value: 1 },
        "AA:BB:CC:DD:EE:FF".to_owned(),
    );
    link.phase = LinkPhase::Connected;
    link.connect_command = None;
    link.gatt_session = Some(GattSessionId { value: 3 });
    state.insert_link(connection, link);
    state
}

#[test]
fn discovery_commits_session_only_on_success_and_preserves_previous_on_failure() {
    let mut state = connected_state(9, ClientId(17));
    let old_session = GattSessionId { value: 3 };
    let new_session = GattSessionId { value: 4 };
    state.links.get_mut(&9).unwrap().subscriptions.insert(
        GattCharacteristicId { value: 1 },
        crate::link::Subscription {
            id: SubscriptionId { value: 1 },
            instance: 10,
        },
    );

    // Failed discovery keeps previous gatt_session and subscriptions intact.
    state.links.get_mut(&9).unwrap().pending_discovery =
        Some((CommandId { value: 7 }, new_session));
    let mut events = Vec::new();
    let _ = on_services_discovered(&mut state, 9, 133, &[], &mut events);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if command_id.value == 7 && err.category == BleErrorCategory::Gatt
    ));
    let link = &state.links[&9];
    assert_eq!(link.gatt_session, Some(old_session));
    assert_eq!(link.subscriptions.len(), 1);

    // Truncated blob fails with Internal and still keeps previous session.
    events.clear();
    state.links.get_mut(&9).unwrap().pending_discovery =
        Some((CommandId { value: 8 }, new_session));
    let _ = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[], &mut events);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if command_id.value == 8 && err.category == BleErrorCategory::Internal
    ));
    assert_eq!(state.links[&9].gatt_session, Some(old_session));

    // Valid empty table commits new_session and clears stale subscriptions.
    events.clear();
    state.links.get_mut(&9).unwrap().pending_discovery =
        Some((CommandId { value: 9 }, new_session));
    let _ = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], &mut events);
    assert!(matches!(
        events.as_slice(),
        [
            BleEvent::GattDiscovered { database, .. },
            BleEvent::CommandCompleted { error: None, .. }
        ] if database.services.is_empty() && database.gatt_session_id == new_session
    ));
    let link = &state.links[&9];
    assert_eq!(link.gatt_session, Some(new_session));
    assert!(link.subscriptions.is_empty());

    // Duplicate callback after completion is ignored.
    events.clear();
    let _ = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], &mut events);
    assert!(events.is_empty());
}

#[test]
fn connect_command_can_be_cancelled_while_connecting() {
    let mut state = State::default();
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:01").unwrap();
    let connect_cmd = CommandId { value: 11 };
    state.insert_link(
        1,
        Link::new(
            ClientId(1),
            peripheral,
            connect_cmd,
            "AA:BB:CC:DD:EE:01".to_owned(),
        ),
    );

    let mut events = Vec::new();
    let (outcome, actions) = cancel_queued(&mut state, connect_cmd, &mut events);
    assert_eq!(outcome, CancelOutcome::Requested);
    assert_eq!(actions, vec![NativeAction::ReleaseClient(ClientId(1))]);
    assert!(!state.links.contains_key(&1));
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
            && connection_id.value == 1
            && changed_err.category == BleErrorCategory::Cancelled
            && *completed_cmd == connect_cmd
            && completed_err.category == BleErrorCategory::Cancelled
    ));

    let (outcome, actions) = cancel_queued(&mut state, connect_cmd, &mut events);
    assert_eq!(outcome, CancelOutcome::NotInFlight);
    assert!(actions.is_empty());
}

#[test]
fn connect_then_cancel_transitions_connect_command_out_of_flight() {
    let mut state = State::default();
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:01").unwrap();
    let connect_cmd = CommandId { value: 11 };
    state.insert_link(
        1,
        Link::new(
            ClientId(1),
            peripheral,
            connect_cmd,
            "AA:BB:CC:DD:EE:01".to_owned(),
        ),
    );

    let mut events = Vec::new();
    let actions = on_connection_state(&mut state, 1, GATT_SUCCESS, STATE_CONNECTED, &mut events);
    assert!(actions.is_empty());
    assert_eq!(state.links[&1].phase, LinkPhase::Connected);
    assert_eq!(state.links[&1].connect_command, None);

    let (outcome, _) = cancel_queued(&mut state, connect_cmd, &mut events);
    assert_eq!(outcome, CancelOutcome::NotInFlight);
}

#[test]
fn disconnect_during_connecting_settles_both_connect_and_disconnect() {
    let mut state = State::default();
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:02").unwrap();
    let connect_cmd = CommandId { value: 10 };
    let disconnect_cmd = CommandId { value: 11 };
    let mut link = Link::new(
        ClientId(5),
        peripheral,
        connect_cmd,
        "AA:BB:CC:DD:EE:02".to_owned(),
    );
    link.phase = LinkPhase::Disconnecting {
        command: disconnect_cmd,
        pending_connect: true,
    };
    state.insert_link(2, link);

    let mut events = Vec::new();
    // Disconnect command itself is not cancellable.
    let (outcome, _) = cancel_queued(&mut state, disconnect_cmd, &mut events);
    assert_eq!(outcome, CancelOutcome::NotCancellable);

    // If STATE_CONNECTED races in while disconnecting, we emit DisconnectGatt.
    let actions = on_connection_state(&mut state, 2, GATT_SUCCESS, STATE_CONNECTED, &mut events);
    assert_eq!(actions, vec![NativeAction::DisconnectGatt(ClientId(5))]);

    // When STATE_DISCONNECTED arrives, connect settles Cancelled, disconnect settles Ok, client released.
    let actions = on_connection_state(&mut state, 2, GATT_SUCCESS, STATE_DISCONNECTED, &mut events);
    assert_eq!(actions, vec![NativeAction::ReleaseClient(ClientId(5))]);
    assert!(!state.links.contains_key(&2));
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
fn watchdog_expiry_during_disconnect_settles_pending_commands_and_releases_client() {
    let mut state = State::default();
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:03").unwrap();
    let connect_cmd = CommandId { value: 20 };
    let disconnect_cmd = CommandId { value: 21 };
    let mut link = Link::new(
        ClientId(8),
        peripheral,
        connect_cmd,
        "AA:BB:CC:DD:EE:03".to_owned(),
    );
    link.phase = LinkPhase::Disconnecting {
        command: disconnect_cmd,
        pending_connect: true,
    };
    state.insert_link(3, link);
    let token = state.arm_watchdog(3, WatchdogKind::Disconnect).unwrap();

    // Stale token does nothing.
    let mut events = Vec::new();
    let actions = expire_in_state(&mut state, 3, token + 1, &mut events);
    assert!(actions.is_empty());
    assert!(state.links.contains_key(&3));

    // Matching token expires fail-closed.
    let actions = expire_in_state(&mut state, 3, token, &mut events);
    assert_eq!(actions, vec![NativeAction::ReleaseClient(ClientId(8))]);
    assert!(!state.links.contains_key(&3));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(err) }
            if *command_id == connect_cmd && err.category == BleErrorCategory::Timeout
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(err) }
            if *command_id == disconnect_cmd && err.category == BleErrorCategory::Timeout
    )));
}

#[test]
fn out_of_lock_io_dispatch_and_callbacks_drive_queue_in_order() {
    let mut state = connected_state(9, ClientId(17));
    let char_id = GattCharacteristicId { value: 5 };
    let link = state.links.get_mut(&9).unwrap();
    link.io.push_back(Io::Read {
        command: CommandId { value: 10 },
        characteristic: char_id,
        instance: 21,
    });
    link.io.push_back(Io::Write {
        command: CommandId { value: 11 },
        characteristic: char_id,
        instance: 21,
        value: vec![0xab],
        without_response: false,
    });

    let dispatch = take_next_to_dispatch(&mut state, 9).expect("read popped");
    assert_eq!(dispatch.command, CommandId { value: 10 });
    assert_eq!(dispatch.call, IoNativeCall::Read { instance: 21 });
    // Lane is busy while active.
    assert!(take_next_to_dispatch(&mut state, 9).is_none());

    let mut events = Vec::new();
    let actions = on_characteristic_read(
        &mut state,
        9,
        21,
        GATT_SUCCESS,
        b"BleHub".to_vec(),
        &mut events,
    );
    assert_eq!(actions, vec![NativeAction::DriveIo(9)]);
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CharacteristicRead { command_id, value, .. }
            if command_id.value == 10 && value == b"BleHub"
    )));

    // Next operation pops cleanly.
    let dispatch = take_next_to_dispatch(&mut state, 9).expect("write popped");
    assert_eq!(dispatch.command, CommandId { value: 11 });
    events.clear();
    let actions = on_characteristic_write(&mut state, 9, 21, 0x0e, &mut events);
    assert_eq!(actions, vec![NativeAction::DriveIo(9)]);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if command_id.value == 11
                && err.category == BleErrorCategory::Gatt
                && err.platform_details.as_deref().and_then(|d| d.att_code) == Some(0x0e)
    ));
}

#[test]
fn dispatch_failure_clears_active_and_watchdog() {
    let mut state = connected_state(9, ClientId(17));
    state.links.get_mut(&9).unwrap().io.push_back(Io::Rssi {
        command: CommandId { value: 30 },
    });
    let dispatch = take_next_to_dispatch(&mut state, 9).unwrap();
    assert!(state.links[&9].watchdog.active().is_some());

    let mut events = Vec::new();
    on_dispatch_failed(
        &mut state,
        9,
        dispatch.command,
        bleng_backend_kit::event_error(BleErrorCategory::Backend, "refused"),
        &mut events,
    );
    assert!(state.links[&9].io.is_free());
    assert!(state.links[&9].watchdog.active().is_none());
    assert_eq!(events.len(), 1);
}

#[test]
fn subscribe_enable_rollback_and_disable_rejection_preserve_subscription_semantics() {
    let mut state = connected_state(9, ClientId(17));
    let char_id = GattCharacteristicId { value: 5 };
    let target = DescriptorTarget {
        characteristic_instance: 42,
        descriptor_index: 1,
    };

    // 1. Failed Enable rolls back local registration via NativeAction.
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .push_back(Io::Subscribe {
            command: CommandId { value: 40 },
            subscription: SubscriptionId { value: 1 },
            characteristic: char_id,
            target,
            mode: Some(NotificationMode::Notification),
            value: vec![0x01, 0x00],
        });
    let _ = take_next_to_dispatch(&mut state, 9).unwrap();
    let mut events = Vec::new();
    let actions = on_descriptor_write(&mut state, 9, target, 0x0e, &mut events);
    assert!(
        actions.contains(&NativeAction::SetCharacteristicNotification {
            client: ClientId(17),
            instance: 42,
            enable: false,
        })
    );
    assert!(!state.links[&9].subscriptions.contains_key(&char_id));

    // 2. Successful Enable records subscription and delivers notifications.
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .push_back(Io::Subscribe {
            command: CommandId { value: 41 },
            subscription: SubscriptionId { value: 2 },
            characteristic: char_id,
            target,
            mode: Some(NotificationMode::Indication),
            value: vec![0x02, 0x00],
        });
    let _ = take_next_to_dispatch(&mut state, 9).unwrap();
    events.clear();
    let _ = on_descriptor_write(&mut state, 9, target, GATT_SUCCESS, &mut events);
    assert!(state.links[&9].subscriptions.contains_key(&char_id));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::NotificationStateChanged {
            state: NotificationState::Enabled {
                actual_mode: Some(NotificationMode::Indication)
            },
            ..
        }
    )));

    events.clear();
    on_characteristic_changed(&mut state, 9, 42, vec![0xef], &mut events);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::NotificationReceived { value, .. }] if value == &[0xef]
    ));

    // 3. Peer rejects Disable: existing subscription stays intact and no local unregister is emitted!
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .push_back(Io::Subscribe {
            command: CommandId { value: 42 },
            subscription: SubscriptionId { value: 2 },
            characteristic: char_id,
            target,
            mode: None,
            value: vec![0x00, 0x00],
        });
    let _ = take_next_to_dispatch(&mut state, 9).unwrap();
    events.clear();
    let actions = on_descriptor_write(&mut state, 9, target, 0x0e, &mut events);
    assert!(
        !actions
            .iter()
            .any(|a| matches!(a, NativeAction::SetCharacteristicNotification { .. }))
    );
    assert!(state.links[&9].subscriptions.contains_key(&char_id));

    // 4. Successful Disable removes subscription and emits local unregister.
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .push_back(Io::Subscribe {
            command: CommandId { value: 43 },
            subscription: SubscriptionId { value: 2 },
            characteristic: char_id,
            target,
            mode: None,
            value: vec![0x00, 0x00],
        });
    let _ = take_next_to_dispatch(&mut state, 9).unwrap();
    events.clear();
    let actions = on_descriptor_write(&mut state, 9, target, GATT_SUCCESS, &mut events);
    assert!(
        actions.contains(&NativeAction::SetCharacteristicNotification {
            client: ClientId(17),
            instance: 42,
            enable: false,
        })
    );
    assert!(!state.links[&9].subscriptions.contains_key(&char_id));
}

#[test]
fn rssi_mtu_and_descriptor_read_callbacks_complete_operations() {
    let mut state = connected_state(9, ClientId(17));
    let target = DescriptorTarget {
        characteristic_instance: 10,
        descriptor_index: 0,
    };
    let link = state.links.get_mut(&9).unwrap();
    link.io.push_back(Io::Rssi {
        command: CommandId { value: 50 },
    });
    link.io.push_back(Io::Mtu {
        command: CommandId { value: 51 },
        request: 251,
    });
    link.io.push_back(Io::ReadDescriptor {
        command: CommandId { value: 52 },
        characteristic: GattCharacteristicId { value: 1 },
        descriptor: GattDescriptorId { value: 2 },
        target,
    });

    let _ = take_next_to_dispatch(&mut state, 9).unwrap();
    let mut events = Vec::new();
    let _ = on_rssi(&mut state, 9, -47, GATT_SUCCESS, &mut events);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BleEvent::RssiRead { rssi: -47, .. }))
    );

    let _ = take_next_to_dispatch(&mut state, 9).unwrap();
    events.clear();
    let _ = on_mtu(&mut state, 9, 251, GATT_SUCCESS, &mut events);
    assert_eq!(state.links[&9].mtu, 251);
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::MtuRead { info, .. } if info.mtu == Some(251) && info.maximum_write_with_response == Some(248)
    )));

    let _ = take_next_to_dispatch(&mut state, 9).unwrap();
    events.clear();
    let _ = on_descriptor_read(
        &mut state,
        9,
        target,
        GATT_SUCCESS,
        vec![0x01, 0x00],
        &mut events,
    );
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::DescriptorRead { value, .. } if value == &[0x01, 0x00]
    )));
}

#[test]
fn bond_lifecycle_and_cancellation_return_unwatch_action_outside_lock() {
    let mut state = connected_state(9, ClientId(17));
    let bond_cmd = CommandId { value: 60 };
    let _ = state.insert_pending_bond(
        "AA:BB:CC:DD:EE:FF".to_owned(),
        bond_cmd,
        9,
        BondRequestKind::Create,
    );

    let mut events = Vec::new();
    // Pending bond is NotCancellable.
    let (outcome, _) = cancel_queued(&mut state, bond_cmd, &mut events);
    assert_eq!(outcome, CancelOutcome::NotCancellable);

    // Intermediate Bonding state does not settle or unwatch.
    let actions = on_bond_state(&mut state, "aa:bb:cc:dd:ee:ff", BOND_BONDING, &mut events);
    assert!(actions.is_empty());
    assert!(state.pending_bonds.contains_key("AA:BB:CC:DD:EE:FF"));

    // Terminal Bonded settles and emits UnwatchBonds.
    events.clear();
    let actions = on_bond_state(&mut state, "aa:bb:cc:dd:ee:ff", BOND_BONDED, &mut events);
    assert_eq!(actions, vec![NativeAction::UnwatchBonds]);
    assert!(state.pending_bonds.is_empty());
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::BondStateChanged {
            state: BondState::Bonded,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: None } if *command_id == bond_cmd
    )));

    // Create ending in None fails with Connection error.
    let bond_cmd_2 = CommandId { value: 61 };
    let _ = state.insert_pending_bond(
        "AA:BB:CC:DD:EE:FF".to_owned(),
        bond_cmd_2,
        9,
        BondRequestKind::Create,
    );
    events.clear();
    let actions = on_bond_state(&mut state, "AA:BB:CC:DD:EE:FF", BOND_NONE, &mut events);
    assert_eq!(actions, vec![NativeAction::UnwatchBonds]);
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(err) }
            if *command_id == bond_cmd_2 && err.category == BleErrorCategory::Connection
    )));

    // Watchdog expiry on a stalled bond times out only the bond, unwatches, and keeps the link up.
    let bond_cmd_3 = CommandId { value: 62 };
    let token = state.insert_pending_bond(
        "AA:BB:CC:DD:EE:FF".to_owned(),
        bond_cmd_3,
        9,
        BondRequestKind::Create,
    );
    events.clear();
    let actions = expire_in_state(&mut state, 9, token, &mut events);
    assert_eq!(
        actions,
        vec![
            NativeAction::ClearPendingPin("AA:BB:CC:DD:EE:FF".to_owned()),
            NativeAction::UnwatchBonds,
        ]
    );
    assert!(state.pending_bonds.is_empty());
    assert!(state.links.contains_key(&9));
    assert!(matches!(
        &events[..],
        [BleEvent::CommandCompleted {
            command_id,
            error: Some(err),
        }] if *command_id == bond_cmd_3 && err.category == BleErrorCategory::Timeout
    ));
}

#[test]
fn remove_bond_survives_acl_disconnect_and_settles_on_bond_none() {
    // Android's `BluetoothDevice.removeBond()` disconnects the ACL link (HCI status 22,
    // HCI_ERR_CONN_CAUSE_LOCAL_HOST) *before* broadcasting `ACTION_BOND_STATE_CHANGED (BOND_NONE)`.
    let mut state = connected_state(9, ClientId(17));
    let remove_cmd = CommandId { value: 70 };
    let _ = state.insert_pending_bond(
        "AA:BB:CC:DD:EE:FF".to_owned(),
        remove_cmd,
        9,
        BondRequestKind::Remove,
    );

    let mut events = Vec::new();
    let actions = on_connection_state(&mut state, 9, 22, STATE_DISCONNECTED, &mut events);
    assert_eq!(actions, vec![NativeAction::ReleaseClient(ClientId(17))]);
    assert!(!state.links.contains_key(&9));
    assert!(
        state.pending_bonds.contains_key("AA:BB:CC:DD:EE:FF"),
        "RemoveBond must stay pending across the ACL disconnect it triggered"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, BleEvent::CommandCompleted { command_id, .. } if *command_id == remove_cmd)),
        "ACL disconnect must not fail RemoveBond before BOND_NONE arrives"
    );

    events.clear();
    let actions = on_bond_state(&mut state, "aa:bb:cc:dd:ee:ff", BOND_NONE, &mut events);
    assert_eq!(actions, vec![NativeAction::UnwatchBonds]);
    assert!(state.pending_bonds.is_empty());
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::BondStateChanged {
            command_id: Some(cid),
            connection_id,
            state: BondState::None,
        } if *cid == remove_cmd && *connection_id == bleng_core::ConnectionId { value: 9 }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted {
            command_id,
            error: None,
        } if *command_id == remove_cmd
    )));
}

#[test]
fn cancel_withdraws_queued_operation_and_reports_active_and_unknown() {
    let mut state = connected_state(9, ClientId(17));
    let active = CommandId { value: 2 };
    let queued = CommandId { value: 3 };
    let link = state.links.get_mut(&9).unwrap();
    link.io.set_active(Io::Rssi { command: active });
    link.io.push_back(Io::Read {
        command: queued,
        characteristic: GattCharacteristicId { value: 5 },
        instance: 21,
    });

    let mut events = Vec::new();
    let (outcome, actions) = cancel_queued(&mut state, active, &mut events);
    assert_eq!(outcome, CancelOutcome::NotCancellable);
    assert!(actions.is_empty());

    let (outcome, actions) = cancel_queued(&mut state, CommandId { value: 77 }, &mut events);
    assert_eq!(outcome, CancelOutcome::NotInFlight);
    assert!(actions.is_empty());

    let (outcome, actions) = cancel_queued(&mut state, queued, &mut events);
    assert_eq!(outcome, CancelOutcome::Requested);
    assert_eq!(actions, vec![NativeAction::DriveIo(9)]);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if *command_id == queued && err.category == BleErrorCategory::Cancelled
    ));
}

#[test]
fn on_scan_failed_retires_active_scan_idempotently() {
    let mut state = State::default();
    let scan_id = ScanSessionId { value: 5 };
    state.scans.start(scan_id, ScanOptions::default());

    let mut events = Vec::new();
    on_scan_failed(&mut state, 6, &mut events);
    assert_eq!(
        state.scans.stop_check(scan_id),
        StopScanCheck::AlreadyStopped
    );
    assert!(matches!(
        events.as_slice(),
        [BleEvent::ScanStopped {
            scan_id: id,
            result: ScanStopResult::Err { error },
        }] if *id == scan_id && error.category == BleErrorCategory::Backend
    ));
}

#[test]
fn a_subscription_mode_is_never_downgraded_and_allows_indication_with_notify() {
    let notifiable = CharacteristicProperties {
        notifiable: true,
        ..empty_properties()
    };
    assert_eq!(
        select_notification_mode(NotificationModeRequest::RequireIndication, notifiable),
        Err("characteristic does not advertise the Indicate property")
    );
    let both = CharacteristicProperties {
        notifiable: true,
        indicatable: true,
        ..empty_properties()
    };
    assert_eq!(
        select_notification_mode(NotificationModeRequest::PlatformDefault, both),
        Ok(NotificationMode::Notification)
    );
    assert_eq!(
        select_notification_mode(NotificationModeRequest::RequireIndication, both),
        Ok(NotificationMode::Indication)
    );
    assert_eq!(
        select_notification_mode(NotificationModeRequest::PlatformDefault, empty_properties()),
        Err("characteristic supports neither notification nor indication")
    );
}

#[test]
fn a_descriptor_is_addressed_through_its_characteristic_and_cccd_recognized() {
    let topology = Topology {
        services: vec![ServiceNode {
            id: GattServiceId { value: 1 },
            uuid: "fff00000-0000-4000-8000-000000000000".to_owned(),
            primary: true,
            characteristics: vec![CharacteristicNode {
                id: GattCharacteristicId { value: 7 },
                uuid: "fff20000-0000-4000-8000-000000000000".to_owned(),
                properties: empty_properties(),
                instance: 42,
                descriptors: vec![
                    DescriptorNode {
                        id: GattDescriptorId { value: 9 },
                        uuid: "00002901-0000-1000-8000-00805f9b34fb".to_owned(),
                    },
                    DescriptorNode {
                        id: GattDescriptorId { value: 10 },
                        uuid: "00002902-0000-1000-8000-00805f9b34fb".to_owned(),
                    },
                ],
            }],
        }],
    };
    let (instance, index, node) = topology
        .descriptor(
            GattCharacteristicId { value: 7 },
            GattDescriptorId { value: 10 },
        )
        .expect("the descriptor is discovered");
    assert_eq!(instance, 42);
    assert_eq!(index, 1);
    assert!(is_client_configuration(&node.uuid));
    assert!(
        topology
            .descriptor(
                GattCharacteristicId { value: 7 },
                GattDescriptorId { value: 11 },
            )
            .is_none()
    );
}

#[test]
fn active_resource_counts_zero_out_on_disposal() {
    let mut state = connected_state(9, ClientId(17));
    state.links.get_mut(&9).unwrap().io.push_back(Io::Rssi {
        command: CommandId { value: 1 },
    });
    let counts: std::collections::HashMap<_, _> =
        state.active_resource_counts().into_iter().collect();
    assert_eq!(counts["callbacks"], 1);
    assert_eq!(counts["connections"], 1);
    assert_eq!(counts["peripherals"], 1);
    assert_eq!(counts["pending_io"], 1);

    let _ = state.take_disposal();
    let counts: std::collections::HashMap<_, _> =
        state.active_resource_counts().into_iter().collect();
    assert_eq!(counts["callbacks"], 0);
    assert_eq!(counts["connections"], 0);
    assert_eq!(counts["peripherals"], 0);
    assert_eq!(counts["pending_io"], 0);
}

fn subscribed_state() -> State {
    let mut state = connected_state(9, ClientId(17));
    let link = state.links.get_mut(&9).unwrap();
    link.topology = Some(Topology {
        services: Vec::new(),
    });
    link.subscriptions.insert(
        GattCharacteristicId { value: 1 },
        crate::link::Subscription {
            id: SubscriptionId { value: 4 },
            instance: 10,
        },
    );
    state
}

#[test]
fn service_changed_retires_session_work_keeps_link_io_and_invalidates_once() {
    let mut state = subscribed_state();
    let read = CommandId { value: 70 };
    let rssi = CommandId { value: 71 };
    let write = CommandId { value: 72 };
    let link = state.links.get_mut(&9).unwrap();
    link.io.push_back(Io::Read {
        command: read,
        characteristic: GattCharacteristicId { value: 1 },
        instance: 10,
    });
    link.io.push_back(Io::Rssi { command: rssi });
    link.io.push_back(Io::Write {
        command: write,
        characteristic: GattCharacteristicId { value: 1 },
        instance: 10,
        value: vec![1],
        without_response: false,
    });
    let _ = take_next_to_dispatch(&mut state, 9).expect("the read is active");
    assert!(state.links[&9].watchdog.active().is_some());

    let mut events = Vec::new();
    let actions = on_service_changed(&mut state, 9, &mut events);

    // Terminals first, in lane order, then the invalidation itself; the RSSI read is link-level.
    assert!(
        matches!(
            events.as_slice(),
            [
                BleEvent::CommandCompleted { command_id: first, error: Some(a) },
                BleEvent::CommandCompleted { command_id: second, error: Some(b) },
                BleEvent::GattInvalidated { connection_id, gatt_session_id },
            ] if *first == read
                && *second == write
                && a.category == BleErrorCategory::Gatt
                && b.category == BleErrorCategory::Gatt
                && connection_id.value == 9
                && *gatt_session_id == GattSessionId { value: 3 }
        ),
        "{events:?}"
    );
    assert_eq!(
        actions,
        vec![NativeAction::SetCharacteristicNotification {
            client: ClientId(17),
            instance: 10,
            enable: false,
        }]
    );
    let link = &state.links[&9];
    assert_eq!(link.phase, LinkPhase::Connected, "the link stays up");
    assert_eq!(link.gatt_session, None);
    assert!(link.topology.is_none());
    assert!(link.subscriptions.is_empty());
    assert!(link.watchdog.active().is_none());
    assert!(link.orphan.is_some());
    assert!(link.orphan_watchdog.active().is_some());

    // The ended subscription delivers nothing more; the late read callback is absorbed by the
    // orphan fence without emitting events and then releases `DriveIo(9)` for queued link work.
    events.clear();
    on_characteristic_changed(&mut state, 9, 10, vec![0xee], &mut events);
    let late = on_characteristic_read(&mut state, 9, 10, GATT_SUCCESS, vec![1], &mut events);
    assert!(events.is_empty());
    assert_eq!(late, vec![NativeAction::DriveIo(9)]);
    assert!(state.links[&9].orphan.is_none());

    // Commands naming the dead session are refused.
    assert!(matches!(
        crate::backend::resolve_characteristic(
            &state,
            9,
            GattSessionId { value: 3 },
            GattCharacteristicId { value: 1 },
            "read characteristic",
        ),
        Err(bleng_core::CommandDispatchError::InvalidState { .. })
    ));

    // At most once per session.
    let actions = on_service_changed(&mut state, 9, &mut events);
    assert!(events.is_empty());
    assert_eq!(actions, vec![NativeAction::DriveIo(9)]);

    // The surviving link-level exchange still runs.
    let dispatch = take_next_to_dispatch(&mut state, 9).expect("the rssi read survives");
    assert_eq!(dispatch.command, rssi);
    assert_eq!(dispatch.call, IoNativeCall::Rssi);
}

#[test]
fn service_changed_keeps_an_active_link_exchange_and_its_watchdog() {
    let mut state = subscribed_state();
    let rssi = CommandId { value: 80 };
    let queued_read = CommandId { value: 81 };
    let link = state.links.get_mut(&9).unwrap();
    link.io.push_back(Io::Rssi { command: rssi });
    link.io.push_back(Io::Read {
        command: queued_read,
        characteristic: GattCharacteristicId { value: 1 },
        instance: 10,
    });
    let _ = take_next_to_dispatch(&mut state, 9).expect("the rssi read is active");

    let mut events = Vec::new();
    let _ = on_service_changed(&mut state, 9, &mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CommandCompleted { command_id, error: Some(_) } if *command_id == queued_read
    )));
    let link = &state.links[&9];
    assert!(
        link.watchdog.active().is_some(),
        "the RSSI deadline stays armed"
    );
    assert!(
        link.io
            .active()
            .is_some_and(|op| matches!(op, Io::Rssi { .. }))
    );

    events.clear();
    let _ = on_rssi(&mut state, 9, -40, GATT_SUCCESS, &mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CommandCompleted { command_id, error: None } if *command_id == rssi
    )));
}

#[test]
fn service_changed_retires_a_discovery_but_announces_no_uncommitted_session() {
    let mut state = connected_state(9, ClientId(17));
    let discovery = CommandId { value: 90 };
    let link = state.links.get_mut(&9).unwrap();
    link.gatt_session = None;
    link.pending_discovery = Some((discovery, GattSessionId { value: 5 }));
    let _ = state.arm_watchdog(9, WatchdogKind::Discovery);

    let mut events = Vec::new();
    let actions = on_service_changed(&mut state, 9, &mut events);
    assert!(actions.is_empty());
    assert!(
        matches!(
            events.as_slice(),
            [BleEvent::CommandCompleted { command_id, error: Some(error) }]
                if *command_id == discovery && error.category == BleErrorCategory::Gatt
        ),
        "{events:?}"
    );
    assert!(state.links[&9].watchdog.active().is_none());

    // The discovery's own late callback cannot commit the session afterwards, and releases DriveIo.
    events.clear();
    let late_actions = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], &mut events);
    assert_eq!(late_actions, vec![NativeAction::DriveIo(9)]);
    assert!(events.is_empty());
    assert_eq!(state.links[&9].gatt_session, None);
}

#[test]
fn service_changed_ignores_a_link_that_is_not_connected() {
    let mut state = subscribed_state();
    state.links.get_mut(&9).unwrap().phase = LinkPhase::Disconnecting {
        command: CommandId { value: 2 },
        pending_connect: false,
    };
    let mut events = Vec::new();
    assert!(on_service_changed(&mut state, 9, &mut events).is_empty());
    assert!(events.is_empty());
    assert_eq!(
        state.links[&9].gatt_session,
        Some(GattSessionId { value: 3 })
    );
}

#[test]
fn an_unsolicited_mtu_change_updates_the_cache_and_leaves_an_active_rssi_alone() {
    let mut state = connected_state(9, ClientId(17));
    let rssi = CommandId { value: 100 };
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .push_back(Io::Rssi { command: rssi });
    let _ = take_next_to_dispatch(&mut state, 9).unwrap();

    // A peer-initiated exchange lands while the RSSI read is in flight.
    let mut events = Vec::new();
    let actions = on_mtu(&mut state, 9, 247, GATT_SUCCESS, &mut events);
    assert!(actions.is_empty());
    assert!(events.is_empty());
    let link = &state.links[&9];
    assert_eq!(link.mtu, 247);
    assert!(
        link.io
            .active()
            .is_some_and(|op| matches!(op, Io::Rssi { .. }))
    );
    assert!(link.watchdog.active().is_some());

    // A failed report does not move the cache.
    let _ = on_mtu(&mut state, 9, 100, 0x85, &mut events);
    assert_eq!(state.links[&9].mtu, 247);
    assert!(events.is_empty());

    // The RSSI read still completes with its own callback.
    let _ = on_rssi(&mut state, 9, -55, GATT_SUCCESS, &mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CommandCompleted { command_id, error: None } if *command_id == rssi
    )));

    // With no exchange active at all, the report is still only a cache update.
    events.clear();
    let actions = on_mtu(&mut state, 9, 185, GATT_SUCCESS, &mut events);
    assert!(actions.is_empty() && events.is_empty());
    assert_eq!(state.links[&9].mtu, 185);
}

#[test]
fn a_failed_connect_call_also_settles_a_disconnect_that_raced_in() {
    let mut state = State::default();
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:04").unwrap();
    let connect = CommandId { value: 110 };
    let disconnect = CommandId { value: 111 };
    let mut link = Link::new(
        ClientId(30),
        peripheral,
        connect,
        "AA:BB:CC:DD:EE:04".to_owned(),
    );
    link.phase = LinkPhase::Disconnecting {
        command: disconnect,
        pending_connect: true,
    };
    state.insert_link(4, link);
    let error = bleng_backend_kit::event_error(BleErrorCategory::Backend, "connectGatt refused");

    let mut events = Vec::new();
    on_connect_dispatch_failed(&mut state, 4, connect, &error, &mut events);
    assert!(!state.links.contains_key(&4));
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CommandCompleted { command_id, error: Some(_) } if *command_id == connect
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::ConnectionStateChanged {
            command_id: Some(command),
            result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected },
            ..
        } if *command == disconnect
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CommandCompleted { command_id, error: None } if *command_id == disconnect
    )));

    // Without a racing disconnect only the connect settles.
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:05").unwrap();
    state.insert_link(
        5,
        Link::new(
            ClientId(31),
            peripheral,
            CommandId { value: 112 },
            "AA:BB:CC:DD:EE:05".to_owned(),
        ),
    );
    events.clear();
    on_connect_dispatch_failed(&mut state, 5, CommandId { value: 112 }, &error, &mut events);
    let terminals = events
        .iter()
        .filter(|event| matches!(event, BleEvent::CommandCompleted { .. }))
        .count();
    assert_eq!(terminals, 1, "{events:?}");
}

fn start_command(scan: u64) -> bleng_core::StartScanCommand {
    bleng_core::StartScanCommand {
        command_id: CommandId { value: 1000 + scan },
        scan_session_id: ScanSessionId { value: scan },
        options: ScanOptions::default(),
    }
}

#[test]
fn the_scan_throttle_admits_five_starts_per_window_and_names_itself_on_the_sixth() {
    let origin = std::time::Instant::now();
    let mut throttle = ScanThrottle::default();
    for second in 0..SCAN_STARTS_PER_WINDOW as u64 {
        let now = origin + std::time::Duration::from_secs(second);
        assert!(throttle.admit(now).is_ok());
        throttle.record(now);
    }
    let sixth = origin + std::time::Duration::from_secs(10);
    assert_eq!(
        throttle.admit(sixth),
        Err(SCAN_START_WINDOW - std::time::Duration::from_secs(10))
    );
    // Once the oldest start leaves the window, one more is admitted.
    assert!(throttle.admit(origin + SCAN_START_WINDOW).is_ok());

    // Through the start path: the sixth start inside the window is a typed refusal.
    let mut state = State::default();
    state.initialized = true;
    for scan in 1..=SCAN_STARTS_PER_WINDOW as u64 {
        let command = start_command(scan);
        let now = origin + std::time::Duration::from_secs(scan);
        begin_start(&mut state, &command, now).unwrap();
        let mut events = Vec::new();
        assert!(!finish_start(
            &mut state,
            command.command_id,
            command.scan_session_id,
            Ok(()),
            now,
            &mut events,
        ));
        state.scans.finish_stop(command.scan_session_id);
    }
    let refused = begin_start(
        &mut state,
        &start_command(9),
        origin + std::time::Duration::from_secs(6),
    );
    assert!(
        matches!(
            &refused,
            Err(bleng_core::CommandDispatchError::ResourceExhausted { detail })
                if detail.contains("throttle")
        ),
        "{refused:?}"
    );
    assert!(
        !state.scans.is_active(),
        "a refused start registers nothing"
    );
}

#[test]
fn a_scan_start_settles_started_failed_and_orphaned() {
    let now = std::time::Instant::now();
    let mut state = State::default();
    state.initialized = true;

    // Accepted: started, then completed.
    let command = start_command(1);
    begin_start(&mut state, &command, now).unwrap();
    let mut events = Vec::new();
    assert!(!finish_start(
        &mut state,
        command.command_id,
        command.scan_session_id,
        Ok(()),
        now,
        &mut events,
    ));
    assert!(matches!(
        events.as_slice(),
        [
            BleEvent::ScanStarted { .. },
            BleEvent::CommandCompleted { error: None, .. }
        ]
    ));
    assert!(state.scans.is_active());
    state.scans.finish_stop(command.scan_session_id);

    // `onScanFailed` inside the start's window is the start's terminal, not a `ScanStopped`.
    let command = start_command(2);
    begin_start(&mut state, &command, now).unwrap();
    events.clear();
    on_scan_failed(&mut state, 2, &mut events);
    assert!(events.is_empty());
    assert!(!finish_start(
        &mut state,
        command.command_id,
        command.scan_session_id,
        Ok(()),
        now,
        &mut events,
    ));
    assert!(
        matches!(
            events.as_slice(),
            [BleEvent::CommandCompleted { command_id, error: Some(error) }]
                if *command_id == command.command_id
                    && error.message.contains("SCAN_FAILED_APPLICATION_REGISTRATION_FAILED")
        ),
        "{events:?}"
    );
    assert!(!state.scans.is_active());
    assert!(state.scan_start.is_none());

    // The framework call itself failed.
    let command = start_command(3);
    begin_start(&mut state, &command, now).unwrap();
    events.clear();
    let refused = bleng_backend_kit::event_error(BleErrorCategory::Backend, "no scanner");
    assert!(!finish_start(
        &mut state,
        command.command_id,
        command.scan_session_id,
        Err(refused),
        now,
        &mut events,
    ));
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { error: Some(_), .. }]
    ));
    assert!(!state.scans.is_active());

    // The session vanished while the framework started the scan: the platform scan is orphaned.
    let command = start_command(4);
    begin_start(&mut state, &command, now).unwrap();
    let _ = state.scans.take_active();
    events.clear();
    assert!(finish_start(
        &mut state,
        command.command_id,
        command.scan_session_id,
        Ok(()),
        now,
        &mut events,
    ));
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { error: Some(error), .. }]
            if error.category == BleErrorCategory::OperationAborted
    ));

    // Disposed meanwhile: nothing to report, but a running platform scan must still stop.
    let command = start_command(5);
    begin_start(&mut state, &command, now).unwrap();
    let _ = state.take_disposal();
    events.clear();
    assert!(finish_start(
        &mut state,
        command.command_id,
        command.scan_session_id,
        Ok(()),
        now,
        &mut events,
    ));
    assert!(events.is_empty());
}

#[test]
fn the_bond_receiver_is_wanted_exactly_while_a_request_is_pending() {
    let mut state = connected_state(9, ClientId(17));
    assert!(!crate::bond::wants_bond_watch(&state));
    let _ = state.insert_pending_bond(
        "AA:BB:CC:DD:EE:FF".to_owned(),
        CommandId { value: 1 },
        9,
        BondRequestKind::Create,
    );
    assert!(crate::bond::wants_bond_watch(&state));
    let _ = state.take_disposal();
    assert!(!crate::bond::wants_bond_watch(&state));
}

#[test]
fn gatt_cache_refresh_drops_committed_session_and_emits_invalidation() {
    let mut state = subscribed_state();
    let mut events = Vec::new();
    let actions = crate::link::on_gatt_cache_refreshed(&mut state, 9, &mut events);

    assert!(
        matches!(
            events.as_slice(),
            [BleEvent::GattInvalidated {
                connection_id,
                gatt_session_id,
            }] if connection_id.value == 9 && *gatt_session_id == GattSessionId { value: 3 }
        ),
        "{events:?}"
    );
    assert_eq!(
        actions,
        vec![NativeAction::SetCharacteristicNotification {
            client: ClientId(17),
            instance: 10,
            enable: false,
        }]
    );
    let link = &state.links[&9];
    assert_eq!(link.gatt_session, None);
    assert!(link.topology.is_none());
    assert!(link.subscriptions.is_empty());
}

#[test]
fn adapter_watch_follows_initializing_initialized_and_disposal_lifecycle() {
    let mut state = State::default();
    assert!(!crate::backend::wants_adapter_watch(&state));
    state.initializing = true;
    assert!(crate::backend::wants_adapter_watch(&state));
    state.initializing = false;
    state.initialized = true;
    assert!(crate::backend::wants_adapter_watch(&state));
    let _ = state.take_disposal();
    assert!(!crate::backend::wants_adapter_watch(&state));
}

#[test]
fn pending_pin_is_cleared_on_disconnect_and_single_bond_expiry_even_with_other_bonds_active() {
    let mut state = connected_state(9, ClientId(17));
    let peer2 = state.peripheral_id("11:22:33:44:55:66").unwrap();
    let mut link2 = Link::new(
        ClientId(18),
        peer2,
        CommandId { value: 2 },
        "11:22:33:44:55:66".to_owned(),
    );
    link2.phase = LinkPhase::Connected;
    link2.connect_command = None;
    state.insert_link(10, link2);

    let token1 = state.insert_pending_bond(
        "AA:BB:CC:DD:EE:FF".to_owned(),
        CommandId { value: 70 },
        9,
        BondRequestKind::Create,
    );
    let _token2 = state.insert_pending_bond(
        "11:22:33:44:55:66".to_owned(),
        CommandId { value: 71 },
        10,
        BondRequestKind::Create,
    );

    // Bond 1 expires while bond 2 is still pending: clear PIN 1 without unwatching bonds.
    let mut events = Vec::new();
    let actions = expire_in_state(&mut state, 9, token1, &mut events);
    assert_eq!(
        actions,
        vec![NativeAction::ClearPendingPin(
            "AA:BB:CC:DD:EE:FF".to_owned()
        )]
    );

    // Link 2 disconnects while bond 2 is pending: clears PIN 2, unwatches bonds, releases client.
    events.clear();
    let actions = on_connection_state(
        &mut state,
        10,
        GATT_SUCCESS,
        STATE_DISCONNECTED,
        &mut events,
    );
    assert!(actions.contains(&NativeAction::ClearPendingPin(
        "11:22:33:44:55:66".to_owned()
    )));
    assert!(actions.contains(&NativeAction::UnwatchBonds));
    assert!(actions.contains(&NativeAction::ReleaseClient(ClientId(18))));
}

#[test]
fn orphan_discovery_fences_io_lane_until_callback_or_watchdog_clears_it() {
    let mut state = connected_state(9, ClientId(17));
    let discovery_cmd = CommandId { value: 120 };
    let rssi_cmd = CommandId { value: 121 };
    let link = state.links.get_mut(&9).unwrap();
    link.pending_discovery = Some((discovery_cmd, GattSessionId { value: 8 }));
    link.io.push_back(Io::Rssi { command: rssi_cmd });

    // Service Changed retires discovery into `orphan_discovery` and fences the lane.
    let mut events = Vec::new();
    let actions = on_service_changed(&mut state, 9, &mut events);
    assert!(
        !actions.contains(&NativeAction::DriveIo(9)),
        "must not drive I/O while orphan_discovery fences the link: {actions:?}"
    );
    assert!(state.links[&9].orphan_discovery);
    assert!(!state.links[&9].is_free());
    assert!(take_next_to_dispatch(&mut state, 9).is_none());

    // Absorbing the stale `onServicesDiscovered` lifts the fence and triggers `DriveIo(9)`.
    events.clear();
    let actions = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], &mut events);
    assert_eq!(actions, vec![NativeAction::DriveIo(9)]);
    assert!(!state.links[&9].orphan_discovery);
    assert!(state.links[&9].is_free());
    let next = take_next_to_dispatch(&mut state, 9).expect("queued RSSI resumes");
    assert_eq!(next.command, rssi_cmd);
}

#[test]
fn adapter_power_off_during_pending_scan_start_aborts_without_premature_scan_stopped() {
    let now = std::time::Instant::now();
    let mut state = State::default();
    state.initialized = true;
    let command = start_command(21);
    begin_start(&mut state, &command, now).unwrap();

    let off = bleng_core::AdapterSnapshot {
        state: bleng_core::AdapterState::PoweredOff,
        scan_authorization: bleng_core::AuthorizationState::Authorized,
        connection_authorization: bleng_core::AuthorizationState::Authorized,
        name: None,
    };
    let mut events = Vec::new();
    let (_, actions) =
        crate::backend::adopt_adapter_with_actions(&mut state, &mut events, Some(off));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BleEvent::ScanStopped { .. })),
        "must not emit ScanStopped before ScanStarted: {events:?}"
    );
    assert!(!actions.contains(&NativeAction::StopScan));
    assert!(!state.scans.is_active());

    // When `startScan()` returns Ok, `finish_start` settles with AdapterUnavailable and requests
    // stopping the orphaned platform scan.
    events.clear();
    let orphaned = finish_start(
        &mut state,
        command.command_id,
        command.scan_session_id,
        Ok(()),
        now,
        &mut events,
    );
    assert!(orphaned);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if *command_id == command.command_id
                && err.category == BleErrorCategory::AdapterUnavailable
    ));
}

#[test]
fn adapter_power_off_settles_both_connect_and_disconnect_when_disconnecting_pending_connect() {
    let mut state = State::default();
    state.initialized = true;
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:09").unwrap();
    let connect_cmd = CommandId { value: 130 };
    let disconnect_cmd = CommandId { value: 131 };
    let mut link = Link::new(
        ClientId(50),
        peripheral,
        connect_cmd,
        "AA:BB:CC:DD:EE:09".to_owned(),
    );
    link.phase = LinkPhase::Disconnecting {
        command: disconnect_cmd,
        pending_connect: true,
    };
    state.insert_link(15, link);

    let off = bleng_core::AdapterSnapshot {
        state: bleng_core::AdapterState::PoweredOff,
        scan_authorization: bleng_core::AuthorizationState::Authorized,
        connection_authorization: bleng_core::AuthorizationState::Authorized,
        name: None,
    };
    let mut events = Vec::new();
    let (_, actions) =
        crate::backend::adopt_adapter_with_actions(&mut state, &mut events, Some(off));
    assert!(actions.contains(&NativeAction::ReleaseClient(ClientId(50))));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: Some(_) } if *command_id == connect_cmd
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
