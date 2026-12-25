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
    Io, IoNativeCall, NativeAction, NotificationTicket, cancel_queued, on_characteristic_changed,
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

pub(crate) fn connected_state(connection: u64, client: ClientId) -> State {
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
    state.links.get_mut(&9).unwrap().pending_discovery = Some(
        crate::link::PendingDiscovery::dispatched(CommandId { value: 7 }, new_session),
    );
    let mut events = Vec::new();
    let _ = on_services_discovered(&mut state, 9, 133, &[], false, &mut events);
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
    state.links.get_mut(&9).unwrap().pending_discovery = Some(
        crate::link::PendingDiscovery::dispatched(CommandId { value: 8 }, new_session),
    );
    let _ = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[], false, &mut events);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if command_id.value == 8 && err.category == BleErrorCategory::Internal
    ));
    assert_eq!(state.links[&9].gatt_session, Some(old_session));

    // Invalidated discovery racing Service Changed / refreshGatt reports Gatt error, not Internal.
    events.clear();
    state.links.get_mut(&9).unwrap().pending_discovery = Some(
        crate::link::PendingDiscovery::dispatched(CommandId { value: 88 }, new_session),
    );
    let _ = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[], true, &mut events);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if command_id.value == 88 && err.category == BleErrorCategory::Gatt
    ));
    assert_eq!(state.links[&9].gatt_session, Some(old_session));

    // Valid empty table commits new_session and clears stale subscriptions.
    events.clear();
    state.links.get_mut(&9).unwrap().pending_discovery = Some(
        crate::link::PendingDiscovery::dispatched(CommandId { value: 9 }, new_session),
    );
    let _ = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], false, &mut events);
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
    let _ = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], false, &mut events);
    assert!(events.is_empty());
}

#[test]
fn rediscovery_rejects_ambiguous_native_instances_but_allows_repeated_uuids() {
    let mut state = connected_state(9, ClientId(17));
    let mut events = Vec::new();
    let discover = |state: &mut State, session: u64, second: i32, events: &mut Vec<BleEvent>| {
        let id = CommandId { value: session };
        state.links.get_mut(&9).unwrap().pending_discovery = Some(
            crate::link::PendingDiscovery::dispatched(id, GattSessionId { value: session }),
        );
        assert_eq!(
            cancel_queued(state, id, events).0,
            CancelOutcome::NotCancellable
        );
        let mut blob = b"\x00\x01\x01\x041800\x00\x02".to_vec();
        for instance in [10_i32, second] {
            blob.extend(b"\x042a00\x00\x02");
            blob.extend(instance.to_be_bytes());
            blob.extend([0, 0]);
        }
        on_services_discovered(state, 9, GATT_SUCCESS, &blob, false, events);
    };
    discover(&mut state, 4, 11, &mut events);
    let old = &state.links[&9].topology.as_ref().unwrap().services[0].characteristics;
    let attribute = old[1].id;
    assert_ne!(old[0].id, attribute);
    events.clear();
    discover(&mut state, 5, 10, &mut events);
    assert!(
        matches!(events.as_slice(), [BleEvent::CommandCompleted { command_id, error: Some(_) }] if command_id.value == 5),
        "{events:?}"
    );
    let old_session = GattSessionId { value: 4 };
    assert_eq!(
        crate::backend::resolve_characteristic(&state, 9, old_session, attribute, "read")
            .unwrap()
            .0,
        11
    );
    events.clear();
    discover(&mut state, 6, 12, &mut events);
    assert_eq!(
        state.links[&9].gatt_session,
        Some(GattSessionId { value: 6 })
    );
    assert!(
        crate::backend::resolve_characteristic(&state, 9, old_session, attribute, "read").is_err()
    );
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
fn disconnecting_link_reissues_disconnect_on_connect_race_and_settles_on_disconnected() {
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
    link.connect_command = None;
    link.phase = LinkPhase::Disconnecting {
        command: disconnect_cmd,
    };
    state.insert_link(2, link);

    let mut events = Vec::new();
    // Disconnect command itself is not cancellable.
    let (outcome, _) = cancel_queued(&mut state, disconnect_cmd, &mut events);
    assert_eq!(outcome, CancelOutcome::NotCancellable);

    // If STATE_CONNECTED races in while disconnecting, we emit DisconnectGatt.
    let actions = on_connection_state(&mut state, 2, GATT_SUCCESS, STATE_CONNECTED, &mut events);
    assert_eq!(actions, vec![NativeAction::DisconnectGatt(ClientId(5))]);

    // When STATE_DISCONNECTED arrives, disconnect settles Ok and client is released.
    let actions = on_connection_state(&mut state, 2, GATT_SUCCESS, STATE_DISCONNECTED, &mut events);
    assert_eq!(actions, vec![NativeAction::ReleaseClient(ClientId(5))]);
    assert!(!state.links.contains_key(&2));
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
    link.connect_command = None;
    link.phase = LinkPhase::Disconnecting {
        command: disconnect_cmd,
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
            if *command_id == disconnect_cmd && err.category == BleErrorCategory::Timeout
    )));
}

#[test]
fn out_of_lock_io_dispatch_and_callbacks_drive_queue_in_order() {
    let mut state = connected_state(9, ClientId(17));
    let char_id = GattCharacteristicId { value: 5 };
    let link = state.links.get_mut(&9).unwrap();
    link.io
        .try_push_back(Io::Read {
            command: CommandId { value: 10 },
            characteristic: char_id,
            instance: 21,
        })
        .unwrap();
    link.io
        .try_push_back(Io::Write {
            command: CommandId { value: 11 },
            characteristic: char_id,
            instance: 21,
            value: vec![0xab],
            without_response: false,
        })
        .unwrap();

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
        b"sample".to_vec(),
        &mut events,
    );
    assert_eq!(actions, vec![NativeAction::DriveIo(9)]);
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CharacteristicRead { command_id, value, .. }
            if command_id.value == 10 && value == b"sample"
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
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .try_push_back(Io::Rssi {
            command: CommandId { value: 30 },
        })
        .unwrap();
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

