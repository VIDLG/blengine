//! The waiter describes a command. Its stream describes a route which may already
//! have ended by the time the caller collects that command result.
use super::super::super::{lost, notification, notification_state, notification_success};
use super::{
    BlengActor, CommandRoute, Input::*, ResultReceiver, WaiterError, cancel, control, failure,
    fixture, invalidated, orders, ready_gatt, terminal,
};
use crate::{
    lanes::{
        NotificationDelivery, NotificationDeliveryError, NotificationEnd, NotificationEvent,
        NotificationSource,
    },
    runtime::{OperationSubmission, StartFailureTarget},
    waiter::WaiterSender,
};
use bleng_core::{
    BleErrorCategory, BleEvent, CommandId, NotificationEndReason, NotificationModeRequest,
    SubscriptionId,
};
use std::{
    future::Future,
    pin::pin,
    sync::{Arc, Weak},
    task::{Context, Poll, Waker},
};

pub(super) fn transition(
    actor: &mut BlengActor,
    disabling: bool,
) -> (CommandId, ResultReceiver, Arc<NotificationDelivery>) {
    ready_gatt(actor);
    let source = NotificationSource {
        connection: 10.into(),
        session: 30.into(),
        characteristic: 40.into(),
    };
    let route = CommandRoute::Connection {
        connection_id: source.connection,
    };
    let id = actor.observations.allocate_test_command_id().unwrap();
    let lane = Arc::new(NotificationDelivery::new(id, source));
    actor.observations.install_notification_for_test(&lane);
    let (tx, mut rx) = WaiterSender::new();
    let submission = OperationSubmission::<SubscriptionId>::new(id, tx, true);
    submission.attach_start_target(Arc::downgrade(&lane) as Weak<dyn StartFailureTarget>);
    actor.register_operation_waiter(&submission, route).unwrap();
    assert!(submission.try_claim());
    actor.reservations.reserve_notification_enable(
        20.into(),
        id,
        50.into(),
        source.session,
        source.characteristic,
        NotificationModeRequest::PlatformDefault,
    );
    submission.observe_completion(actor.reservations.attach_completion_observer(id));
    if !disabling {
        return (id, rx, lane);
    }
    actor.handle_dispatch_result(id, Ok(()));
    actor.handle_ingress_event(notification_state(id, false));
    actor.handle_ingress_event(terminal(id));
    assert_eq!(rx.try_recv(), Ok(Ok(notification_success(false))));
    assert!(
        actor
            .validate_notification_disable(10.into(), 30.into(), 50.into())
            .is_ok()
    );
    let (id, rx) = actor.register_waiter(route).unwrap();
    actor
        .reservations
        .reserve_notification_disable(20.into(), id, 50.into());
    actor.reservations.attach_completion_observer(id);
    (id, rx, lane)
}

fn stale(actor: &mut BlengActor) {
    let mut event = notification(10.into());
    if let BleEvent::NotificationReceived {
        gatt_session_id,
        subscription_id,
        ..
    } = &mut event
    {
        *gatt_session_id = 29.into();
        *subscription_id = 49.into();
    }
    actor.handle_ingress_event(event);
}

fn assert_end(
    actor: &mut BlengActor,
    lane: &NotificationDelivery,
    reason: NotificationEndReason,
    trace: &[super::Input],
) {
    // A value queued behind teardown must neither leak through nor replace the terminal.
    actor.handle_ingress_event(notification(10.into()));
    for _ in 0..2 {
        let mut pull = pin!(lane.next_event());
        assert_eq!(
            pull.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Ok(NotificationEvent::Ended(NotificationEnd { reason }))),
            "{trace:?}"
        );
    }
}

fn assert_retired(actor: &BlengActor, disconnect: bool, trace: &[super::Input]) {
    let disable = actor.validate_notification_disable(10.into(), 30.into(), 50.into());
    let discover = actor.validate_gatt_discovery(10.into());
    if disconnect {
        assert_eq!(disable, Err(WaiterError::ConnectionNotActive), "{trace:?}");
        assert_eq!(discover, Err(WaiterError::ConnectionNotActive), "{trace:?}");
    } else {
        assert_eq!(
            disable,
            Err(WaiterError::SubscriptionNotActive),
            "{trace:?}"
        );
        assert_eq!(discover, Ok(20.into()), "{trace:?}");
        super::assert_access(actor, 30, false, trace);
    }
}

