//! Both links use characteristic 40 for notifications and 602 for reads.
//! Move the two independent A boundaries through the eight B callbacks.
use super::super::super::{
    connected, drain, lost, notification, notification_state, notification_success, read,
    reserve_connect, reserve_read,
};
use super::{
    BlengActor, CommandRoute, GattAccess, WaiterError, WaiterSuccess, cancel, control, database,
    failure, fixture, invalidated, permutations, subscription_model, terminal,
};
use crate::lanes::{NotificationDelivery, NotificationEvent, NotificationSource};
use bleng_core::{
    BleErrorCategory, BleEvent, NotificationEndReason, NotificationMode, NotificationModeRequest,
    NotificationState,
};
use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Io {
    Read,
    Written,
    ReadDone,
    WriteDone,
}
use Io::*;

#[derive(Debug)]
struct Trace {
    reply: usize,
    end: usize,
    cancelled: bool,
    disconnect: bool,
    io: [Io; 4],
}

fn pull(lane: &NotificationDelivery) -> NotificationEvent {
    let mut next = pin!(lane.next_event());
    let Poll::Ready(Ok(event)) = next.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("expected immediately observable lane evidence");
    };
    event
}

fn active_subscription(
    actor: &mut BlengActor,
) -> (bleng_core::CommandId, Arc<NotificationDelivery>) {
    let (enable, mut enabled, lane) = subscription_model::transition(actor, false);
    actor.handle_dispatch_result(enable, Ok(()));
    actor.handle_ingress_event(notification_state(enable, false));
    actor.handle_ingress_event(terminal(enable));
    assert_eq!(enabled.try_recv(), Ok(Ok(notification_success(false))));
    (enable, lane)
}