fn queue_subscription(state: &mut State, command: u64, enable: bool) -> DescriptorTarget {
    let target = DescriptorTarget {
        characteristic_instance: 10,
        descriptor_index: 0,
    };
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .try_push_back(Io::Subscribe {
            command: CommandId { value: command },
            subscription: SubscriptionId {
                value: if enable { command } else { 4 },
            },
            characteristic: GattCharacteristicId { value: 1 },
            target,
            mode: enable.then_some(NotificationMode::Notification),
            value: vec![u8::from(enable), 0],
        })
        .unwrap();
    target
}

fn submit_subscription(state: &mut State) {
    let ticket = take_next_to_dispatch(state, 9)
        .unwrap()
        .notification
        .unwrap();
    assert_eq!(ticket.finish_submission(state), None);
}

fn cleanup_ticket(actions: &[NativeAction], instance: i32) -> NotificationTicket {
    let Some(NativeAction::ClearNotification(ticket)) = actions.first() else {
        panic!("missing cleanup in {actions:?}")
    };
    assert_eq!(ticket.client, ClientId(17));
    assert_eq!(ticket.instance, instance);
    *ticket
}

fn assert_cleanup_fences_reenable(enable: bool, status: i32) {
    let mut state = if enable {
        connected_state(9, ClientId(17))
    } else {
        subscribed_state()
    };
    let target = queue_subscription(&mut state, 40, enable);
    submit_subscription(&mut state);
    let actions = on_descriptor_write(&mut state, 9, target, status, &mut Vec::new());
    let ticket = cleanup_ticket(&actions, 10);

    // The callback has published its terminal, but its local unregister hasn't run yet.
    queue_subscription(&mut state, 41, true);
    let early = take_next_to_dispatch(&mut state, 9);
    assert!(early.is_none(), "{early:?} overtook {actions:?}");
    assert!(ticket.claim_cleanup(&mut state));
    assert!(take_next_to_dispatch(&mut state, 9).is_none());
    assert!(!ticket.claim_cleanup(&mut state));
    assert_eq!(ticket.finish_cleanup(&mut state), Some(9));
    let next = take_next_to_dispatch(&mut state, 9).unwrap();
    assert_eq!(next.command.value, 41);
    assert!(matches!(
        next.call,
        IoNativeCall::Subscribe { enable: true, .. }
    ));
    assert!(!ticket.claim_cleanup(&mut state));
    assert_eq!(ticket.finish_cleanup(&mut state), None);
    assert!(state.links[&9].watchdog.active().is_some());
}

#[test]
fn disable_cleanup_fences_reenable() {
    assert_cleanup_fences_reenable(false, GATT_SUCCESS);
}

#[test]
fn failed_enable_cleanup_fences_reenable() {
    assert_cleanup_fences_reenable(true, 0x0e);
}

#[test]
fn invalidation_during_enable_defers_cleanup_past_submit_and_orphan_callback() {
    let mut state = connected_state(9, ClientId(17));
    let target = queue_subscription(&mut state, 40, true);
    let dispatch = take_next_to_dispatch(&mut state, 9).unwrap();
    let mut events = Vec::new();
    let actions = on_service_changed(&mut state, 9, &mut events);
    assert!(
        actions.is_empty(),
        "must not unregister before the enable returns"
    );
    assert!(state.links[&9].orphans.watchdog_active().is_some());
    events.clear();
    on_descriptor_write(&mut state, 9, target, GATT_SUCCESS, &mut events);
    assert!(state.links[&9].orphans.watchdog_active().is_none());
    assert!(events.is_empty());
    assert!(!state.links[&9].notification_work.is_empty());
    let ticket = dispatch
        .notification
        .unwrap()
        .finish_submission(&mut state)
        .unwrap();
    assert!(ticket.claim_cleanup(&mut state));
    assert!(!state.links[&9].is_free());
    assert_eq!(ticket.finish_cleanup(&mut state), Some(9));
    assert!(state.links[&9].is_free());
    assert!(state.links[&9].notification_work.is_empty());
}

#[test]
fn synchronous_enable_failure_shares_one_cleanup_with_invalidation() {
    for invalidate in [false, true] {
        let mut state = connected_state(9, ClientId(17));
        queue_subscription(&mut state, 40, true);
        let dispatch = take_next_to_dispatch(&mut state, 9).unwrap();
        let ticket = dispatch.notification.unwrap();
        let mut events = Vec::new();
        if invalidate {
            assert!(on_service_changed(&mut state, 9, &mut events).is_empty());
        }
        ticket.rollback_enable(&mut state);
        on_dispatch_failed(
            &mut state,
            9,
            dispatch.command,
            bleng_backend_kit::event_error(BleErrorCategory::Backend, "CCCD write rejected"),
            &mut events,
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, BleEvent::CommandCompleted { .. }))
                .count(),
            1
        );
        assert_eq!(ticket.finish_submission(&mut state), Some(ticket));
        assert!(state.links[&9].orphans.watchdog_active().is_none());
        assert!(state.links[&9].watchdog.active().is_none());
        assert!(!state.links[&9].is_free());
        assert!(ticket.claim_cleanup(&mut state));
        assert_eq!(ticket.finish_cleanup(&mut state), Some(9));
        assert!(!ticket.claim_cleanup(&mut state));
        assert!(state.links[&9].is_free());
    }
}

