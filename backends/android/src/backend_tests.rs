//! Backend dispatch and authorization tests.
//!
//! A runtime permission on Android is answered *after* this backend is assembled, so the gate must
//! read what the platform says now — and, because the adapter lane is what a window renders, a
//! snapshot that moved has to reach it exactly once. The optional host JNI probe runs separately.

use std::sync::Mutex;

use super::{State, adopt_adapter_with_actions};
use crate::io::Io;
use bleng_core::{
    AdapterSnapshot, AdapterState, AuthorizationState, BleEvent, DiscoverGattCommand, MtuCommand,
    NotificationAction, ReadCharacteristicCommand, ReadRssiCommand, RefreshGattCacheCommand,
    SetNotificationsCommand, WriteCharacteristicCommand, WriteType,
};

fn adopt_adapter(
    state: &mut State,
    events: &mut Vec<bleng_core::BleEvent>,
    read: Option<bleng_core::AdapterSnapshot>,
) -> Option<bleng_core::AdapterSnapshot> {
    adopt_adapter_with_actions(state, events, read).0
}

// Called only by tests/jni/DisconnectProbe.java in a host cdylib built with cfg(test).
#[unsafe(no_mangle)]
extern "system" fn Java_DisconnectProbe_run(
    _env: jni::JNIEnv,
    _class: jni::objects::JClass,
) -> jni::sys::jboolean {
    std::panic::catch_unwind(check_disconnect_jni)
        .is_ok()
        .into()
}

#[derive(Default)]
struct Sink(std::sync::Mutex<Vec<BleEvent>>);
impl bleng_core::BleEventSink for Sink {
    fn on_event(&self, event: BleEvent) -> Result<(), bleng_core::EventSinkError> {
        self.0.lock().unwrap().push(event);
        Ok(())
    }
}

fn test_backend() -> (
    std::sync::Arc<super::AndroidBackend>,
    std::sync::Arc<Sink>,
    std::sync::Arc<bleng_core::BackendGate>,
) {
    use super::*;
    use bleng_core::BackendGate;
    let backend = Arc::new(AndroidBackend {
        shared: Arc::new(Shared::new(State::default())),
        timers: TimerService::start(|_, _| {}).unwrap(),
        lifetime: SeamLifetime::new(None),
    });
    let sink = Arc::new(Sink::default());
    let gate = BackendGate::new(backend.clone(), sink.clone()).unwrap();
    (backend, sink, gate)
}

fn check_disconnect_jni() {
    use super::*;
    let (backend, sink, gate) = test_backend();
    for (id, expected) in [
        (1, Some(BleErrorCategory::Permission)),
        (2, Some(BleErrorCategory::InvalidState)),
        (3, Some(BleErrorCategory::InvalidState)), // absent from the Java client map
        (4, None),
    ] {
        backend.shared.act(|state, _| {
            state.initialized = true;
            let address = format!("AA:BB:CC:DD:EE:0{id}");
            let peer = state.peripheral_id(&address).unwrap();
            let mut link = Link::new(ClientId(id as i64), peer, CommandId { value: id }, address);
            link.phase = LinkPhase::Connected;
            link.connect_command = None;
            state.insert_link(id, link);
        });
        let command = DisconnectCommand {
            command_id: CommandId { value: 100 + id },
            connection_id: ConnectionId { value: id },
        };
        gate.dispatch(command).unwrap();
        let events = std::mem::take(&mut *sink.0.lock().unwrap());
        let state = backend.shared.lock();
        if let Some(category) = expected {
            assert!(
                matches!(
                    events.as_slice(),
                    [BleEvent::ConnectionStateChanged { .. }, BleEvent::CommandCompleted {
                        command_id, error: Some(error)
                    }] if *command_id == command.command_id && error.category == category
                ),
                "{events:?}"
            );
            assert!(!state.links.contains_key(&id));
        } else {
            assert!(events.is_empty());
            assert!(matches!(
                state.links[&id].phase,
                LinkPhase::Disconnecting { .. }
            ));
        }
    }
    gate.dispose().unwrap();
}

fn snapshot(scan: AuthorizationState, connect: AuthorizationState) -> AdapterSnapshot {
    AdapterSnapshot {
        state: AdapterState::PoweredOn,
        scan_authorization: scan,
        connection_authorization: connect,
        name: Some("phone".to_owned()),
    }
}

fn denied() -> AdapterSnapshot {
    snapshot(AuthorizationState::Denied, AuthorizationState::Denied)
}

fn authorized() -> AdapterSnapshot {
    snapshot(
        AuthorizationState::Authorized,
        AuthorizationState::Authorized,
    )
}