#[test]
fn enumerated_subscription_dispatch_and_teardown() {
    let mut count = 0;
    for disabling in [false, true] {
        for disconnect in [false, true] {
            for trace in orders(vec![Dispatch, Domain, Terminal, Invalidate, Late]) {
                let before = trace.split(|s| *s == Invalidate).next().unwrap();
                let native_done = before.contains(&Domain) && before.contains(&Terminal);
                // A disconnect can interrupt the operation. Service Changed follows
                // native settlement, but can still beat the dispatch acknowledgement.
                if !disconnect && !native_done {
                    continue;
                }
                count += 1;
                let (mut actor, _events, lifecycle) = fixture();
                let (id, mut rx, lane) = transition(&mut actor, disabling);
                for (i, step) in trace.iter().enumerate() {
                    match step {
                        Dispatch => actor.handle_dispatch_result(id, Ok(())),
                        Domain => actor.handle_ingress_event(notification_state(id, disabling)),
                        Terminal => actor.handle_ingress_event(terminal(id)),
                        Invalidate if disconnect => actor.handle_ingress_event(lost(10.into())),
                        Invalidate => actor.handle_ingress_event(invalidated(30)),
                        Late => stale(&mut actor),
                        Reply => unreachable!(),
                    }
                    let prefix = &trace[..=i];
                    let settled = prefix.contains(&Dispatch)
                        && ((prefix.contains(&Domain) && prefix.contains(&Terminal))
                            || (disconnect && prefix.contains(&Invalidate)));
                    assert_eq!(actor.waiters.contains(id), !settled, "{prefix:?}");
                    assert_eq!(
                        actor.reservations.completion_observer(id).is_some(),
                        !settled,
                        "{prefix:?}"
                    );
                }
                let expected = if native_done {
                    Ok(notification_success(disabling))
                } else {
                    Err(WaiterError::Disconnected)
                };
                assert_eq!(
                    rx.try_recv(),
                    Ok(expected),
                    "disabling={disabling} {trace:?}"
                );
                let reason = if disabling && before.contains(&Domain) {
                    NotificationEndReason::Disabled
                } else if disconnect {
                    NotificationEndReason::ConnectionClosed
                } else {
                    NotificationEndReason::GattInvalidated
                };
                assert_end(&mut actor, &lane, reason, &trace);
                assert_retired(&actor, disconnect, &trace);
                assert!(lifecycle.is_open());
            }
        }
    }
    assert_eq!(count, 320);
}

#[test]
fn enumerated_subscription_cancel_crossing_teardown() {
    let mut count = 0;
    for disconnect in [false, true] {
        for disabling in [false, true] {
            for accepted in [false, true] {
                let mut inputs = vec![Terminal, Reply, Invalidate, Late];
                if !accepted {
                    inputs.push(Domain);
                }
                for trace in orders(inputs) {
                    let before = trace.split(|s| *s == Invalidate).next().unwrap();
                    if !before.contains(&Terminal) || (!accepted && !before.contains(&Domain)) {
                        continue;
                    }
                    count += 1;
                    let (mut actor, _events, lifecycle) = fixture();
                    let (id, mut rx, lane) = transition(&mut actor, disabling);
                    actor.handle_dispatch_result(id, Ok(()));
                    let receipt = cancel(&mut actor, id);
                    for (i, input) in trace.iter().enumerate() {
                        match input {
                            Domain => actor.handle_ingress_event(notification_state(id, disabling)),
                            Terminal if accepted => {
                                let mut error = failure();
                                error.category = BleErrorCategory::Cancelled;
                                actor.handle_ingress_event(BleEvent::CommandCompleted {
                                    command_id: id,
                                    error: Some(error),
                                });
                            }
                            Terminal => actor.handle_ingress_event(terminal(id)),
                            Reply => actor.handle_cancellation_result(id, control(id, accepted)),
                            Invalidate if disconnect => actor.handle_ingress_event(lost(10.into())),
                            Invalidate => actor.handle_ingress_event(invalidated(30)),
                            Late => stale(&mut actor),
                            Dispatch => unreachable!(),
                        }
                        let prefix = &trace[..=i];
                        let answered = prefix.contains(&Reply);
                        let done = answered
                            && prefix.contains(&Terminal)
                            && (accepted || prefix.contains(&Domain));
                        assert_eq!(
                            actor.waiters.contains(id),
                            !(done || (accepted && answered)),
                            "{prefix:?}"
                        );
                        assert_eq!(
                            actor.reservations.completion_observer(id).is_some(),
                            !done,
                            "{prefix:?}"
                        );
                    }
                    assert_eq!(*receipt.borrow(), Some(control(id, accepted)));
                    let expected = if accepted {
                        Err(WaiterError::Cancelled)
                    } else {
                        Ok(notification_success(disabling))
                    };
                    assert_eq!(rx.try_recv(), Ok(expected), "{trace:?}");
                    if accepted && !disabling {
                        let mut pull = pin!(lane.next_event());
                        assert_eq!(
                            pull.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                            Poll::Ready(Err(NotificationDeliveryError::StartFailed)),
                            "{trace:?}"
                        );
                    } else {
                        let reason = if disabling && !accepted {
                            NotificationEndReason::Disabled
                        } else if disconnect {
                            NotificationEndReason::ConnectionClosed
                        } else {
                            NotificationEndReason::GattInvalidated
                        };
                        assert_end(&mut actor, &lane, reason, &trace);
                    }
                    assert_retired(&actor, disconnect, &trace);
                    assert!(lifecycle.is_open());
                }
            }
        }
    }
    assert_eq!(count, 208);
}