#[test]
fn delayed_cleanup_cannot_claim_a_later_generation_or_replacement_client() {
    let mut state = connected_state(9, ClientId(17));
    let failed_enable = |state: &mut State, command| {
        let target = queue_subscription(state, command, true);
        submit_subscription(state);
        let actions = on_descriptor_write(state, 9, target, 0x0e, &mut Vec::new());
        let NativeAction::ClearNotification(ticket) = actions[0] else {
            panic!("{actions:?}")
        };
        assert_eq!(ticket.client, state.links[&9].client);
        assert_eq!(ticket.instance, 10);
        ticket
    };
    let old = failed_enable(&mut state, 40);
    assert!(old.claim_cleanup(&mut state));
    assert_eq!(old.finish_cleanup(&mut state), Some(9));
    let current = failed_enable(&mut state, 41);
    assert_ne!(current.generation, old.generation);
    assert!(!old.claim_cleanup(&mut state));
    assert!(current.claim_cleanup(&mut state));
    assert_eq!(old.finish_cleanup(&mut state), None);
    assert!(!state.links[&9].is_free());
    let mut events = Vec::new();
    assert_eq!(
        expire_in_state(&mut state, 9, current.generation, &mut events),
        [NativeAction::ReleaseClient(ClientId(17))]
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BleEvent::CommandCompleted { .. }))
    );
    let mut replacement = connected_state(9, ClientId(18));
    let fresh = failed_enable(&mut replacement, 42);
    assert_eq!(old.generation, fresh.generation);
    assert!(!old.claim_cleanup(&mut replacement));
    assert!(fresh.claim_cleanup(&mut replacement));
    assert_eq!(old.finish_cleanup(&mut replacement), None);
    assert_eq!(fresh.finish_cleanup(&mut replacement), Some(9));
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
        .try_push_back(Io::Subscribe {
            command: CommandId { value: 40 },
            subscription: SubscriptionId { value: 1 },
            characteristic: char_id,
            target,
            mode: Some(NotificationMode::Notification),
            value: vec![0x01, 0x00],
        })
        .unwrap();
    submit_subscription(&mut state);
    let mut events = Vec::new();
    let actions = on_descriptor_write(&mut state, 9, target, 0x0e, &mut events);
    let cleanup = cleanup_ticket(&actions, 42);
    assert!(cleanup.claim_cleanup(&mut state));
    assert_eq!(cleanup.finish_cleanup(&mut state), Some(9));
    assert!(!state.links[&9].subscriptions.contains_key(&char_id));

    // 2. Successful Enable records subscription and delivers notifications.
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .try_push_back(Io::Subscribe {
            command: CommandId { value: 41 },
            subscription: SubscriptionId { value: 2 },
            characteristic: char_id,
            target,
            mode: Some(NotificationMode::Indication),
            value: vec![0x02, 0x00],
        })
        .unwrap();
    submit_subscription(&mut state);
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
        .try_push_back(Io::Subscribe {
            command: CommandId { value: 42 },
            subscription: SubscriptionId { value: 2 },
            characteristic: char_id,
            target,
            mode: None,
            value: vec![0x00, 0x00],
        })
        .unwrap();
    submit_subscription(&mut state);
    events.clear();
    let actions = on_descriptor_write(&mut state, 9, target, 0x0e, &mut events);
    assert!(
        !actions
            .iter()
            .any(|a| matches!(a, NativeAction::ClearNotification(_)))
    );
    assert!(state.links[&9].subscriptions.contains_key(&char_id));

    // 4. Successful Disable removes subscription and emits local unregister.
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .try_push_back(Io::Subscribe {
            command: CommandId { value: 43 },
            subscription: SubscriptionId { value: 2 },
            characteristic: char_id,
            target,
            mode: None,
            value: vec![0x00, 0x00],
        })
        .unwrap();
    submit_subscription(&mut state);
    events.clear();
    let actions = on_descriptor_write(&mut state, 9, target, GATT_SUCCESS, &mut events);
    cleanup_ticket(&actions, 42);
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
    link.io
        .try_push_back(Io::Rssi {
            command: CommandId { value: 50 },
        })
        .unwrap();
    link.io
        .try_push_back(Io::Mtu {
            command: CommandId { value: 51 },
            request: 251,
        })
        .unwrap();
    link.io
        .try_push_back(Io::ReadDescriptor {
            command: CommandId { value: 52 },
            characteristic: GattCharacteristicId { value: 1 },
            descriptor: GattDescriptorId { value: 2 },
            target,
        })
        .unwrap();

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

    // Terminal Bonded settles, clears the staged PIN token, and emits UnwatchBonds.
    let pin_token_1 = state.pending_bonds["AA:BB:CC:DD:EE:FF"].pin_token;
    events.clear();
    let actions = on_bond_state(&mut state, "aa:bb:cc:dd:ee:ff", BOND_BONDED, &mut events);
    assert_eq!(
        actions,
        vec![
            NativeAction::ClearPendingPin {
                address: "AA:BB:CC:DD:EE:FF".to_owned(),
                token: pin_token_1,
            },
            NativeAction::UnwatchBonds,
        ]
    );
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
    let pin_token_2 = state.pending_bonds["AA:BB:CC:DD:EE:FF"].pin_token;
    events.clear();
    let actions = on_bond_state(&mut state, "AA:BB:CC:DD:EE:FF", BOND_NONE, &mut events);
    assert_eq!(
        actions,
        vec![
            NativeAction::ClearPendingPin {
                address: "AA:BB:CC:DD:EE:FF".to_owned(),
                token: pin_token_2,
            },
            NativeAction::UnwatchBonds,
        ]
    );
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
    let pin_token = state.pending_bonds["AA:BB:CC:DD:EE:FF"].pin_token;
    events.clear();
    let actions = expire_in_state(&mut state, 9, token, &mut events);
    assert_eq!(
        actions,
        vec![
            NativeAction::ClearPendingPin {
                address: "AA:BB:CC:DD:EE:FF".to_owned(),
                token: pin_token,
            },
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

    let token = state.pending_bonds["AA:BB:CC:DD:EE:FF"].pin_token;
    events.clear();
    let actions = on_bond_state(&mut state, "aa:bb:cc:dd:ee:ff", BOND_NONE, &mut events);
    assert_eq!(
        actions,
        vec![
            NativeAction::ClearPendingPin {
                address: "AA:BB:CC:DD:EE:FF".to_owned(),
                token,
            },
            NativeAction::UnwatchBonds,
        ]
    );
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
    link.io
        .try_push_back(Io::Read {
            command: queued,
            characteristic: GattCharacteristicId { value: 5 },
            instance: 21,
        })
        .unwrap();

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
    state.scan_client = Some(ClientId(17));

    let mut events = Vec::new();
    on_scan_failed(&mut state, ClientId(17), 6, &mut events);
    on_scan_failed(&mut state, ClientId(17), 6, &mut events);
    assert!(state.scan_client.is_none());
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
    state
        .links
        .get_mut(&9)
        .unwrap()
        .io
        .try_push_back(Io::Rssi {
            command: CommandId { value: 1 },
        })
        .unwrap();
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
    state.value_callbacks = bleng_core::ValueCallbackMode::IndependentSnapshots; // API 33+
    let read = CommandId { value: 70 };
    let rssi = CommandId { value: 71 };
    let write = CommandId { value: 72 };
    let link = state.links.get_mut(&9).unwrap();
    link.io
        .try_push_back(Io::Read {
            command: read,
            characteristic: GattCharacteristicId { value: 1 },
            instance: 10,
        })
        .unwrap();
    link.io.try_push_back(Io::Rssi { command: rssi }).unwrap();
    link.io
        .try_push_back(Io::Write {
            command: write,
            characteristic: GattCharacteristicId { value: 1 },
            instance: 10,
            value: vec![1],
            without_response: false,
        })
        .unwrap();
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
    assert_eq!(actions.len(), 1);
    let cleanup = cleanup_ticket(&actions, 10);
    let link = &state.links[&9];
    assert_eq!(link.phase, LinkPhase::Connected, "the link stays up");
    assert_eq!(link.gatt_session, None);
    assert!(link.topology.is_none());
    assert!(link.subscriptions.is_empty());
    assert!(link.watchdog.active().is_none());
    assert!(link.orphans.has_io());
    assert!(link.orphans.watchdog_active().is_some());

    // The ended subscription delivers nothing more; the late read callback is absorbed by the
    // orphan fence without emitting events and then releases `DriveIo(9)` for queued link work.
    events.clear();
    on_characteristic_changed(&mut state, 9, 10, vec![0xee], &mut events);
    assert!(events.is_empty());
    assert!(state.links[&9].orphans.has_io());
    let late = on_characteristic_read(&mut state, 9, 10, GATT_SUCCESS, vec![1], &mut events);
    assert!(events.is_empty());
    assert_eq!(late, vec![NativeAction::DriveIo(9)]);
    assert!(!state.links[&9].orphans.has_io());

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

    // The orphan callback alone cannot release a delayed local unregister.
    assert!(take_next_to_dispatch(&mut state, 9).is_none());
    assert!(cleanup.claim_cleanup(&mut state));
    assert_eq!(cleanup.finish_cleanup(&mut state), Some(9));

    // The surviving link-level exchange still runs.
    let dispatch = take_next_to_dispatch(&mut state, 9).expect("the rssi read survives");
    assert_eq!(dispatch.command, rssi);
    assert_eq!(dispatch.call, IoNativeCall::Rssi);
}

#[test]
fn service_changed_keeps_an_active_link_exchange_and_its_watchdog() {
    let mut state = subscribed_state();
    state.value_callbacks = bleng_core::ValueCallbackMode::IndependentSnapshots; // API 33+
    let rssi = CommandId { value: 80 };
    let queued_read = CommandId { value: 81 };
    let link = state.links.get_mut(&9).unwrap();
    link.io.try_push_back(Io::Rssi { command: rssi }).unwrap();
    link.io
        .try_push_back(Io::Read {
            command: queued_read,
            characteristic: GattCharacteristicId { value: 1 },
            instance: 10,
        })
        .unwrap();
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
    link.pending_discovery = Some(crate::link::PendingDiscovery::dispatched(
        discovery,
        GattSessionId { value: 5 },
    ));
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
    let late_actions =
        on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], false, &mut events);
    assert_eq!(late_actions, vec![NativeAction::DriveIo(9)]);
    assert!(events.is_empty());
    assert_eq!(state.links[&9].gatt_session, None);
}