#[test]
fn direct_admission_checks_the_whole_lane_before_dispatch() {
    use super::*;
    use crate::link::Subscription;
    use crate::topology::{CharacteristicNode, DescriptorNode, ServiceNode, Topology};
    use bleng_core::{
        GattCharacteristicId, GattDescriptorId, GattServiceId, GattSessionId,
        NotificationModeRequest, SubscriptionId,
    };

    let (backend, sink, gate) = test_backend();
    let connection_id = ConnectionId { value: 9 };
    let gatt_session_id = GattSessionId { value: 5 };
    let characteristic_id = GattCharacteristicId { value: 7 };
    let subscription_id = SubscriptionId { value: 3 };
    backend.shared.act(|state, _| {
        state.initialized = true;
        let address = "AA:BB:CC:DD:EE:FF";
        let peer = state.peripheral_id(address).unwrap();
        let mut link = Link::new(
            ClientId(17),
            peer,
            CommandId { value: 1 },
            address.to_owned(),
        );
        link.phase = LinkPhase::Connected;
        link.connect_command = None;
        link.gatt_session = Some(gatt_session_id);
        link.topology = Some(Topology {
            services: vec![ServiceNode {
                id: GattServiceId { value: 1 },
                uuid: "fff0".into(),
                primary: true,
                characteristics: vec![CharacteristicNode {
                    id: characteristic_id,
                    uuid: "fff1".into(),
                    instance: 10,
                    properties: mapper::properties(0x1a),
                    descriptors: vec![DescriptorNode {
                        id: GattDescriptorId { value: 8 },
                        uuid: "2902".into(),
                    }],
                }],
            }],
        });
        // Keep accepted work queued so this test never needs JNI.
        link.io.set_active(Io::Rssi {
            command: CommandId { value: 2 },
        });
        state.insert_link(connection_id.value, link);
    });
    let read = |value| ReadCharacteristicCommand {
        command_id: CommandId { value },
        connection_id,
        gatt_session_id,
        characteristic_id,
    };
    let enable = |value| SetNotificationsCommand {
        command_id: CommandId { value },
        connection_id,
        gatt_session_id,
        characteristic_id,
        subscription_id,
        action: NotificationAction::Enable {
            mode: NotificationModeRequest::PlatformDefault,
        },
    };
    let disable = |value| SetNotificationsCommand {
        action: NotificationAction::Disable,
        ..enable(value)
    };
    let reject = |command: BleCommand| {
        let pending = backend.shared.lock().links[&9].io.len();
        assert!(matches!(
            gate.dispatch(command),
            Err(CommandDispatchError::InvalidState { .. })
        ));
        assert_eq!(backend.shared.lock().links[&9].io.len(), pending);
        assert!(sink.0.lock().unwrap().is_empty());
    };
    gate.dispatch(read(3)).unwrap();
    reject(enable(4).into());
    assert_eq!(
        gate.cancel_operation(read(3).command_id).unwrap(),
        CancelOutcome::Requested
    );
    sink.0.lock().unwrap().clear();
    reject(disable(5).into());
    gate.dispatch(enable(6)).unwrap();
    reject(read(7).into());
    reject(enable(8).into());
    reject(disable(9).into());
    assert_eq!(
        gate.cancel_operation(enable(6).command_id).unwrap(),
        CancelOutcome::Requested
    );
    sink.0.lock().unwrap().clear();
    backend
        .shared
        .lock()
        .links
        .get_mut(&9)
        .unwrap()
        .subscriptions
        .insert(
            characteristic_id,
            Subscription {
                id: subscription_id,
                instance: 10,
            },
        );
    reject(read(10).into());
    reject(
        SetNotificationsCommand {
            subscription_id: SubscriptionId { value: 4 },
            ..disable(11)
        }
        .into(),
    );
    reject(enable(12).into());
    gate.dispatch(WriteCharacteristicCommand {
        command_id: CommandId { value: 13 },
        connection_id,
        gatt_session_id,
        characteristic_id,
        value: vec![42],
        write_type: WriteType::WithResponse,
    })
    .unwrap();
    gate.dispatch(disable(14)).unwrap();
    reject(read(15).into());
    reject(disable(16).into());
    let _ = backend.shared.lock().take_disposal();
}

#[test]
fn discovery_queues_link_io_and_hands_off_one_watchdog_in_fifo_order() {
    use super::*;
    use crate::io::{IoNativeCall, NativeAction, on_mtu, on_rssi, take_next_to_dispatch};
    use crate::link::on_services_discovered;

    for (status, blob, failure) in [
        (0, &[0, 0][..], None),
        (133, &[][..], Some(BleErrorCategory::Gatt)),
        (0, &[][..], Some(BleErrorCategory::Internal)),
    ] {
        let (backend, sink, gate) = test_backend();
        let connection_id = ConnectionId { value: 9 };
        let token = backend.shared.act(|state, _| {
            state.initialized = true;
            let peer = state.peripheral_id("AA:BB:CC:DD:EE:FF").unwrap();
            let mut link = Link::new(ClientId(17), peer, 1.into(), "AA:BB:CC:DD:EE:FF".to_owned());
            link.phase = LinkPhase::Connected;
            link.connect_command = None;
            link.gatt_session = Some(2.into());
            link.pending_discovery = Some(crate::link::PendingDiscovery::dispatched(
                3.into(),
                4.into(),
            ));
            state.insert_link(9, link);
            state.arm_watchdog(9, WatchdogKind::Discovery).unwrap()
        });
        let rssi = |id: u64| ReadRssiCommand {
            command_id: id.into(),
            connection_id,
        };
        let mtu = |id: u64| MtuCommand {
            command_id: id.into(),
            connection_id,
            request: Some(185),
        };
        gate.dispatch(mtu(5)).unwrap();
        gate.dispatch(rssi(6)).unwrap();
        gate.dispatch(mtu(7)).unwrap();
        assert_eq!(
            gate.cancel_operation(5.into()).unwrap(),
            CancelOutcome::Requested
        );
        assert_eq!(
            gate.cancel_operation(3.into()).unwrap(),
            CancelOutcome::NotCancellable
        );
        assert!(matches!(sink.0.lock().unwrap().as_slice(), [
            BleEvent::CommandCompleted { command_id, error: Some(error) }
        ] if command_id.value == 5 && error.category == BleErrorCategory::Cancelled));

        let mut events = Vec::new();
        let mut state = backend.shared.lock();
        assert!(
            enqueue_io(
                &mut state,
                9,
                Io::Read {
                    command: 8.into(),
                    characteristic: 1.into(),
                    instance: 10,
                }
            )
            .is_err()
        );
        assert!(take_next_to_dispatch(&mut state, 9).is_none());
        assert!(on_mtu(&mut state, 9, 100, 0, &mut events).is_empty());
        assert!(on_rssi(&mut state, 9, -60, 0, &mut events).is_empty());
        assert!(events.is_empty());
        let link = &state.links[&9];
        assert_eq!(link.io.len(), 2);
        assert!(link.io.active().is_none() && link.orphans.watchdog_active().is_none());
        assert_eq!(
            link.watchdog.active(),
            Some((token, WatchdogKind::Discovery))
        );
        assert_eq!(
            on_services_discovered(&mut state, 9, status, blob, false, &mut events),
            vec![NativeAction::DriveIo(9)]
        );
        assert!(
            matches!(events.last(), Some(BleEvent::CommandCompleted { command_id, error })
            if command_id.value == 3 && error.as_ref().map(|e| e.category) == failure)
        );
        assert_eq!(
            state.links[&9].gatt_session,
            Some(if failure.is_some() {
                2.into()
            } else {
                4.into()
            })
        );
        assert!(state.links[&9].watchdog.active().is_none());
        let first = take_next_to_dispatch(&mut state, 9).unwrap();
        assert_eq!((first.command.value, first.call), (6, IoNativeCall::Rssi));
        let rssi_deadline = state.links[&9].watchdog.active().unwrap();
        assert_eq!(rssi_deadline.1, WatchdogKind::Io);
        assert_ne!(rssi_deadline.0, token);
        assert!(take_next_to_dispatch(&mut state, 9).is_none());
        events.clear();
        assert!(on_services_discovered(&mut state, 9, 0, blob, false, &mut events).is_empty());
        assert!(crate::model::expire_in_state(&mut state, 9, token, &mut events).is_empty());
        assert!(events.is_empty());
        assert_eq!(state.links[&9].watchdog.active(), Some(rssi_deadline));
        drop(state);
        assert!(matches!(
            gate.dispatch(DiscoverGattCommand {
                command_id: 9.into(),
                connection_id,
                gatt_session_id: 10.into(),
            }),
            Err(CommandDispatchError::InvalidState { .. })
        ));
        let mut state = backend.shared.lock();
        assert_eq!(
            on_rssi(&mut state, 9, -55, 0, &mut events),
            vec![NativeAction::DriveIo(9)]
        );
        let second = take_next_to_dispatch(&mut state, 9).unwrap();
        assert_eq!(
            (second.command.value, second.call),
            (7, IoNativeCall::Mtu { request: 185 })
        );
        assert_ne!(state.links[&9].watchdog.active(), Some(rssi_deadline));
        on_mtu(&mut state, 9, 185, 0, &mut events);
        assert!(matches!(events.as_slice(), [
            BleEvent::RssiRead { .. }, BleEvent::CommandCompleted { command_id: a, error: None },
            BleEvent::MtuRead { .. }, BleEvent::CommandCompleted { command_id: b, error: None },
        ] if a.value == 6 && b.value == 7));
        assert!(state.links[&9].is_free() && state.links[&9].io.is_empty());
        let _ = state.take_disposal();
    }
}