#[test]
fn notification_publication_respects_invalidation_behind_sibling_read() {
    for reject in [false, true] {
        for value_first in [false, true] {
            let (mut actor, _events, lifecycle) = fixture();
            let (_, lane) = active_subscription(&mut actor);

            let connection_id = 10.into();
            let peer = actor
                .validate_gatt_access(
                    connection_id,
                    30.into(),
                    602.into(),
                    GattAccess::Read(bleng_core::ValueCallbackMode::Exclusive),
                )
                .unwrap();
            let (id, mut result) = actor
                .register_waiter(CommandRoute::Connection { connection_id })
                .unwrap();
            actor
                .reservations
                .reserve_read(peer, id, 30.into(), 602.into());
            if !reject {
                actor.handle_ingress_event(read(id, 602));
                actor.handle_ingress_event(terminal(id));
            }
            let mut inputs = [invalidated(30), notification(connection_id)];
            if value_first {
                inputs.reverse();
            }
            for event in inputs {
                actor.handle_ingress_event(event);
            }
            if value_first {
                assert_eq!(pull(&lane), NotificationEvent::Value { value: vec![9] });
            }
            assert!(
                pin!(lane.next_event())
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
            if reject {
                let error = bleng_core::CommandDispatchError::InvalidState {
                    detail: "session invalidated".into(),
                };
                actor.handle_dispatch_result(id, Err(error.clone()));
                assert_eq!(
                    result.try_recv(),
                    Ok(Err(WaiterError::DispatchRejected(error)))
                );
            } else {
                actor.handle_dispatch_result(id, Ok(()));
                assert!(matches!(
                    result.try_recv(),
                    Ok(Ok(WaiterSuccess::CharacteristicRead { .. }))
                ));
            }
            assert!(
                matches!(pull(&lane), NotificationEvent::Ended(end) if end.reason == NotificationEndReason::GattInvalidated)
            );
            assert_eq!(actor.validate_gatt_discovery(connection_id), Ok(peer));
            assert!(lifecycle.is_open());
        }
    }
}

#[test]
fn invalidation_fifo_keeps_subscription_rejection_and_capacity_scoped() {
    for (own_value, count) in [(false, 63), (true, 1), (false, 64)] {
        let (mut actor, mut events, lifecycle) = fixture();
        let (_, lane) = active_subscription(&mut actor);
        let connection_id = 10.into();
        let peer = actor
            .validate_notification_enable(connection_id, 30.into(), 602.into())
            .unwrap();
        let (id, mut result) = actor
            .register_waiter(CommandRoute::Connection { connection_id })
            .unwrap();
        actor.reservations.reserve_notification_enable(
            peer,
            id,
            51.into(),
            30.into(),
            602.into(),
            NotificationModeRequest::PlatformDefault,
        );
        drain(&mut events);
        actor.handle_ingress_event(invalidated(30));
        let pending_value = |characteristic_id| BleEvent::NotificationReceived {
            connection_id,
            gatt_session_id: 30.into(),
            subscription_id: 51.into(),
            characteristic_id,
            value: vec![1],
        };
        let unrelated = [notification(11.into()), pending_value(40.into())];
        for event in &unrelated {
            actor.handle_ingress_event(event.clone());
        }
        assert_eq!(drain(&mut events), unrelated);
        let value = if own_value {
            pending_value(602.into())
        } else {
            notification(connection_id)
        };
        for _ in 0..count {
            assert!(lifecycle.is_open());
            actor.handle_ingress_event(value.clone());
        }
        assert!(drain(&mut events).is_empty());
        if count == 64 {
            assert!(
                !lifecycle.is_open(),
                "invalidation plus 64 values must overflow"
            );
            continue;
        }
        assert!(lifecycle.is_open());
        let error = bleng_core::CommandDispatchError::Closed;
        actor.handle_dispatch_result(id, Err(error.clone()));
        assert_eq!(
            result.try_recv(),
            Ok(Err(WaiterError::DispatchRejected(error)))
        );
        if own_value {
            assert!(!lifecycle.is_open(), "own data contradicts rejection");
        } else {
            assert!(lifecycle.is_open());
            let mut expected = vec![invalidated(30)];
            expected.extend(vec![value; count]);
            assert_eq!(drain(&mut events), expected);
            assert_eq!(
                lane.native_end_reason(),
                Some(NotificationEndReason::GattInvalidated)
            );
            assert_eq!(lane.snapshot().queued_values, 0);
        }
    }
}

fn run(trace: &Trace) {
    let (mut actor, _events, lifecycle) = fixture();
    let (enable, lane_a) = active_subscription(&mut actor);
    let (a, mut result_a) = reserve_read(&mut actor, 602);
    actor.reservations.attach_completion_observer(a);
    let receipt = cancel(&mut actor, a);

    let mut slot = 0;
    let mut checkpoint = |actor: &mut BlengActor| {
        if slot == trace.reply {
            actor.handle_cancellation_result(a, control(a, trace.cancelled));
        }
        if slot == trace.end {
            if trace.cancelled {
                let mut error = failure();
                error.category = BleErrorCategory::Cancelled;
                actor.handle_ingress_event(BleEvent::CommandCompleted {
                    command_id: a,
                    error: Some(error),
                });
            } else {
                actor.handle_ingress_event(read(a, 602));
                actor.handle_ingress_event(terminal(a));
            }
            actor.handle_ingress_event(if trace.disconnect {
                lost(10.into())
            } else {
                invalidated(30)
            });
        }
        if slot == trace.end.max(trace.reply) {
            // Retired A callbacks still carry their original identities and payloads.
            actor.handle_ingress_event(read(a, 602));
            actor.handle_ingress_event(terminal(a));
            actor.handle_ingress_event(notification(10.into()));
            actor.handle_ingress_event(notification_state(enable, false));
        }
        assert!(lifecycle.is_open(), "{trace:?} at {slot}");
        slot += 1;
    };

    exercise_b(&mut actor, trace, &mut checkpoint);
    assert_eq!(*receipt.borrow(), Some(control(a, trace.cancelled)));
    let expected = if trace.cancelled {
        Err(WaiterError::Cancelled)
    } else {
        Ok(WaiterSuccess::CharacteristicRead {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            characteristic_id: 602.into(),
            value: vec![1],
        })
    };
    assert_eq!(result_a.try_recv(), Ok(expected), "{trace:?}");
    let reason = if trace.disconnect {
        NotificationEndReason::ConnectionClosed
    } else {
        NotificationEndReason::GattInvalidated
    };
    assert!(
        matches!(pull(&lane_a), NotificationEvent::Ended(end) if end.reason == reason),
        "{trace:?}"
    );
    assert!(lifecycle.is_open());
}

fn exercise_b(actor: &mut BlengActor, trace: &Trace, mut checkpoint: impl FnMut(&mut BlengActor)) {
    let (connect, mut connection) = reserve_connect(actor, 21, 11);
    let b = 11.into();
    actor.handle_ingress_event(connected(connect, b));
    actor.handle_ingress_event(terminal(connect));
    assert_eq!(connection.try_recv(), Ok(Ok(WaiterSuccess::Connected(b))));
    let route = CommandRoute::Connection { connection_id: b };
    let session = 31.into();
    let (discover, mut discovery) = actor.register_waiter(route).unwrap();
    actor
        .reservations
        .reserve_gatt_discovery(21.into(), discover, session, None);
    let mut db = database(31);
    db.connection_id = b;
    db.services[0].characteristics[0]
        .properties
        .writable_with_response = true;
    checkpoint(actor);
    actor.handle_ingress_event(BleEvent::GattDiscovered {
        command_id: discover,
        database: db.clone(),
    });
    checkpoint(actor);
    assert!(actor.waiters.contains(discover), "{trace:?}");
    actor.handle_dispatch_result(discover, Ok(()));
    actor.handle_ingress_event(terminal(discover));
    assert_eq!(
        discovery.try_recv(),
        Ok(Ok(WaiterSuccess::GattDiscovered(db))),
        "{trace:?}"
    );

    let attr = 40.into();
    let sub = 51.into();
    let peer = actor
        .validate_notification_enable(b, session, attr)
        .unwrap();
    let (subscribe, mut subscription) = actor.register_waiter(route).unwrap();
    let lane = Arc::new(NotificationDelivery::new(
        subscribe,
        NotificationSource {
            connection: b,
            session,
            characteristic: attr,
        },
    ));
    actor.observations.install_notification_for_test(&lane);
    actor.reservations.reserve_notification_enable(
        peer,
        subscribe,
        sub,
        session,
        attr,
        NotificationModeRequest::PlatformDefault,
    );
    actor.handle_dispatch_result(subscribe, Ok(()));
    checkpoint(actor);
    actor.handle_ingress_event(terminal(subscribe));
    checkpoint(actor);
    assert!(actor.waiters.contains(subscribe), "{trace:?}");
    let mode = Some(NotificationMode::Notification);
    actor.handle_ingress_event(BleEvent::NotificationStateChanged {
        command_id: subscribe,
        connection_id: b,
        gatt_session_id: session,
        subscription_id: sub,
        characteristic_id: attr,
        state: NotificationState::Enabled { actual_mode: mode },
    });
    assert_eq!(
        subscription.try_recv(),
        Ok(Ok(WaiterSuccess::NotificationsEnabled {
            connection_id: b,
            gatt_session_id: session,
            subscription_id: sub,
            characteristic_id: attr,
            actual_mode: mode,
        })),
        "{trace:?}"
    );

    let target = 602.into();
    let peer = actor
        .validate_gatt_access(
            b,
            session,
            target,
            GattAccess::Read(bleng_core::ValueCallbackMode::Exclusive),
        )
        .unwrap();
    let (r, mut read_b) = actor.register_waiter(route).unwrap();
    actor.reservations.reserve_read(peer, r, session, target);
    actor.handle_dispatch_result(r, Ok(()));
    let peer = actor
        .validate_gatt_access(b, session, attr, GattAccess::Write)
        .unwrap();
    let (w, mut write_b) = actor.register_waiter(route).unwrap();
    actor.reservations.reserve_write(peer, w, session, attr);
    actor.handle_dispatch_result(w, Ok(()));
    let check_value = |actor: &mut BlengActor, marker| {
        let value = vec![0xb0, marker];
        actor.handle_ingress_event(BleEvent::NotificationReceived {
            connection_id: b,
            gatt_session_id: session,
            subscription_id: sub,
            characteristic_id: attr,
            value: value.clone(),
        });
        assert_eq!(
            pull(&lane),
            NotificationEvent::Value { value },
            "{trace:?} at {marker}"
        );
    };
    for i in 0..=trace.io.len() {
        checkpoint(actor);
        let prefix = &trace.io[..i];
        for (cmd, domain, done) in [(r, Read, ReadDone), (w, Written, WriteDone)] {
            let pending = !(prefix.contains(&domain) && prefix.contains(&done));
            assert_eq!(actor.waiters.contains(cmd), pending, "{trace:?} at {i}");
            assert_eq!(
                actor.reservations.completion_observer(cmd).is_some(),
                pending,
                "{trace:?} at {i}"
            );
        }
        // This must reach B immediately even if A still holds its publication FIFO.
        check_value(actor, i as u8);
        let Some(step) = trace.io.get(i) else { break };
        actor.handle_ingress_event(match step {
            Read => BleEvent::CharacteristicRead {
                command_id: r,
                connection_id: b,
                gatt_session_id: session,
                characteristic_id: target,
                value: vec![0xb1],
            },
            Written => BleEvent::CharacteristicWritten {
                command_id: w,
                connection_id: b,
                gatt_session_id: session,
                characteristic_id: attr,
            },
            ReadDone => terminal(r),
            WriteDone => terminal(w),
        });
    }
    assert_eq!(
        read_b.try_recv(),
        Ok(Ok(WaiterSuccess::CharacteristicRead {
            connection_id: b,
            gatt_session_id: session,
            characteristic_id: target,
            value: vec![0xb1],
        })),
        "{trace:?}"
    );
    assert_eq!(
        write_b.try_recv(),
        Ok(Ok(WaiterSuccess::CharacteristicWritten(b, session, attr))),
        "{trace:?}"
    );
    if !trace.disconnect {
        assert_eq!(
            actor.validate_gatt_access(
                10.into(),
                30.into(),
                target,
                GattAccess::Read(bleng_core::ValueCallbackMode::Exclusive)
            ),
            Err(WaiterError::GattNotReady)
        );
        assert_eq!(actor.validate_gatt_discovery(10.into()), Ok(20.into()));
        actor.handle_ingress_event(lost(10.into()));
    }
    assert_eq!(actor.require_peripheral_available(20.into()), Ok(()));
    check_value(actor, 5);
    assert_eq!(
        actor.validate_gatt_access(
            b,
            session,
            target,
            GattAccess::Read(bleng_core::ValueCallbackMode::Exclusive)
        ),
        Ok(peer)
    );
    assert_eq!(
        actor.validate_notification_disable(b, session, sub),
        Ok((21.into(), attr))
    );
    actor.handle_ingress_event(lost(b));
    assert!(
        matches!(pull(&lane), NotificationEvent::Ended(end) if end.reason == NotificationEndReason::ConnectionClosed)
    );
    assert_eq!(actor.live_commands_through(w), [0; 3], "{trace:?}");
    for peer in [20, 21] {
        assert_eq!(actor.require_peripheral_available(peer.into()), Ok(()));
    }
}

#[test]
fn enumerated_multi_link_gatt_isolation() {
    let mut orders = Vec::new();
    permutations(&mut [Read, Written, ReadDone, WriteDone], 0, &mut orders);
    let mut count = 0;
    for io in orders {
        let io = io.try_into().unwrap();
        for reply in 0..=8 {
            for end in 0..=8 {
                for cancelled in [false, true] {
                    for disconnect in [false, true] {
                        run(&Trace {
                            reply,
                            end,
                            cancelled,
                            disconnect,
                            io,
                        });
                        count += 1;
                    }
                }
            }
        }
    }
    assert_eq!(count, 7776);
}