#[test]
fn service_changed_ignores_a_link_that_is_not_connected() {
    let mut state = subscribed_state();
    state.links.get_mut(&9).unwrap().phase = LinkPhase::Disconnecting {
        command: CommandId { value: 2 },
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
        .try_push_back(Io::Rssi { command: rssi })
        .unwrap();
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
    };
    state.insert_link(4, link);
    let error = bleng_backend_kit::event_error(BleErrorCategory::Backend, "connectGatt refused");

    let mut events = Vec::new();
    on_connect_dispatch_failed(&mut state, 4, ClientId(30), connect, &error, &mut events);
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
    on_connect_dispatch_failed(
        &mut state,
        5,
        ClientId(31),
        CommandId { value: 112 },
        &error,
        &mut events,
    );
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
    let client = begin_start(&mut state, &command, now).unwrap();
    events.clear();
    on_scan_failed(&mut state, client, 2, &mut events);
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
fn delayed_refresh_cannot_invalidate_the_replacement_client() {
    let mut state = subscribed_state();
    let mut events = Vec::new();
    let actions = crate::link::on_gatt_cache_refreshed(&mut state, 9, ClientId(16), &mut events);
    assert!(events.is_empty() && actions.is_empty());
    let link = &state.links[&9];
    assert_eq!(link.gatt_session, Some(GattSessionId { value: 3 }));
    assert!(link.topology.is_some());
    assert_eq!(link.subscriptions.len(), 1);
}

#[test]
fn gatt_cache_refresh_drops_committed_session_and_emits_invalidation() {
    let mut state = subscribed_state();
    let mut events = Vec::new();
    let actions = crate::link::on_gatt_cache_refreshed(&mut state, 9, ClientId(17), &mut events);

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
    assert_eq!(actions.len(), 1);
    cleanup_ticket(&actions, 10);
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
    let pin_token1 = state.pending_bonds["AA:BB:CC:DD:EE:FF"].pin_token;
    let _token2 = state.insert_pending_bond(
        "11:22:33:44:55:66".to_owned(),
        CommandId { value: 71 },
        10,
        BondRequestKind::Create,
    );
    let pin_token2 = state.pending_bonds["11:22:33:44:55:66"].pin_token;

    // Bond 1 expires while bond 2 is still pending: clear PIN 1 without unwatching bonds.
    let mut events = Vec::new();
    let actions = expire_in_state(&mut state, 9, token1, &mut events);
    assert_eq!(
        actions,
        vec![NativeAction::ClearPendingPin {
            address: "AA:BB:CC:DD:EE:FF".to_owned(),
            token: pin_token1,
        }]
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
    assert!(actions.contains(&NativeAction::ClearPendingPin {
        address: "11:22:33:44:55:66".to_owned(),
        token: pin_token2,
    }));
    assert!(actions.contains(&NativeAction::UnwatchBonds));
    assert!(actions.contains(&NativeAction::ReleaseClient(ClientId(18))));
}

#[test]
fn late_scan_failure_cannot_poison_a_new_start_or_stop_a_replacement_owner() {
    let now = std::time::Instant::now();
    let mut state = State::default();
    let command = start_command(1);
    let first = begin_start(&mut state, &command, now).unwrap();
    let mut events = Vec::new();
    finish_start(
        &mut state,
        command.command_id,
        command.scan_session_id,
        Ok(()),
        now,
        &mut events,
    );
    state.scans.finish_stop(command.scan_session_id);
    state.scan_client.take();
    for scan in [2, 1] {
        let command = start_command(scan);
        let current = begin_start(&mut state, &command, now).unwrap();
        assert_ne!(current, first);
        events.clear();
        on_scan_failed(&mut state, first, 6, &mut events);
        assert!(!finish_start(
            &mut state,
            command.command_id,
            command.scan_session_id,
            Ok(()),
            now,
            &mut events
        ));
        assert!(matches!(
            events.as_slice(),
            [
                BleEvent::ScanStarted { .. },
                BleEvent::CommandCompleted { error: None, .. }
            ]
        ));
        events.clear();
        on_scan_failed(&mut state, first, 6, &mut events);
        assert!(events.is_empty());
        assert!(state.scans.is_active());
        assert_eq!(state.take_disposal().unwrap().scan_client, Some(current));
        state = State::default();
    }
}

#[test]
fn orphan_timeout_releases_the_client_for_both_discovery_and_io() {
    for discovery in [true, false] {
        let client = ClientId(17);
        let mut state = connected_state(9, client);
        let command = CommandId { value: 120 };
        let queued = CommandId { value: 121 };
        let link = state.links.get_mut(&9).unwrap();
        if discovery {
            link.pending_discovery = Some(crate::link::PendingDiscovery::dispatched(
                command,
                GattSessionId { value: 8 },
            ));
        } else {
            link.io.set_active(Io::Read {
                command,
                characteristic: GattCharacteristicId { value: 1 },
                instance: 10,
            });
        }
        link.io.try_push_back(Io::Rssi { command: queued }).unwrap();
        let mut events = Vec::new();
        on_service_changed(&mut state, 9, &mut events);
        let token = state.links[&9].orphans.watchdog_active().unwrap();
        events.clear();
        assert_eq!(
            expire_in_state(&mut state, 9, token, &mut events),
            vec![NativeAction::ReleaseClient(client)]
        );
        assert!(matches!(events.as_slice(), [
            BleEvent::CommandCompleted { command_id, error: Some(abort) },
            BleEvent::ConnectionStateChanged { result: ConnectionStateResult::Err { error }, .. }
        ] if *command_id == queued && abort.category == BleErrorCategory::OperationAborted && error.category == BleErrorCategory::Timeout));
        assert!(state.links.is_empty());
        events.clear();
        assert!(expire_in_state(&mut state, 9, token, &mut events).is_empty());
        let mut replacement = connected_state(9, ClientId(18));
        state.insert_link(9, replacement.remove_link(9).unwrap());
        assert_eq!(state.connection_for(client), None);
        assert_eq!(state.connection_for(ClientId(18)), Some(9));
        assert!(events.is_empty());
    }
}

#[test]
fn discovery_disconnect_or_timeout_retires_link_queue_once() {
    for timeout in [false, true] {
        let client = ClientId(17);
        let mut state = connected_state(9, client);
        let link = state.links.get_mut(&9).unwrap();
        link.pending_discovery = Some(crate::link::PendingDiscovery::dispatched(
            20.into(),
            4.into(),
        ));
        link.io
            .try_push_back(Io::Mtu {
                command: 21.into(),
                request: 185,
            })
            .unwrap();
        link.io
            .try_push_back(Io::Rssi { command: 22.into() })
            .unwrap();
        let token = state.arm_watchdog(9, WatchdogKind::Discovery).unwrap();
        let mut events = Vec::new();
        let actions = if timeout {
            expire_in_state(&mut state, 9, token, &mut events)
        } else {
            on_connection_state(&mut state, 9, GATT_SUCCESS, STATE_DISCONNECTED, &mut events)
        };
        assert_eq!(actions, vec![NativeAction::ReleaseClient(client)]);
        assert!(matches!(events.as_slice(), [
            BleEvent::CommandCompleted { command_id: discovery, error: Some(active) },
            BleEvent::CommandCompleted { command_id: mtu, error: Some(a) },
            BleEvent::CommandCompleted { command_id: rssi, error: Some(b) },
            BleEvent::ConnectionStateChanged { .. },
        ] if (discovery.value, mtu.value, rssi.value) == (20, 21, 22)
            && (active.category == BleErrorCategory::Timeout) == timeout
            && a.category == BleErrorCategory::OperationAborted && b.category == BleErrorCategory::OperationAborted));
        events.clear();
        assert!(on_services_discovered(&mut state, 9, 0, &[0, 0], false, &mut events).is_empty());
        assert!(expire_in_state(&mut state, 9, token, &mut events).is_empty());
        assert!(events.is_empty() && state.links.is_empty());
    }
}

#[test]
fn orphan_discovery_fences_io_lane_until_callback_arrives() {
    let mut state = connected_state(9, ClientId(17));
    let discovery_cmd = CommandId { value: 120 };
    let rssi_cmd = CommandId { value: 121 };
    let link = state.links.get_mut(&9).unwrap();
    link.pending_discovery = Some(crate::link::PendingDiscovery::dispatched(
        discovery_cmd,
        GattSessionId { value: 8 },
    ));
    link.io
        .try_push_back(Io::Rssi { command: rssi_cmd })
        .unwrap();

    // Service Changed retires discovery into `orphan_discovery` and fences the lane.
    let mut events = Vec::new();
    let actions = on_service_changed(&mut state, 9, &mut events);
    assert!(
        !actions.contains(&NativeAction::DriveIo(9)),
        "must not drive I/O while orphan_discovery fences the link: {actions:?}"
    );
    assert_eq!(state.links[&9].orphans.discovery(), Some(&discovery_cmd));
    assert!(!state.links[&9].is_free());
    assert!(take_next_to_dispatch(&mut state, 9).is_none());

    // Absorbing the stale `onServicesDiscovered` lifts the fence and triggers `DriveIo(9)`.
    events.clear();
    let actions = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], false, &mut events);
    assert_eq!(actions, vec![NativeAction::DriveIo(9)]);
    assert!(!state.links[&9].orphans.has_discovery());
    assert!(state.links[&9].is_free());
    let next = take_next_to_dispatch(&mut state, 9).expect("queued RSSI resumes");
    assert_eq!(next.command, rssi_cmd);
}