#[test]
fn discovery_only_releases_queued_mtu_for_its_own_refusal_or_orphan_callback() {
    use super::*;
    use crate::io::{IoNativeCall, NativeAction, cancel_queued, take_next_to_dispatch};
    use crate::link::{
        on_discovery_dispatch_failed, on_gatt_cache_refreshed, on_service_changed,
        on_services_discovered,
    };

    for (invalidate, callback) in [(false, false), (true, false), (true, true)] {
        let client = ClientId(17);
        let mut state = crate::state_tests::connected_state(9, client);
        state.links.get_mut(&9).unwrap().pending_discovery = Some(
            crate::link::PendingDiscovery::dispatched(2.into(), 4.into()),
        );
        state.arm_watchdog(9, WatchdogKind::Discovery);
        let mtu = |id: u64| Io::Mtu {
            command: id.into(),
            request: 185,
        };
        let rssi = |id: u64| Io::Rssi { command: id.into() };
        enqueue_io(&mut state, 9, rssi(5)).unwrap();
        enqueue_io(&mut state, 9, mtu(6)).unwrap();
        let mut events = Vec::new();
        if invalidate {
            assert!(on_gatt_cache_refreshed(&mut state, 9, client, &mut events).is_empty());
            assert!(matches!(events.as_slice(), [
                BleEvent::CommandCompleted { command_id, error: Some(_) }, BleEvent::GattInvalidated { .. },
            ] if command_id.value == 2));
            events.clear();
            assert!(on_service_changed(&mut state, 9, &mut events).is_empty());
            for operation in [rssi(7), mtu(8)] {
                assert!(matches!(
                    enqueue_io(&mut state, 9, operation),
                    Err(CommandDispatchError::InvalidState { .. })
                ));
            }
        }
        let refuse = |state: &mut State, client, command, events: &mut Vec<BleEvent>| {
            on_discovery_dispatch_failed(
                state,
                9,
                client,
                command,
                event_error(BleErrorCategory::Gatt, "discovery refused"),
                events,
            )
        };
        let link = &state.links[&9];
        let deadline = (link.watchdog.active(), link.orphans.watchdog_active());
        assert_eq!(deadline.0.is_some(), !invalidate);
        assert_eq!(deadline.1.is_some(), invalidate);
        assert!(refuse(&mut state, ClientId(18), 2.into(), &mut events).is_empty());
        assert!(refuse(&mut state, client, 1.into(), &mut events).is_empty());
        assert!(events.is_empty());
        assert_eq!(
            cancel_queued(&mut state, 5.into(), &mut events).0,
            CancelOutcome::Requested
        );
        assert!(take_next_to_dispatch(&mut state, 9).is_none());
        let link = &state.links[&9];
        assert_eq!(
            (link.watchdog.active(), link.orphans.watchdog_active()),
            deadline
        );
        events.clear();
        let actions = if callback {
            on_services_discovered(&mut state, 9, 0, &[0, 0], false, &mut events)
        } else {
            refuse(&mut state, client, 2.into(), &mut events)
        };
        assert_eq!(actions, vec![NativeAction::DriveIo(9)]);
        if invalidate {
            assert!(events.is_empty() && state.links[&9].gatt_session.is_none());
        } else {
            assert!(
                matches!(events.as_slice(), [BleEvent::CommandCompleted { command_id, error: Some(_) }] if command_id.value == 2)
            );
        }
        assert!(state.links[&9].orphans.watchdog_active().is_none());
        let next = take_next_to_dispatch(&mut state, 9).unwrap();
        assert_eq!(
            (next.command.value, next.call),
            (6, IoNativeCall::Mtu { request: 185 })
        );
        events.clear();
        assert!(refuse(&mut state, client, 2.into(), &mut events).is_empty());
        assert!(events.is_empty() && state.links[&9].io.active().is_some());
    }
}

