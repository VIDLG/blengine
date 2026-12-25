use bleng_core::BleErrorCategory;

use super::{BridgeError, disconnect_result};

#[test]
fn disconnect_rejection_settles_only_its_client_before_the_watchdog() {
    use crate::io::NativeAction;
    use crate::link::{ClientId, Link, LinkPhase, WatchdogKind, on_disconnect_dispatch_failed};
    use crate::model::{State, expire_in_state};
    use bleng_core::{BleEvent, CommandId, ConnectionStateResult};

    assert!(disconnect_result(0).is_ok());
    for (status, category) in [
        (1, BleErrorCategory::Permission),
        (2, BleErrorCategory::InvalidState),
        (99, BleErrorCategory::Backend),
    ] {
        let mut state = State::default();
        for id in [1, 2] {
            let address = format!("AA:BB:CC:DD:EE:0{id}");
            let peer = state.peripheral_id(&address).unwrap();
            let mut link = Link::new(ClientId(id as i64), peer, CommandId { value: id }, address);
            link.connect_command = None;
            link.phase = LinkPhase::Disconnecting {
                command: CommandId { value: 10 + id },
            };
            state.insert_link(id, link);
        }
        let token = state.arm_watchdog(1, WatchdogKind::Disconnect).unwrap();
        let mut events = Vec::new();
        let error = disconnect_result(status).unwrap_err();
        let actions =
            on_disconnect_dispatch_failed(&mut state, ClientId(1), error.clone(), &mut events);
        assert_eq!(actions, [NativeAction::ReleaseClient(ClientId(1))]);
        assert!(matches!(
            events.as_slice(),
            [BleEvent::ConnectionStateChanged {
                connection_id, result: ConnectionStateResult::Err { error: link }, ..
            }, BleEvent::CommandCompleted { command_id, error: Some(command) }]
                if connection_id.value == 1 && command_id.value == 11
                    && link.category == category && command.category == category
        ));
        assert_eq!(state.connection_for(ClientId(2)), Some(2));
        assert_eq!(state.connection_for(ClientId(1)), None);
        events.clear();
        assert!(expire_in_state(&mut state, 1, token, &mut events).is_empty());
        assert!(
            on_disconnect_dispatch_failed(&mut state, ClientId(1), error, &mut events).is_empty()
        );
        assert!(events.is_empty());
    }
}

#[test]
fn cleanup_runs_unlocked_and_only_the_last_instance_releases_its_link() {
    use crate::io::{Io, NativeAction, take_next_to_dispatch};
    use crate::link::{ClientId, Link, LinkPhase, Subscription, on_gatt_cache_refreshed};
    use crate::model::{Shared, State};
    use bleng_core::{CommandId, GattCharacteristicId, SubscriptionId};

    let mut state = State::default();
    for id in [1, 2] {
        let address = format!("AA:BB:CC:DD:EE:0{id}");
        let peer = state.peripheral_id(&address).unwrap();
        let mut link = Link::new(ClientId(id as i64), peer, CommandId { value: id }, address);
        link.phase = LinkPhase::Connected;
        link.connect_command = None;
        if id == 1 {
            for value in [10, 11] {
                link.subscriptions.insert(
                    GattCharacteristicId { value },
                    Subscription {
                        id: SubscriptionId { value },
                        instance: value as i32,
                    },
                );
            }
        }
        link.io
            .try_push_back(Io::Rssi {
                command: CommandId { value: 10 + id },
            })
            .unwrap();
        state.insert_link(id, link);
    }
    let actions = on_gatt_cache_refreshed(&mut state, 1, ClientId(1), &mut Vec::new());
    let [
        NativeAction::ClearNotification(first),
        NativeAction::ClearNotification(last),
        NativeAction::DriveIo(1),
    ] = actions.as_slice()
    else {
        panic!("{actions:?}")
    };
    assert_ne!(first.instance, last.instance);
    let shared = Shared::new(state);
    let drive = super::clear_notification(&shared, *first, |client, instance, enable| {
        assert_eq!(
            (client, instance, enable),
            (ClientId(1), first.instance, false)
        );
        shared.act(|state, _| {
            assert!(take_next_to_dispatch(state, 1).is_none());
            assert_eq!(take_next_to_dispatch(state, 2).unwrap().client, ClientId(2));
        });
        Err(BridgeError::Failed("local unregister failed".into()))
    });
    assert_eq!(drive, None);
    assert_eq!(
        super::clear_notification(&shared, *first, |_, _, _| panic!("duplicate unregister")),
        None
    );
    assert!(take_next_to_dispatch(&mut shared.lock(), 1).is_none());
    assert_eq!(
        super::clear_notification(&shared, *last, |_, _, _| Ok(())),
        Some(1)
    );
    assert_eq!(
        take_next_to_dispatch(&mut shared.lock(), 1).unwrap().client,
        ClientId(1)
    );
}

#[test]
fn a_missing_context_is_an_invalid_state_terminal() {
    let error = BridgeError::Missing("no context".to_owned()).into_event_error();
    assert_eq!(error.category, BleErrorCategory::InvalidState);
    assert_eq!(error.message, "no context");
}

#[test]
fn everything_else_is_a_backend_failure() {
    let error = BridgeError::Failed("boom".to_owned()).into_event_error();
    assert_eq!(error.category, BleErrorCategory::Backend);
}

#[test]
fn security_exception_projects_to_permission_error() {
    let error = BridgeError::Permission("denied".to_owned()).into_event_error();
    assert_eq!(error.category, BleErrorCategory::Permission);
    assert_eq!(error.message, "denied");
}