fn live_adapter() -> bleng_core::AdapterSnapshot {
    bleng_core::AdapterSnapshot {
        state: bleng_core::AdapterState::PoweredOn,
        scan_authorization: bleng_core::AuthorizationState::Authorized,
        connection_authorization: bleng_core::AuthorizationState::Authorized,
        name: None,
    }
}

#[test]
fn adapter_loss_between_preflight_and_scan_registration_cannot_reopen_the_scan() {
    let mut state = State::default();
    state.initialized = true;
    state.adapter = Some(live_adapter());
    let mut denied = live_adapter();
    denied.scan_authorization = bleng_core::AuthorizationState::Denied;
    let mut events = Vec::new();
    crate::backend::on_adapter_state_changed(&mut state, &mut events, denied);
    let now = std::time::Instant::now();
    let scan = start_command(21);
    assert!(begin_start(&mut state, &scan, now).is_err());
    assert!(!state.scans.is_active() && state.scan_client.is_none());
    crate::backend::on_adapter_state_changed(&mut state, &mut events, live_adapter());
    assert!(!state.scans.is_active());
    assert!(begin_start(&mut state, &scan, now).is_ok());
}

#[test]
fn adapter_scan_permission_loss_is_scoped_even_inside_the_start_window() {
    for starting in [true, false] {
        let mut state = subscribed_state();
        state.adapter = Some(live_adapter());
        let now = std::time::Instant::now();
        let scan = start_command(21);
        let client = begin_start(&mut state, &scan, now).unwrap();
        let mut events = Vec::new();
        let settle = |state: &mut State, events: &mut Vec<BleEvent>| {
            finish_start(
                state,
                scan.command_id,
                scan.scan_session_id,
                Ok(()),
                now,
                events,
            )
        };
        if !starting {
            assert!(!settle(&mut state, &mut events));
            events.clear();
        }
        let mut denied = live_adapter();
        denied.scan_authorization = bleng_core::AuthorizationState::Denied;
        let actions = crate::backend::on_adapter_state_changed(&mut state, &mut events, denied);
        assert!(!state.scans.is_active());
        if starting {
            assert!(actions.is_empty());
            assert!(settle(&mut state, &mut events));
            assert!(
                matches!(events.as_slice(), [BleEvent::AdapterSnapshotChanged { .. },
                BleEvent::CommandCompleted { command_id, error: Some(error) }
            ] if *command_id == scan.command_id && error.category == BleErrorCategory::Permission)
            );
        } else {
            assert_eq!(actions, [NativeAction::StopScan(client)]);
            assert!(
                matches!(events.as_slice(), [BleEvent::AdapterSnapshotChanged { .. },
                BleEvent::ScanStopped { scan_id, result: ScanStopResult::Err { error } }
            ] if *scan_id == scan.scan_session_id && error.category == BleErrorCategory::Permission)
            );
        }
        assert!(state.scan_client.is_none());
        events.clear();
        on_characteristic_changed(&mut state, 9, 10, vec![42], &mut events);
        assert!(matches!(
            events.as_slice(),
            [BleEvent::NotificationReceived { .. }]
        ));
    }
}