#[test]
fn discovery_does_not_bypass_the_queue_limit_or_an_orphan_io() {
    use super::*;
    let mut state = crate::state_tests::connected_state(9, ClientId(17));
    let link = state.links.get_mut(&9).unwrap();
    link.io.set_active(Io::Read {
        command: 2.into(),
        characteristic: 1.into(),
        instance: 1,
    });
    crate::link::on_service_changed(&mut state, 9, &mut Vec::new());
    assert!(enqueue_io(&mut state, 9, Io::Rssi { command: 3.into() }).is_err());
    assert!(
        enqueue_io(
            &mut state,
            9,
            Io::Mtu {
                command: 4.into(),
                request: 185
            }
        )
        .is_err()
    );

    let mut state = crate::state_tests::connected_state(9, ClientId(17));
    state.links.get_mut(&9).unwrap().pending_discovery = Some(
        crate::link::PendingDiscovery::dispatched(2.into(), 4.into()),
    );
    let token = state.arm_watchdog(9, WatchdogKind::Discovery).unwrap();
    for offset in 0..bleng_core::MAX_PENDING_IO_PER_CONNECTION {
        enqueue_io(
            &mut state,
            9,
            Io::Rssi {
                command: (5 + offset as u64).into(),
            },
        )
        .unwrap();
    }
    assert!(matches!(
        enqueue_io(
            &mut state,
            9,
            Io::Mtu {
                command: 2000.into(),
                request: 185
            }
        ),
        Err(CommandDispatchError::ResourceExhausted { .. })
    ));
    assert_eq!(
        state.links[&9].watchdog.active(),
        Some((token, WatchdogKind::Discovery))
    );
}

#[test]
fn native_lane_rejects_overflow_before_admission() {
    use super::{ClientId, CommandDispatchError, CommandId, Link, LinkPhase, enqueue_io};

    let mut state = State::default();
    let address = "AA:BB:CC:DD:EE:FF";
    let peer = state.peripheral_id(address).unwrap();
    let mut link = Link::new(
        ClientId(17),
        peer,
        CommandId { value: 1 },
        address.to_owned(),
    );
    link.phase = LinkPhase::Connected;
    link.connect_command = None;
    let rssi = |value| Io::Rssi {
        command: CommandId { value },
    };
    link.io.set_active(rssi(2));
    state.insert_link(9, link);
    for value in 3..1_026 {
        enqueue_io(&mut state, 9, rssi(value)).unwrap();
    }
    assert!(matches!(
        enqueue_io(&mut state, 9, rssi(1_026)),
        Err(CommandDispatchError::ResourceExhausted { .. })
    ));
    assert_eq!(state.links[&9].io.len(), 1_024);
}

#[test]
fn read_during_subscription_requires_independent_callback_snapshots() {
    use crate::io::{Io, on_characteristic_changed, on_characteristic_read, take_next_to_dispatch};
    use crate::link::{ClientId, Link, LinkPhase, Subscription};
    for api in [31, 32, 33, 36] {
        let mut state = State::default();
        state.value_callbacks = super::value_callback_mode(api);
        let peer = state.peripheral_id("AA:BB:CC:DD:EE:FF").unwrap();
        let mut link = Link::new(ClientId(17), peer, 1.into(), "AA:BB:CC:DD:EE:FF".to_owned());
        link.phase = LinkPhase::Connected;
        link.connect_command = None;
        link.gatt_session = Some(5.into());
        let characteristic = 9.into();
        link.subscriptions.insert(
            characteristic,
            Subscription {
                id: 3.into(),
                instance: 10,
            },
        );
        state.insert_link(9, link);
        let result = super::enqueue_io(
            &mut state,
            9,
            Io::Read {
                command: 4.into(),
                characteristic,
                instance: 10,
            },
        );
        if api < 33 {
            assert!(matches!(
                result,
                Err(bleng_core::CommandDispatchError::InvalidState { .. })
            ));
            assert!(state.links[&9].io.is_free());
            continue;
        }
        result.unwrap();
        take_next_to_dispatch(&mut state, 9).unwrap();
        let mut events = Vec::new();
        on_characteristic_changed(&mut state, 9, 10, vec![0xab], &mut events);
        assert!(!state.links[&9].io.is_free());
        on_characteristic_read(&mut state, 9, 10, 0, vec![0xcd], &mut events);
        assert!(matches!(events.as_slice(), [
            BleEvent::NotificationReceived { subscription_id, value: update, .. },
            BleEvent::CharacteristicRead { command_id, value: reply, .. },
            BleEvent::CommandCompleted { error: None, .. },
        ] if subscription_id.value == 3 && command_id.value == 4 && update == &[0xab] && reply == &[0xcd]));
        assert!(state.links[&9].io.is_free());
    }
}

#[test]
fn rediscovery_after_cancelled_disable_preserves_the_live_ccc_owner() {
    use crate::io::{Io, cancel_queued, on_characteristic_changed, on_rssi};
    use crate::link::{ClientId, Link, LinkPhase, Subscription};
    use crate::topology::DescriptorTarget;
    use bleng_core::{
        CancelOutcome, CommandId, ConnectionId, DiscoverGattCommand, GattCharacteristicId,
        GattSessionId, SubscriptionId,
    };

    let mut state = State::default();
    state.initialized = true;
    let peer = state.peripheral_id("AA:BB:CC:DD:EE:FF").unwrap();
    let mut link = Link::new(
        ClientId(17),
        peer,
        CommandId { value: 1 },
        "AA:BB:CC:DD:EE:FF".to_owned(),
    );
    link.phase = LinkPhase::Connected;
    link.connect_command = None;
    link.gatt_session = Some(GattSessionId { value: 5 });
    let characteristic = GattCharacteristicId { value: 9 };
    let subscription = SubscriptionId { value: 3 };
    link.subscriptions.insert(
        characteristic,
        Subscription {
            id: subscription,
            instance: 10,
        },
    );
    link.io.set_active(Io::Rssi {
        command: CommandId { value: 19 },
    });
    let disable = CommandId { value: 20 };
    link.io
        .try_push_back(Io::Subscribe {
            command: disable,
            subscription,
            characteristic,
            target: DescriptorTarget {
                characteristic_instance: 10,
                descriptor_index: 0,
            },
            mode: None,
            value: vec![0, 0],
        })
        .unwrap();
    state.insert_link(9, link);
    let mut events = Vec::new();
    assert_eq!(
        cancel_queued(&mut state, disable, &mut events).0,
        CancelOutcome::Requested
    );
    on_rssi(&mut state, 9, -45, 0, &mut events);
    events.clear();
    let backend = super::AndroidBackend {
        shared: std::sync::Arc::new(super::Shared::new(state)),
        timers: super::TimerService::start(|_, _| {}).unwrap(),
        lifetime: super::SeamLifetime::new(None),
    };
    let result = backend.discover_gatt(DiscoverGattCommand {
        command_id: CommandId { value: 21 },
        connection_id: ConnectionId { value: 9 },
        gatt_session_id: GattSessionId { value: 6 },
    });
    let mut state = backend.shared.lock();
    on_characteristic_changed(&mut state, 9, 10, vec![42], &mut events);
    let _ = state.take_disposal();
    assert!(matches!(
        result,
        Err(bleng_core::CommandDispatchError::InvalidState { .. })
    ));
    assert!(
        matches!(events.as_slice(), [BleEvent::NotificationReceived {
            subscription_id, gatt_session_id, characteristic_id, ..
        }] if *subscription_id == subscription && gatt_session_id.value == 5 && *characteristic_id == characteristic)
    );
}

#[test]
fn adapter_loss_during_refresh_cannot_reopen_scan_or_connect() {
    let shared = super::Shared::new(State::default());
    let mut off = authorized();
    off.state = AdapterState::PoweredOff;
    shared.lock().adapter = Some(authorized());

    let gate = super::AndroidBackend::refresh_adapter_with(&shared, || {
        let stale = authorized();
        shared.act(|state, events| {
            assert!(super::on_adapter_state_changed(state, events, off.clone()).is_empty());
        });
        Ok(stale)
    });

    assert_eq!(gate.as_ref(), Some(&off));
    assert_eq!(shared.lock().adapter, Some(off));
    assert_eq!(
        super::AndroidBackend::refresh_adapter_with(&shared, || Ok(authorized())),
        Some(authorized())
    );
}

#[test]
fn repeated_permission_denial_during_refresh_still_fences_a_stale_grant() {
    let shared = super::Shared::new(State::default());
    shared.lock().adapter = Some(denied());
    let gate = super::AndroidBackend::refresh_adapter_with(&shared, || {
        shared.act(|state, events| {
            assert!(super::on_adapter_state_changed(state, events, denied()).is_empty());
            assert!(events.is_empty());
        });
        Ok(authorized())
    });
    assert_eq!(gate, Some(denied()));
    assert_eq!(shared.lock().adapter, Some(denied()));
}

#[test]
fn the_gate_answers_the_fresh_snapshot_not_the_published_one() {
    let mut state = State::default();
    state.adapter = Some(denied());
    let mut events = Vec::new();

    // The dialog was answered between assembly and this command.
    assert_eq!(
        adopt_adapter(&mut state, &mut events, Some(authorized())),
        Some(authorized())
    );
}

#[test]
fn a_snapshot_that_moved_is_published_exactly_once() {
    let mut state = State::default();
    state.adapter = Some(denied());
    let mut events = Vec::new();

    adopt_adapter(&mut state, &mut events, Some(authorized()));
    assert!(
        matches!(
            events.as_slice(),
            [BleEvent::AdapterSnapshotChanged {
                command_id: None,
                snapshot
            }] if snapshot == &authorized()
        ),
        "a moved snapshot must reach the adapter lane: {events:?}"
    );

    // A second read that agrees is not a second event: the lane stores edges, not polls.
    events.clear();
    adopt_adapter(&mut state, &mut events, Some(authorized()));
    assert!(events.is_empty());
}

#[test]
fn an_unreadable_adapter_answers_from_what_was_published() {
    let mut state = State::default();
    state.adapter = Some(denied());
    let mut events = Vec::new();

    // A failed read is not a denial: no event, and the last published answer stands.
    assert_eq!(adopt_adapter(&mut state, &mut events, None), Some(denied()));
    assert!(events.is_empty());
}

#[test]
fn phy_read_and_update_callbacks_stay_isolated_from_unsolicited_updates() {
    use super::*;
    use crate::io::{
        IoNativeCall, NativeAction, on_phy_read, on_phy_update, take_next_to_dispatch,
    };
    use bleng_core::{BlePhy, PhyInfo};

    let client = ClientId(42);
    let mut state = crate::state_tests::connected_state(9, client);
    let mut events = Vec::new();

    enqueue_io(&mut state, 9, Io::ReadPhy { command: 10.into() }).unwrap();
    enqueue_io(
        &mut state,
        9,
        Io::SetPreferredPhy {
            command: 11.into(),
            tx_mask: 2,
            rx_mask: 2,
            phy_options: 0,
        },
    )
    .unwrap();

    // Start ReadPhy: an unsolicited peer-initiated onPhyUpdate must NOT complete ReadPhy.
    let first = take_next_to_dispatch(&mut state, 9).unwrap();
    assert_eq!(
        (first.command.value, first.call),
        (10, IoNativeCall::ReadPhy)
    );
    assert!(on_phy_update(&mut state, 9, 2, 2, 0, &mut events).is_empty());
    assert!(events.is_empty());

    // Real onPhyRead completes command 10 and triggers next queued operation.
    assert_eq!(
        on_phy_read(&mut state, 9, 1, 1, 0, &mut events),
        vec![NativeAction::DriveIo(9)]
    );
    let second = take_next_to_dispatch(&mut state, 9).unwrap();
    assert_eq!(
        (second.command.value, second.call),
        (
            11,
            IoNativeCall::SetPreferredPhy {
                tx_mask: 2,
                rx_mask: 2,
                phy_options: 0,
            }
        )
    );

    // Real onPhyUpdate completes SetPreferredPhy (command 11) with negotiated LE 2M PHY.
    assert_eq!(
        on_phy_update(&mut state, 9, 2, 2, 0, &mut events),
        vec![NativeAction::DriveIo(9)]
    );
    assert!(matches!(
        events.as_slice(),
        [
            BleEvent::PhyRead {
                command_id: c1,
                info: PhyInfo {
                    tx_phy: BlePhy::Le1m,
                    rx_phy: BlePhy::Le1m,
                },
                ..
            },
            BleEvent::CommandCompleted {
                command_id: c1_done,
                error: None,
            },
            BleEvent::PhyRead {
                command_id: c2,
                info: PhyInfo {
                    tx_phy: BlePhy::Le2m,
                    rx_phy: BlePhy::Le2m,
                },
                ..
            },
            BleEvent::CommandCompleted {
                command_id: c2_done,
                error: None,
            },
        ] if c1.value == 10 && c1_done.value == 10 && c2.value == 11 && c2_done.value == 11
    ));
    assert!(state.links[&9].is_free() && state.links[&9].io.is_empty());
    let _ = state.take_disposal();
}