#[test]
fn adapter_link_loss_retires_multiple_clients_bonds_and_orphans_exactly_once() {
    for radio_off in [false, true] {
        let mut state = subscribed_state();
        state.adapter = Some(live_adapter());
        let mut events = Vec::new();
        let now = std::time::Instant::now();
        let scan = start_command(21);
        let scanner = begin_start(&mut state, &scan, now).unwrap();
        finish_start(
            &mut state,
            scan.command_id,
            scan.scan_session_id,
            Ok(()),
            now,
            &mut events,
        );
        let address = "AA:BB:CC:DD:EE:01".to_owned();
        let peer = state.peripheral_id(&address).unwrap();
        let mut second = Link::new(ClientId(18), peer, CommandId { value: 60 }, address);
        second.phase = LinkPhase::Connected;
        second.connect_command = None;
        second.pending_discovery = Some(crate::link::PendingDiscovery::dispatched(
            CommandId { value: 61 },
            GattSessionId { value: 10 },
        ));
        state.insert_link(10, second);
        on_service_changed(&mut state, 10, &mut events);
        let orphan = state.links[&10].orphans.watchdog_active().unwrap();
        let link = state.links.get_mut(&9).unwrap();
        let address = link.address.clone();
        link.io.set_active(Io::Rssi {
            command: CommandId { value: 62 },
        });
        link.io
            .try_push_back(Io::Rssi {
                command: CommandId { value: 63 },
            })
            .unwrap();
        let active = state.arm_watchdog(9, WatchdogKind::Io).unwrap();
        let bond = state.insert_pending_bond(
            address.clone(),
            CommandId { value: 64 },
            9,
            BondRequestKind::Create,
        );
        let bond_pin_token = state.pending_bonds[&address].pin_token;
        let mut loss = live_adapter();
        if radio_off {
            loss.state = bleng_core::AdapterState::PoweredOff;
        } else {
            loss.connection_authorization = bleng_core::AuthorizationState::Denied;
        }
        events.clear();
        let actions =
            crate::backend::on_adapter_state_changed(&mut state, &mut events, loss.clone());
        assert!(state.links.is_empty() && state.pending_bonds.is_empty());
        assert_eq!(state.scans.is_active(), !radio_off);
        assert_eq!(
            actions.contains(&NativeAction::StopScan(scanner)),
            radio_off
        );
        assert!(actions.contains(&NativeAction::ClearPendingPin {
            address,
            token: bond_pin_token,
        }));
        assert!(actions.contains(&NativeAction::UnwatchBonds));
        for client in [ClientId(17), ClientId(18)] {
            assert!(actions.contains(&NativeAction::ReleaseClient(client)));
        }
        assert_eq!(actions.len(), 4 + usize::from(radio_off));
        let mut terminals = Vec::new();
        let mut lost = Vec::new();
        for event in &events {
            match event {
                BleEvent::CommandCompleted {
                    command_id,
                    error: Some(error),
                } => {
                    terminals.push(command_id.value);
                    if !radio_off {
                        assert_eq!(error.category, BleErrorCategory::Permission);
                    }
                }
                BleEvent::ConnectionStateChanged {
                    connection_id,
                    result: ConnectionStateResult::Err { .. },
                    ..
                } => lost.push(connection_id.value),
                BleEvent::AdapterSnapshotChanged { .. } | BleEvent::ScanStopped { .. } => {}
                other => panic!("unexpected terminal: {other:?}"),
            }
        }
        lost.sort_unstable();
        assert_eq!(lost, [9, 10]);
        assert_eq!(terminals, [62, 63, 64]);
        events.clear();
        assert!(crate::backend::on_adapter_state_changed(&mut state, &mut events, loss).is_empty());
        assert!(events.is_empty());
        assert!(
            crate::backend::on_adapter_state_changed(&mut state, &mut events, live_adapter())
                .is_empty()
        );
        assert!(matches!(
            events.as_slice(),
            [BleEvent::AdapterSnapshotChanged { .. }]
        ));
        assert!(state.links.is_empty());
        events.clear();
        for (id, token) in [(9, active), (9, bond), (10, orphan)] {
            assert!(expire_in_state(&mut state, id, token, &mut events).is_empty());
        }
        on_characteristic_changed(&mut state, 9, 10, vec![1], &mut events);
        assert!(
            on_services_discovered(&mut state, 10, GATT_SUCCESS, &[0, 0], false, &mut events)
                .is_empty()
        );
        assert!(events.is_empty());
    }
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
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, NativeAction::StopScan(_)))
    );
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
fn adapter_power_off_settles_disconnecting_link_and_cancels_pending_scan_start_not_cancellable() {
    let mut state = State::default();
    state.initialized = true;
    let peripheral = state.peripheral_id("AA:BB:CC:DD:EE:09").unwrap();
    let connect_cmd = CommandId { value: 130 };
    let disconnect_cmd = CommandId { value: 131 };
    let scan_cmd = CommandId { value: 132 };
    let mut link = Link::new(
        ClientId(50),
        peripheral,
        connect_cmd,
        "AA:BB:CC:DD:EE:09".to_owned(),
    );
    link.connect_command = None;
    link.phase = LinkPhase::Disconnecting {
        command: disconnect_cmd,
    };
    state.insert_link(15, link);
    state.scan_start = Some(crate::scan::PendingScanStart {
        command: scan_cmd,
        session: bleng_core::ScanSessionId { value: 8 },
        failure: None,
    });
    assert_eq!(
        cancel_queued(&mut state, scan_cmd, &mut Vec::new()).0,
        CancelOutcome::NotCancellable
    );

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
fn discovery_waits_for_in_flight_notification_cleanup_before_dispatch() {
    let mut state = subscribed_state();
    let mut events = Vec::new();
    let actions = on_service_changed(&mut state, 9, &mut events);
    let Some(&NativeAction::ClearNotification(ticket)) = actions.first() else {
        panic!("expected ClearNotification after Service Changed: {actions:?}");
    };
    assert!(ticket.claim_cleanup(&mut state));
    assert!(!state.links[&9].notification_work.is_empty());

    // Rediscovery submitted while ClearNotification is draining queues as undispatched.
    let discovery_cmd = CommandId { value: 140 };
    let new_session = GattSessionId { value: 99 };
    state.links.get_mut(&9).unwrap().pending_discovery = Some(
        crate::link::PendingDiscovery::waiting_for_cleanup(discovery_cmd, new_session),
    );
    let _ = state.arm_watchdog(9, WatchdogKind::Discovery);

    // While cleanup is in flight, discovery cannot dispatch yet, and a stray callback is ignored.
    assert!(crate::link::take_pending_discovery_to_dispatch(&mut state, 9).is_none());
    events.clear();
    assert!(
        on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], false, &mut events).is_empty()
    );
    assert!(events.is_empty());
    assert!(state.links[&9].pending_discovery.is_some());

    // Invalidating an undispatched discovery retires it without falsely arming orphan_discovery.
    let mut invalid_events = Vec::new();
    let _ = on_service_changed(&mut state, 9, &mut invalid_events);
    assert!(!state.links[&9].orphans.has_discovery());
    assert!(matches!(
        invalid_events.as_slice(),
        [BleEvent::CommandCompleted { command_id, error: Some(err) }]
            if *command_id == discovery_cmd && err.category == BleErrorCategory::Gatt
    ));

    // Re-queue waiting discovery, finish cleanup, then dispatch and commit the new session.
    let discovery_cmd2 = CommandId { value: 141 };
    state.links.get_mut(&9).unwrap().pending_discovery = Some(
        crate::link::PendingDiscovery::waiting_for_cleanup(discovery_cmd2, new_session),
    );
    let _ = state.arm_watchdog(9, WatchdogKind::Discovery);
    assert_eq!(ticket.finish_cleanup(&mut state), Some(9));
    assert_eq!(
        crate::link::take_pending_discovery_to_dispatch(&mut state, 9),
        Some((ClientId(17), discovery_cmd2))
    );
    // Second claim is a no-op once dispatched.
    assert!(crate::link::take_pending_discovery_to_dispatch(&mut state, 9).is_none());
    events.clear();
    let _ = on_services_discovered(&mut state, 9, GATT_SUCCESS, &[0, 0], false, &mut events);
    assert_eq!(state.links[&9].gatt_session, Some(new_session));
    assert!(events.iter().any(|e| matches!(
        e,
        BleEvent::CommandCompleted { command_id, error: None } if *command_id == discovery_cmd2
    )));
}

#[test]
fn link_retirement_settles_inflight_priority_and_refresh_exactly_once() {
    let mut state = connected_state(9, ClientId(17));
    let priority = CommandId { value: 60 };
    let refresh = CommandId { value: 61 };
    {
        let link = state.links.get_mut(&9).unwrap();
        link.pending_priority = Some(priority);
        link.refreshing_gatt = Some(refresh);
    }

    // Neither in-flight one-shot call can be cancelled: both are already executing.
    let mut events = Vec::new();
    assert_eq!(
        cancel_queued(&mut state, priority, &mut events).0,
        CancelOutcome::NotCancellable
    );
    assert_eq!(
        cancel_queued(&mut state, refresh, &mut events).0,
        CancelOutcome::NotCancellable
    );

    events.clear();
    let _ = on_connection_state(&mut state, 9, GATT_SUCCESS, STATE_DISCONNECTED, &mut events);

    let terminals: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            BleEvent::CommandCompleted { command_id, error } => Some((*command_id, error.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        terminals.iter().filter(|(id, _)| *id == priority).count(),
        1,
        "{events:?}"
    );
    assert_eq!(
        terminals.iter().filter(|(id, _)| *id == refresh).count(),
        1,
        "{events:?}"
    );
    for (_, error) in terminals {
        assert_eq!(
            error
                .expect("a retired link settles its in-flight calls with an error")
                .category,
            BleErrorCategory::Connection
        );
    }
    assert!(!state.links.contains_key(&9));
}

#[test]
fn one_shot_settlement_requires_the_owning_generation_and_command() {
    let mut state = connected_state(9, ClientId(17));
    let priority = CommandId { value: 62 };
    let refresh = CommandId { value: 63 };
    let link = state.links.get_mut(&9).unwrap();
    link.pending_priority = Some(priority);
    link.refreshing_gatt = Some(refresh);

    // A different client or command cannot claim the slot.
    assert!(!link.settle_priority(ClientId(18), priority));
    assert!(!link.settle_priority(ClientId(17), CommandId { value: 999 }));
    assert_eq!(link.pending_priority, Some(priority));
    assert!(!link.settle_refresh(ClientId(18), refresh));
    assert!(!link.settle_refresh(ClientId(17), CommandId { value: 999 }));
    assert_eq!(link.refreshing_gatt, Some(refresh));

    // The owning generation settles each exactly once, so a late JNI result never emits twice.
    assert!(link.settle_priority(ClientId(17), priority));
    assert!(!link.settle_priority(ClientId(17), priority));
    assert!(link.settle_refresh(ClientId(17), refresh));
    assert!(!link.settle_refresh(ClientId(17), refresh));
    assert!(link.pending_priority.is_none());
    assert!(link.refreshing_gatt.is_none());
}