#[test]
fn refreshing_gatt_fences_discovery_and_session_io_until_cleared() {
    use super::*;
    use crate::io::{IoNativeCall, take_next_to_dispatch};
    use crate::topology::{CharacteristicNode, ServiceNode, Topology};
    use bleng_core::{GattCharacteristicId, GattServiceId, GattSessionId};

    let (backend, _sink, gate) = test_backend();
    let connection_id = ConnectionId { value: 9 };
    let gatt_session_id = GattSessionId { value: 5 };
    let characteristic_id = GattCharacteristicId { value: 12 };
    backend.shared.act(|state, _| {
        state.initialized = true;
        let peer = state.peripheral_id("AA:BB:CC:DD:EE:FF").unwrap();
        let mut link = Link::new(
            ClientId(1),
            peer,
            CommandId { value: 1 },
            "AA:BB:CC:DD:EE:FF".to_owned(),
        );
        link.phase = LinkPhase::Connected;
        link.connect_command = None;
        link.gatt_session = Some(gatt_session_id);
        link.topology = Some(Topology {
            services: vec![ServiceNode {
                id: GattServiceId { value: 1 },
                uuid: "fff0".into(),
                primary: true,
                characteristics: vec![CharacteristicNode {
                    id: characteristic_id,
                    uuid: "fff1".into(),
                    instance: 10,
                    properties: mapper::properties(0x1a),
                    descriptors: Vec::new(),
                }],
            }],
        });
        link.refreshing_gatt = Some(CommandId { value: 90 });
        // Pre-existing queued RSSI stays queued while refresh runs, without dispatching early.
        link.io
            .try_push_back(Io::Rssi {
                command: CommandId { value: 2 },
            })
            .unwrap();
        state.insert_link(connection_id.value, link);
    });

    // While `refreshing_gatt` is active, discovery, concurrent refresh, and session-bound I/O
    // are all rejected at dispatch and `take_next_to_dispatch` remains fenced.
    assert!(matches!(
        gate.dispatch(DiscoverGattCommand {
            command_id: CommandId { value: 3 },
            connection_id,
            gatt_session_id: GattSessionId { value: 6 },
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(matches!(
        gate.dispatch(RefreshGattCacheCommand {
            command_id: CommandId { value: 4 },
            connection_id,
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(matches!(
        gate.dispatch(ReadCharacteristicCommand {
            command_id: CommandId { value: 5 },
            connection_id,
            gatt_session_id,
            characteristic_id,
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(
        backend
            .shared
            .act(|state, _| take_next_to_dispatch(state, connection_id.value))
            .is_none()
    );

    // Cancelling the in-flight refresh command must report NotCancellable, not NotInFlight.
    let (outcome, _) = backend
        .shared
        .act(|state, events| crate::io::cancel_queued(state, CommandId { value: 90 }, events));
    assert_eq!(outcome, CancelOutcome::NotCancellable);

    // Clearing `refreshing_gatt` lifts the fence so queued link-level RSSI dispatches cleanly.
    backend.shared.act(|state, _| {
        state
            .links
            .get_mut(&connection_id.value)
            .unwrap()
            .refreshing_gatt = None;
        let dispatched = take_next_to_dispatch(state, connection_id.value).unwrap();
        assert_eq!(dispatched.call, IoNativeCall::Rssi);
        let _ = state.take_disposal();
    });
}

#[test]
fn a_concurrent_connection_priority_request_is_rejected_before_jni() {
    use super::*;

    let (backend, _sink, gate) = test_backend();
    let connection_id = ConnectionId { value: 12 };
    backend.shared.act(|state, _| {
        state.initialized = true;
        let peer = state.peripheral_id("AA:BB:CC:DD:EE:12").unwrap();
        let mut link = Link::new(
            ClientId(3),
            peer,
            CommandId { value: 1 },
            "AA:BB:CC:DD:EE:12".to_owned(),
        );
        link.phase = LinkPhase::Connected;
        link.connect_command = None;
        link.pending_priority = Some(CommandId { value: 90 });
        state.insert_link(connection_id.value, link);
    });

    // A second priority request on the same link is refused at dispatch, before any JNI call.
    assert!(matches!(
        gate.dispatch(bleng_core::SetConnectionPriorityCommand {
            command_id: CommandId { value: 4 },
            connection_id,
            priority: bleng_core::ConnectionPriority::High,
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    let (outcome, _) = backend
        .shared
        .act(|state, events| crate::io::cancel_queued(state, CommandId { value: 90 }, events));
    assert_eq!(outcome, CancelOutcome::NotCancellable);
    let _ = backend.shared.lock().take_disposal();
}

#[test]
fn link_has_undispatched_work_detects_deferred_pending_discovery_when_io_empty() {
    use super::*;
    use crate::link::{PendingDiscovery, take_pending_discovery_to_dispatch};
    use bleng_core::GattSessionId;

    let (backend, _sink, _gate) = test_backend();
    let connection_id = ConnectionId { value: 11 };
    backend.shared.act(|state, _| {
        state.initialized = true;
        let peer = state.peripheral_id("AA:BB:CC:DD:EE:11").unwrap();
        let mut link = Link::new(
            ClientId(2),
            peer,
            CommandId { value: 1 },
            "AA:BB:CC:DD:EE:11".to_owned(),
        );
        link.phase = LinkPhase::Connected;
        link.connect_command = None;
        link.refreshing_gatt = Some(CommandId { value: 91 });
        link.pending_discovery = Some(PendingDiscovery {
            command: CommandId { value: 7 },
            session: GattSessionId { value: 3 },
            dispatched: false,
        });
        assert!(!link.io.has_pending());
        assert!(link.has_undispatched_work());
        state.insert_link(connection_id.value, link);

        // While refreshing_gatt is true, discovery remains fenced.
        assert!(take_pending_discovery_to_dispatch(state, connection_id.value).is_none());

        // Clearing refreshing_gatt allows `has_undispatched_work()` -> `take_pending_discovery_to_dispatch`.
        state
            .links
            .get_mut(&connection_id.value)
            .unwrap()
            .refreshing_gatt = None;
        assert!(state.links[&connection_id.value].has_undispatched_work());
        assert_eq!(
            take_pending_discovery_to_dispatch(state, connection_id.value),
            Some((ClientId(2), CommandId { value: 7 }))
        );
        assert!(!state.links[&connection_id.value].has_undispatched_work());
        let _ = state.take_disposal();
    });
}

#[test]
fn retire_create_bond_for_link_only_retires_matching_connection_create_bond() {
    use crate::bond::{BondRequestKind, PendingBond};
    use crate::io::NativeAction;
    use bleng_core::{BleErrorCategory, CommandId};

    let mut state = State::default();
    let address = "AA:BB:CC:DD:EE:22";
    state.pending_bonds.insert(
        address.to_owned(),
        PendingBond {
            command: CommandId { value: 41 },
            connection: 100,
            kind: BondRequestKind::Create,
            pin_token: 7,
            watchdog: bleng_backend_kit::timer::WatchdogSlot::default(),
        },
    );
    let err = bleng_backend_kit::event_error(BleErrorCategory::Connection, "link lost");
    let mut events = Vec::new();
    let mut actions = Vec::new();

    // A different connection id on the same address must NOT retire connection 100's CreateBond.
    state.retire_create_bond_for_link(address, 200, err.clone(), &mut events, &mut actions);
    assert!(state.pending_bonds.contains_key(address));
    assert!(events.is_empty());
    assert!(actions.is_empty());

    // The matching connection id retires CreateBond, clears its PIN, and unwatches bonds.
    state.retire_create_bond_for_link(address, 100, err.clone(), &mut events, &mut actions);
    assert!(!state.pending_bonds.contains_key(address));
    assert_eq!(events.len(), 1);
    assert!(matches!(
        actions.as_slice(),
        [
            NativeAction::ClearPendingPin { token: 7, .. },
            NativeAction::UnwatchBonds
        ]
    ));

    // RemoveBond on the matching connection id must stay pending (Android disconnects ACL first).
    state.pending_bonds.insert(
        address.to_owned(),
        PendingBond {
            command: CommandId { value: 42 },
            connection: 100,
            kind: BondRequestKind::Remove,
            pin_token: 8,
            watchdog: bleng_backend_kit::timer::WatchdogSlot::default(),
        },
    );
    events.clear();
    actions.clear();
    state.retire_create_bond_for_link(address, 100, err, &mut events, &mut actions);
    assert!(state.pending_bonds.contains_key(address));
    assert!(events.is_empty());
    assert!(actions.is_empty());
}

#[test]
fn recursive_command_gate_does_not_deadlock_against_concurrent_dispose_and_defers_lease() {
    use super::*;
    use bleng_core::BackendGate;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Barrier, mpsc};

    // 1. Recursive command_gate() re-entry while another thread blocks in command_gate.write()
    //    must NOT deadlock, and instance scoping must keep two backends independent.
    let (backend_a, _sink_a, _gate_a) = test_backend();
    let (backend_b, _sink_b, _gate_b) = test_backend();

    let entered_read = Arc::new(Barrier::new(2));
    let writer_started = Arc::new(AtomicBool::new(false));

    let outer = backend_a.lifetime.command_guard(&backend_a.shared);
    assert!(backend_a.lifetime.in_command_gate());
    assert!(
        !backend_b.lifetime.in_command_gate(),
        "command_gate TLS tracking must be scoped per AndroidBackend instance"
    );

    let b_writer = Arc::clone(&backend_a);
    let b_barrier = Arc::clone(&entered_read);
    let b_flag = Arc::clone(&writer_started);
    let (done_tx, done_rx) = mpsc::channel();
    let writer_thread = std::thread::spawn(move || {
        b_barrier.wait();
        b_flag.store(true, Ordering::Release);
        let _w = b_writer.lifetime.command_gate.write().unwrap();
        let _ = done_tx.send(());
    });

    entered_read.wait();
    // Give the writer thread time to park in `command_gate.write()`.
    std::thread::sleep(Duration::from_millis(30));
    assert!(writer_started.load(Ordering::Acquire));

    // Re-entering `command_guard()` on the same thread/instance must succeed immediately without
    // deadlocking against the parked writer.
    let inner = backend_a.lifetime.command_guard(&backend_a.shared);
    assert!(backend_a.lifetime.in_command_gate());
    drop(inner);
    assert!(backend_a.lifetime.in_command_gate());
    drop(outer);
    assert!(!backend_a.lifetime.in_command_gate());

    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("writer thread must acquire command_gate.write() once outer guard drops");
    writer_thread.join().unwrap();

    // 2. Re-entrant dispose_inner() called from inside `on_event` (while `command_gate` is held)
    //    must NOT release `ProcessLease` until the outer `CommandGateGuard` exits.
    static TEST_LEASE: AtomicBool = AtomicBool::new(false);
    let lease = ProcessLease::acquire(&TEST_LEASE, "busy").expect("acquire test lease");
    let backend = Arc::new(AndroidBackend {
        shared: Arc::new(Shared::new(State::default())),
        timers: TimerService::start(|_, _| {}).unwrap(),
        lifetime: SeamLifetime::new(Some(lease)),
    });

    let lease_held_during_reentrant_callback = Arc::new(AtomicBool::new(false));
    struct ReentrantDisposeSink {
        backend: Arc<AndroidBackend>,
        observed_held: Arc<AtomicBool>,
    }
    impl bleng_core::BleEventSink for ReentrantDisposeSink {
        fn on_event(&self, _event: BleEvent) -> Result<(), bleng_core::EventSinkError> {
            self.backend.dispose().expect("reentrant dispose");
            // While still inside the outer command_gate, ProcessLease must STILL be held!
            self.observed_held
                .store(TEST_LEASE.load(Ordering::Acquire), Ordering::Release);
            Ok(())
        }
    }
    let sink = Arc::new(ReentrantDisposeSink {
        backend: Arc::clone(&backend),
        observed_held: Arc::clone(&lease_held_during_reentrant_callback),
    });
    let gate = BackendGate::new(backend.clone(), sink).unwrap();
    backend.shared.act(|state, _| {
        state.initialized = true;
        let peer = state.peripheral_id("AA:BB:CC:DD:EE:99").unwrap();
        let mut link = Link::new(ClientId(7), peer, 1.into(), "AA:BB:CC:DD:EE:99".to_owned());
        link.phase = LinkPhase::Connected;
        link.connect_command = None;
        state.insert_link(9, link);
    });
    // Querying cached MTU emits MtuRead + CommandCompleted synchronously inside `command_gate`.
    gate.dispatch(MtuCommand {
        command_id: 2.into(),
        connection_id: 9.into(),
        request: None,
    })
    .unwrap();
    assert!(
        lease_held_during_reentrant_callback.load(Ordering::Acquire),
        "ProcessLease must remain held while outer command_gate is active"
    );
    assert!(
        !TEST_LEASE.load(Ordering::Acquire),
        "ProcessLease must be released once outer command_gate exits"
    );

    // 3. Re-entrant scan_gate() on the same thread must not self-deadlock, and two instances
    //    must stay independent.
    let outer_scan = backend_a.lifetime.scan_guard(&backend_a.shared);
    assert!(backend_a.lifetime.in_scan_gate());
    assert!(!backend_b.lifetime.in_scan_gate());
    let inner_scan = backend_a.lifetime.scan_guard(&backend_a.shared);
    assert!(backend_a.lifetime.in_scan_gate());
    drop(inner_scan);
    assert!(backend_a.lifetime.in_scan_gate());
    drop(outer_scan);
    assert!(!backend_a.lifetime.in_scan_gate());

    // 4. Repeat non-reentrant dispose() after a re-entrant dispose() must block until the outer
    //    command guard exits and ProcessLease is actually released.
    static REPEAT_LEASE: AtomicBool = AtomicBool::new(false);
    let repeat_lease = ProcessLease::acquire(&REPEAT_LEASE, "busy").expect("acquire repeat lease");
    let repeat_backend = Arc::new(AndroidBackend {
        shared: Arc::new(Shared::new(State::default())),
        timers: TimerService::start(|_, _| {}).unwrap(),
        lifetime: SeamLifetime::new(Some(repeat_lease)),
    });
    let cmd_guard = repeat_backend
        .lifetime
        .command_guard(&repeat_backend.shared);
    repeat_backend.dispose().expect("re-entrant dispose");
    assert!(
        REPEAT_LEASE.load(Ordering::Acquire),
        "re-entrant dispose must defer ProcessLease release while command_gate is held"
    );
    let ext_backend = Arc::clone(&repeat_backend);
    let (ext_tx, ext_rx) = mpsc::channel();
    let ext_thread = std::thread::spawn(move || {
        ext_backend.dispose().expect("external repeat dispose");
        // Immediately acquiring the same lease flag after non-reentrant dispose() MUST succeed.
        let reacquired = ProcessLease::acquire(&REPEAT_LEASE, "still held")
            .expect("ProcessLease must be released before non-reentrant dispose returns");
        drop(reacquired);
        ext_tx.send(()).unwrap();
    });
    assert!(
        ext_rx.recv_timeout(Duration::from_millis(60)).is_err(),
        "non-reentrant repeat dispose() must wait while command_gate is still active"
    );
    drop(cmd_guard);
    ext_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("non-reentrant repeat dispose() must complete once command_gate drops");
    ext_thread.join().unwrap();

    // 5. Re-entrant dispose() from `bleng-watchdogs` must NOT release ProcessLease before a
    //    non-reentrant dispose() joins the watchdog thread.
    static WATCHDOG_LEASE: AtomicBool = AtomicBool::new(false);
    let wd_lease = ProcessLease::acquire(&WATCHDOG_LEASE, "busy").expect("acquire wd lease");
    let wd_disposed_tx_slot = Arc::new(Mutex::new(None::<mpsc::Sender<()>>));
    let wd_release_rx_slot = Arc::new(Mutex::new(None::<mpsc::Receiver<()>>));
    let wd_backend_slot: Arc<Mutex<Option<Arc<AndroidBackend>>>> = Arc::new(Mutex::new(None));
    let wd_held_in_cb = Arc::new(AtomicBool::new(false));
    let cb_disposed = Arc::clone(&wd_disposed_tx_slot);
    let cb_release = Arc::clone(&wd_release_rx_slot);
    let cb_backend = Arc::clone(&wd_backend_slot);
    let cb_held = Arc::clone(&wd_held_in_cb);
    let wd_timers = TimerService::start(move |_, _| {
        let backend = cb_backend.lock().unwrap().clone().expect("backend set");
        backend.dispose().expect("reentrant watchdog dispose");
        cb_held.store(WATCHDOG_LEASE.load(Ordering::Acquire), Ordering::Release);
        if let Some(tx) = cb_disposed.lock().unwrap().take() {
            let _ = tx.send(());
        }
        if let Some(rx) = cb_release.lock().unwrap().take() {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
    })
    .unwrap();
    let wd_handle = wd_timers.handle();
    let wd_backend = Arc::new(AndroidBackend {
        shared: Arc::new(Shared::new(State::default())),
        timers: wd_timers,
        lifetime: SeamLifetime::new(Some(wd_lease)),
    });
    *wd_backend_slot.lock().unwrap() = Some(Arc::clone(&wd_backend));
    let (wd_disp_tx, wd_disp_rx) = mpsc::channel();
    let (wd_rel_tx, wd_rel_rx) = mpsc::channel();
    *wd_disposed_tx_slot.lock().unwrap() = Some(wd_disp_tx);
    *wd_release_rx_slot.lock().unwrap() = Some(wd_rel_rx);
    wd_handle.arm(Instant::now() + Duration::from_millis(1), 1, 1);
    wd_disp_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        wd_held_in_cb.load(Ordering::Acquire),
        "re-entrant watchdog dispose() must NOT release ProcessLease while watchdog thread runs"
    );
    assert!(WATCHDOG_LEASE.load(Ordering::Acquire));
    wd_rel_tx.send(()).unwrap();
    wd_backend.dispose().expect("external watchdog dispose");
    assert!(
        !WATCHDOG_LEASE.load(Ordering::Acquire),
        "external dispose() must release ProcessLease after joining watchdog thread"
    );
    *wd_backend_slot.lock().unwrap() = None;

    let _ = backend_a.shared.lock().take_disposal();
    let _ = backend_b.shared.lock().take_disposal();
}
