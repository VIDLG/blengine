//! Actor-level ordering regressions: publication may lag evidence, never teardown.
use super::BlengActor;
use crate::{
    runtime::{
        CommandRoute, RuntimeLifecycle, RuntimePhase,
        reservations::{CancellationDecision, CancellationStart, tests::CancellationReceiver},
    },
    waiter::{WaiterError, WaiterOutcome, WaiterSuccess},
};
use bleng_core::{
    BleEvent, CancelOutcome, CommandId, ConnectionId, ConnectionState, ConnectionStateResult,
    PeripheralId, ScanStopReason, ScanStopResult,
};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

#[path = "interleavings.rs"]
mod interleavings;

type ResultReceiver = oneshot::Receiver<WaiterOutcome>;

fn fixture() -> (BlengActor, mpsc::Receiver<BleEvent>, Arc<RuntimeLifecycle>) {
    let lifecycle = Arc::new(RuntimeLifecycle::new());
    let observations = Arc::new(crate::lanes::ObservationRouter::new());
    let rx = observations.take_test_event_rx();
    let (internal_tx, _) = mpsc::unbounded_channel();
    (
        BlengActor::new(
            observations,
            internal_tx,
            Arc::clone(&lifecycle),
            Arc::default(),
        ),
        rx,
        lifecycle,
    )
}

fn terminal(command_id: CommandId) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id,
        error: None,
    }
}

fn connected(command_id: CommandId, connection_id: ConnectionId) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: Some(command_id),
        connection_id,
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    }
}

fn lost(connection_id: ConnectionId) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: None,
        connection_id,
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        },
    }
}

fn stopped() -> BleEvent {
    BleEvent::ScanStopped {
        scan_id: 1.into(),
        result: ScanStopResult::Ok {
            reason: ScanStopReason::SystemSuspended,
        },
    }
}

fn notification(connection_id: ConnectionId) -> BleEvent {
    BleEvent::NotificationReceived {
        connection_id,
        gatt_session_id: 30.into(),
        subscription_id: 50.into(),
        characteristic_id: 40.into(),
        value: vec![9],
    }
}

fn read(command_id: CommandId, characteristic: u64) -> BleEvent {
    BleEvent::CharacteristicRead {
        command_id,
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        characteristic_id: characteristic.into(),
        value: vec![1],
    }
}

fn drain(rx: &mut mpsc::Receiver<BleEvent>) -> Vec<BleEvent> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

fn reserve_connect(
    actor: &mut BlengActor,
    peripheral: u64,
    connection: u64,
) -> (CommandId, ResultReceiver) {
    let (id, result) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: connection.into(),
        })
        .unwrap();
    actor.reservations.test_connections().reserve_connection(
        peripheral.into(),
        id,
        connection.into(),
    );
    actor.reservations.resolve_dispatch(id, &Ok(()));
    (id, result)
}

#[test]
fn connected_publication_requires_the_reserved_command_and_link() {
    for replay in [false, true] {
        for foreign_first in [true, false] {
            let (mut actor, mut events, lifecycle) = fixture();
            let (a, mut result_a) = reserve_connect(&mut actor, 20, 10);
            let (b, mut result_b) = actor
                .register_waiter(CommandRoute::Connection {
                    connection_id: 11.into(),
                })
                .unwrap();
            actor
                .reservations
                .reserve_connection(21.into(), b, 11.into());
            let lane_a = actor.observations.install_connection_for_test(a);
            let lane_b = actor.observations.install_connection_for_test(b);
            if !replay {
                actor.handle_dispatch_result(b, Ok(()));
            }
            let valid = connected(a, 10.into());
            if !foreign_first {
                actor.handle_ingress_event(valid.clone());
            }
            actor.handle_ingress_event(connected(a, 11.into()));
            if replay {
                actor.handle_dispatch_result(b, Ok(()));
            }
            if foreign_first {
                actor.handle_ingress_event(valid.clone());
            }
            actor.handle_ingress_event(terminal(a));
            actor.handle_ingress_event(connected(b, 11.into()));
            actor.handle_ingress_event(terminal(b));
            assert_eq!(
                result_a.try_recv(),
                Ok(Ok(WaiterSuccess::Connected(10.into())))
            );
            assert_eq!(
                result_b.try_recv(),
                Ok(Ok(WaiterSuccess::Connected(11.into())))
            );
            actor.handle_ingress_event(lost(11.into()));
            assert!(
                lane_a.is_connected(),
                "replay={replay}, foreign_first={foreign_first}"
            );
            assert!(!lane_b.is_connected());
            assert_eq!(actor.validate_gatt_discovery(10.into()), Ok(20.into()));
            assert_eq!(
                drain(&mut events),
                vec![
                    valid,
                    terminal(a),
                    connected(b, 11.into()),
                    terminal(b),
                    lost(11.into())
                ]
            );
            actor.handle_ingress_event(lost(10.into()));
            assert!(!lane_a.is_connected());
            assert!(lifecycle.is_open());
        }
    }
}

#[test]
fn foreign_connected_cannot_contradict_another_links_rejected_dispatch() {
    let (mut actor, mut events, lifecycle) = fixture();
    let (a, mut result_a) = reserve_connect(&mut actor, 20, 10);
    let (b, mut result_b) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 11.into(),
        })
        .unwrap();
    actor
        .reservations
        .reserve_connection(21.into(), b, 11.into());
    actor.handle_ingress_event(connected(a, 11.into()));
    let rejection = bleng_core::CommandDispatchError::InvalidState {
        detail: "second link rejected".into(),
    };
    actor.handle_dispatch_result(b, Err(rejection.clone()));
    assert!(lifecycle.is_open());
    assert_eq!(
        result_b.try_recv(),
        Ok(Err(WaiterError::DispatchRejected(rejection)))
    );
    actor.handle_ingress_event(connected(a, 10.into()));
    actor.handle_ingress_event(terminal(a));
    assert_eq!(
        result_a.try_recv(),
        Ok(Ok(WaiterSuccess::Connected(10.into())))
    );
    assert_eq!(
        drain(&mut events),
        vec![connected(a, 10.into()), terminal(a)]
    );
}

fn ready_connection(actor: &mut BlengActor) {
    let (id, mut result) = reserve_connect(actor, 20, 10);
    actor.handle_ingress_event(connected(id, 10.into()));
    actor.handle_ingress_event(terminal(id));
    assert_eq!(
        result.try_recv(),
        Ok(Ok(WaiterSuccess::Connected(10.into())))
    );
}

fn reserve_read(actor: &mut BlengActor, characteristic: u64) -> (CommandId, ResultReceiver) {
    let (id, result) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor.reservations.test_connections().reserve_read(
        20.into(),
        id,
        30.into(),
        characteristic.into(),
    );
    actor.reservations.resolve_dispatch(id, &Ok(()));
    (id, result)
}

fn cancel(actor: &mut BlengActor, command_id: CommandId) -> CancellationReceiver {
    let receipt = match actor.reservations.request_cancellation(command_id) {
        Some(CancellationDecision::Accepted(receipt)) => receipt,
        _ => panic!("cancellation must be admitted"),
    };
    assert!(
        actor
            .reservations
            .try_claim_cancellation_dispatch(command_id)
    );
    receipt
}

fn control(_command_id: CommandId, accepted: bool) -> Result<CancelOutcome, WaiterError> {
    if accepted {
        Ok(CancelOutcome::Requested)
    } else {
        Ok(CancelOutcome::AlreadyTerminal)
    }
}

fn notification_state(command_id: CommandId, disabling: bool) -> BleEvent {
    BleEvent::NotificationStateChanged {
        command_id,
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: 50.into(),
        characteristic_id: 40.into(),
        state: if disabling {
            bleng_core::NotificationState::Disabled
        } else {
            bleng_core::NotificationState::Enabled {
                actual_mode: Some(bleng_core::NotificationMode::Indication),
            }
        },
    }
}

fn resolve_notification_dispatch(
    actor: &mut BlengActor,
    command_id: CommandId,
    result: Result<(), bleng_core::CommandDispatchError>,
) {
    actor.handle_dispatch_result(command_id, result);
}

fn reserve_notification_transition(
    actor: &mut BlengActor,
    disabling: bool,
) -> (CommandId, ResultReceiver) {
    if disabling {
        let (enable, mut result) = reserve_notification_transition(actor, false);
        actor.handle_ingress_event(notification_state(enable, false));
        actor.handle_ingress_event(terminal(enable));
        resolve_notification_dispatch(actor, enable, Ok(()));
        assert_eq!(result.try_recv(), Ok(Ok(notification_success(false))));
    }
    let (id, result) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    if disabling {
        actor
            .reservations
            .test_connections()
            .reserve_notification_disable(20.into(), id, 50.into());
    } else {
        actor
            .reservations
            .test_connections()
            .reserve_notification_enable(
                20.into(),
                id,
                50.into(),
                30.into(),
                40.into(),
                bleng_core::NotificationModeRequest::PlatformDefault,
            );
    }
    (id, result)
}

fn notification_success(disabling: bool) -> WaiterSuccess {
    if disabling {
        WaiterSuccess::NotificationsDisabled(10.into(), 30.into(), 50.into(), 40.into())
    } else {
        WaiterSuccess::NotificationsEnabled {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: 50.into(),
            characteristic_id: 40.into(),
            actual_mode: Some(bleng_core::NotificationMode::Indication),
        }
    }
}

#[test]
fn notification_order_preserves_input_across_dispatch_ack_without_making_value_completion() {
    for disabling in [false, true] {
        for order in 0..4 {
            for before_ack in (0..=3).rev() {
                let (mut actor, mut rx, lifecycle) = fixture();
                ready_connection(&mut actor);
                let (id, mut result) = reserve_notification_transition(&mut actor, disabling);
                drain(&mut rx);
                let state = notification_state(id, disabling);
                let value = notification(10.into());
                // Preserve actual input order, including genuinely early native
                // values; do not manufacture a universal state-before-value rule.
                let events = match order {
                    0 => vec![state, terminal(id), value],
                    1 => vec![value, state, terminal(id)],
                    2 => vec![terminal(id), state, value],
                    _ => vec![state, value, terminal(id)],
                };
                for event in &events[..before_ack] {
                    actor.handle_ingress_event(event.clone());
                }
                assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
                resolve_notification_dispatch(&mut actor, id, Ok(()));
                let has_completion_evidence = |prefix: &[BleEvent]| {
                    prefix
                        .iter()
                        .any(|event| matches!(event, BleEvent::NotificationStateChanged { .. }))
                        && prefix
                            .iter()
                            .any(|event| matches!(event, BleEvent::CommandCompleted { .. }))
                };
                if !has_completion_evidence(&events[..before_ack]) {
                    assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
                }
                for (index, event) in events.iter().enumerate().skip(before_ack) {
                    actor.handle_ingress_event(event.clone());
                    if !has_completion_evidence(&events[..=index]) {
                        assert_eq!(
                            result.try_recv(),
                            Err(oneshot::error::TryRecvError::Empty),
                            "value must never complete the transition waiter"
                        );
                    }
                }
                assert_eq!(
                    drain(&mut rx),
                    events,
                    "disabling={disabling}, order={order}, before_ack={before_ack}: value must not overtake earlier transition evidence"
                );
                assert_eq!(result.try_recv(), Ok(Ok(notification_success(disabling))));
                assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Closed));
                assert!(lifecycle.is_open());
            }
        }
    }
}

#[test]
fn notification_order_rejected_dispatch_with_same_route_callbacks_is_fail_closed() {
    for disabling in [false, true] {
        for value_only in [true, false] {
            let (mut actor, mut rx, lifecycle) = fixture();
            ready_connection(&mut actor);
            let (id, mut result) = reserve_notification_transition(&mut actor, disabling);
            drain(&mut rx);
            if !value_only {
                actor.handle_ingress_event(notification_state(id, disabling));
                actor.handle_ingress_event(terminal(id));
            }
            let value = notification(10.into());
            actor.handle_ingress_event(value.clone());
            let error = bleng_core::CommandDispatchError::InvalidState {
                detail: "notification dispatch rejected after callback".into(),
            };
            resolve_notification_dispatch(&mut actor, id, Err(error.clone()));
            if disabling && value_only {
                // Disabling an already-active subscription does not contradict an in-flight
                // notification arriving before rejection; replay it and keep the runtime open.
                assert_eq!(
                    lifecycle.phase(),
                    RuntimePhase::Open,
                    "disabling=true, value_only=true: in-flight value on active subscription must not fault runtime"
                );
                assert_eq!(
                    drain(&mut rx),
                    vec![value],
                    "replayed in-flight value must be delivered in order"
                );
            } else {
                assert_eq!(
                    lifecycle.phase(),
                    RuntimePhase::Faulted,
                    "disabling={disabling}, value_only={value_only}: matching data cannot escape rejection reconciliation"
                );
                assert!(
                    drain(&mut rx).is_empty(),
                    "no callback from rejected transition may have escaped before the fault"
                );
            }
            assert_eq!(
                result.try_recv(),
                Ok(Err(WaiterError::DispatchRejected(error)))
            );
        }
    }
}

#[test]
fn notification_order_exact_route_gating_does_not_block_another_connection_or_subscription() {
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    let (id, mut result) = reserve_notification_transition(&mut actor, false);
    drain(&mut rx);
    let state = notification_state(id, false);
    let value = notification(10.into());
    actor.handle_ingress_event(state.clone());
    actor.handle_ingress_event(terminal(id));
    actor.handle_ingress_event(value.clone());
    let (other, mut other_result) = reserve_connect(&mut actor, 21, 11);
    let mut unrelated = vec![connected(other, 11.into()), terminal(other)];
    // Each route component is required independently, including the connection
    // on an event that otherwise names the pending subscription exactly.
    for component in 0..4 {
        let mut wrong_route = value.clone();
        if let BleEvent::NotificationReceived {
            connection_id,
            gatt_session_id,
            subscription_id,
            characteristic_id,
            ..
        } = &mut wrong_route
        {
            match component {
                0 => *connection_id = 11.into(),
                1 => *gatt_session_id = 31.into(),
                2 => *subscription_id = 51.into(),
                _ => *characteristic_id = 41.into(),
            }
        }
        unrelated.push(wrong_route);
    }
    for event in &unrelated {
        actor.handle_ingress_event(event.clone());
    }
    assert_eq!(
        drain(&mut rx),
        unrelated,
        "only the matching subscription waits for its dispatch result"
    );
    assert_eq!(
        other_result.try_recv(),
        Ok(Ok(WaiterSuccess::Connected(11.into())))
    );
    resolve_notification_dispatch(&mut actor, id, Ok(()));
    assert_eq!(drain(&mut rx), vec![state, terminal(id), value]);
    assert_eq!(result.try_recv(), Ok(Ok(notification_success(false))));
    assert!(lifecycle.is_open());
}

#[test]
fn notification_order_value_burst_isolates_overflow_without_faulting_runtime() {
    for disabling in [false, true] {
        let (mut actor, mut rx, lifecycle) = fixture();
        ready_connection(&mut actor);
        let (id, mut result) = reserve_notification_transition(&mut actor, disabling);
        drain(&mut rx);
        actor.handle_ingress_event(notification_state(id, disabling));
        actor.handle_ingress_event(terminal(id));
        for _ in 0..64 {
            actor.handle_ingress_event(notification(10.into()));
        }
        assert_eq!(
            lifecycle.phase(),
            RuntimePhase::Open,
            "a notification data burst during dispatch must stay isolated and never fault the runtime"
        );
        assert!(drain(&mut rx).is_empty());
        resolve_notification_dispatch(&mut actor, id, Ok(()));
        assert_eq!(result.try_recv(), Ok(Ok(notification_success(disabling))));
        assert!(lifecycle.is_open());
    }
}

#[test]
fn disable_cancellation_receipt_retains_transition_and_applies_original_outcome_once() {
    // Accepted control has a Cancelled terminal; rejected control preserves the
    // original typed failure or complete success in either domain/terminal order.
    for (accepted, failed, terminal_first) in [
        (true, true, true),
        (false, true, true),
        (false, false, true),
        (false, false, false),
    ] {
        let (mut actor, mut rx, lifecycle) = fixture();
        ready_connection(&mut actor);
        let (id, mut result) = reserve_notification_transition(&mut actor, true);
        resolve_notification_dispatch(&mut actor, id, Ok(()));
        drain(&mut rx);
        let completion = actor.reservations.completion_observer(id).unwrap();
        let receipt = cancel(&mut actor, id);
        let error = bleng_core::BleEventError {
            category: if accepted {
                bleng_core::BleErrorCategory::Cancelled
            } else {
                bleng_core::BleErrorCategory::NotSupported
            },
            message: "disable ended while its cancellation receipt was pending".into(),
            platform_details: None,
        };
        let completion_event = BleEvent::CommandCompleted {
            command_id: id,
            error: failed.then(|| error.clone()),
        };
        let mut before = notification(10.into());
        let mut after = notification(10.into());
        if let BleEvent::NotificationReceived { value, .. } = &mut before {
            *value = vec![0, 0xff];
        }
        if let BleEvent::NotificationReceived { value, .. } = &mut after {
            *value = vec![1, 0xfe];
        }
        let mut events = vec![before];
        if failed {
            events.push(completion_event);
        } else if terminal_first {
            events.extend([completion_event, notification_state(id, true)]);
        } else {
            events.extend([notification_state(id, true), completion_event]);
        }
        events.push(after);
        for (index, event) in events.iter().enumerate() {
            actor.handle_ingress_event(event.clone());
            assert!(
                drain(&mut rx).is_empty(),
                "pending control must retain FIFO"
            );
            assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
            assert!(matches!(receipt.has_changed(), Ok(false)));
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_notification_disable(10.into(), 30.into(), 50.into()),
                Err(WaiterError::OperationBusy),
                "terminal must not release the disable transition before its receipt"
            );
            if index == 0 {
                assert!(
                    !completion.is_completed(),
                    "value is not completion evidence"
                );
            }
        }
        assert!(completion.is_completed());
        let retry_receipt = match actor.reservations.request_cancellation(id) {
            Some(CancellationDecision::AlreadyRequested(receipt)) => receipt,
            _ => panic!("terminal must not retire the pending receipt owner"),
        };
        assert!(!actor.reservations.try_claim_cancellation_dispatch(id));
        let control_result = control(id, accepted);
        actor.handle_cancellation_result(id, control_result.clone());
        assert_eq!(*receipt.borrow(), Some(control_result.clone()));
        assert_eq!(*retry_receipt.borrow(), Some(control_result.clone()));
        assert_eq!(
            drain(&mut rx),
            events,
            "release must preserve exact IDs, bytes and FIFO"
        );
        assert_eq!(
            result.try_recv(),
            Ok(if accepted {
                Err(WaiterError::Cancelled)
            } else if failed {
                Err(WaiterError::Operation(error))
            } else {
                Ok(notification_success(true))
            })
        );
        assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Closed));
        assert!(actor.reservations.completion_observer(id).is_none());
        actor.handle_cancellation_result(id, control_result.clone());
        assert!(
            drain(&mut rx).is_empty(),
            "duplicate receipt must not republish"
        );
        assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Closed));

        if failed {
            // Failed/cancelled disable restores the same active identity, not a
            // new enable. Only a fresh explicit disable may retire that route.
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_notification_disable(10.into(), 30.into(), 50.into()),
                Ok((20.into(), 40.into()))
            );
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .validate_gatt_discovery(10.into()),
                Err(WaiterError::GattBusy)
            );
            let observed = notification(10.into());
            actor.handle_ingress_event(observed.clone());
            assert_eq!(drain(&mut rx), vec![observed]);
            assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Closed));
            let (retry, mut retry_result) = actor
                .register_waiter(CommandRoute::Connection {
                    connection_id: 10.into(),
                })
                .unwrap();
            assert_ne!(retry, id);
            actor
                .reservations
                .test_connections()
                .reserve_notification_disable(20.into(), retry, 50.into());
            resolve_notification_dispatch(&mut actor, retry, Ok(()));
            actor.handle_cancellation_result(id, control_result);
            assert_eq!(
                retry_result.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            );
            assert!(
                drain(&mut rx).is_empty(),
                "old receipt cannot settle or publish for retry"
            );
            let retry_events = [notification_state(retry, true), terminal(retry)];
            for event in &retry_events {
                actor.handle_ingress_event(event.clone());
            }
            assert_eq!(drain(&mut rx), retry_events);
            assert_eq!(retry_result.try_recv(), Ok(Ok(notification_success(true))));
            assert_eq!(
                retry_result.try_recv(),
                Err(oneshot::error::TryRecvError::Closed)
            );
        }
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .validate_notification_disable(10.into(), 30.into(), 50.into()),
            Err(WaiterError::SubscriptionNotActive)
        );
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .validate_gatt_discovery(10.into()),
            Ok(20.into())
        );
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .require_peripheral_available(20.into()),
            Err(WaiterError::PeripheralBusy)
        );
        assert!(
            drain(&mut rx).is_empty(),
            "no value may be manufactured by control or retirement"
        );
        assert!(lifecycle.is_open());
    }
}

#[test]
fn publication_order_connection_teardown_cannot_overtake_pending_connect_evidence() {
    for accepted in [false, true] {
        for terminal_first in [false, true] {
            let (mut actor, mut rx, lifecycle) = fixture();
            let (id, mut result) = reserve_connect(&mut actor, 20, 10);
            let receipt = cancel(&mut actor, id);
            let domain = connected(id, 10.into());
            let mut events = if terminal_first {
                vec![terminal(id), domain]
            } else {
                vec![domain, terminal(id)]
            };
            events.push(lost(10.into()));
            for event in &events {
                actor.handle_ingress_event(event.clone());
            }
            actor.handle_cancellation_result(id, control(id, accepted));
            let expected: Vec<_> = events
                .into_iter()
                .filter(|event| {
                    !(accepted
                        && event.command_id() == Some(id)
                        && !matches!(event, BleEvent::CommandCompleted { .. }))
                })
                .collect();
            assert_eq!(
                drain(&mut rx),
                expected,
                "accepted={accepted}, terminal_first={terminal_first}: old connect success must never follow teardown"
            );
            assert_eq!(*receipt.borrow(), Some(control(id, accepted)));
            assert_eq!(
                result.try_recv(),
                Ok(if accepted {
                    Err(WaiterError::Cancelled)
                } else {
                    Ok(WaiterSuccess::Connected(10.into()))
                })
            );
            assert_eq!(
                actor
                    .reservations
                    .test_connections()
                    .require_peripheral_available(PeripheralId::from(20)),
                Ok(())
            );
            actor.handle_cancellation_result(id, control(id, accepted));
            assert!(
                drain(&mut rx).is_empty(),
                "a repeated receipt must not republish evidence"
            );
            assert!(lifecycle.is_open());
        }
    }
}

#[test]
fn publication_order_scan_stop_cannot_overtake_pending_start_evidence() {
    for accepted in [false, true] {
        for terminal_first in [false, true] {
            let (mut actor, mut rx, lifecycle) = fixture();
            let (id, mut result) = actor.register_waiter(CommandRoute::ScanStart).unwrap();
            actor
                .reservations
                .test_scan()
                .reserve_scan_start(id, 1.into());
            actor.reservations.resolve_dispatch(id, &Ok(()));
            let receipt = match actor.reservations.request_cancellation(id) {
                Some(CancellationDecision::Accepted(receipt)) => receipt,
                _ => panic!("scan cancellation must be admitted"),
            };
            assert!(actor.reservations.try_claim_cancellation_dispatch(id));
            let domain = BleEvent::ScanStarted {
                command_id: id,
                scan_id: 1.into(),
            };
            let mut events = if terminal_first {
                vec![terminal(id), domain]
            } else {
                vec![domain, terminal(id)]
            };
            events.push(stopped());
            for event in &events {
                actor.handle_ingress_event(event.clone());
            }
            actor.handle_cancellation_result(id, control(id, accepted));
            let expected: Vec<_> = events
                .into_iter()
                .filter(|event| {
                    !(accepted
                        && event.command_id() == Some(id)
                        && !matches!(event, BleEvent::CommandCompleted { .. }))
                })
                .collect();
            assert_eq!(
                drain(&mut rx),
                expected,
                "accepted={accepted}, terminal_first={terminal_first}: old start success must never follow teardown"
            );
            assert_eq!(*receipt.borrow(), Some(control(id, accepted)));
            assert_eq!(
                result.try_recv(),
                Ok(if accepted {
                    Err(WaiterError::Cancelled)
                } else {
                    Ok(WaiterSuccess::ScanStarted(1.into()))
                })
            );
            assert_eq!(
                actor.reservations.test_scan().require_scan_available(),
                Ok(())
            );
            actor.handle_cancellation_result(id, control(id, accepted));
            assert!(drain(&mut rx).is_empty());
            assert!(lifecycle.is_open());
        }
    }
}

#[test]
fn publication_order_multiple_controls_share_one_connection_order_without_blocking_other_scopes() {
    for accept_a in [false, true] {
        for accept_b in [false, true] {
            for reverse_receipts in [false, true] {
                let (mut actor, mut rx, lifecycle) = fixture();
                ready_connection(&mut actor);
                assert_eq!(drain(&mut rx).len(), 2);
                let (a, result_a) = reserve_read(&mut actor, 40);
                let (b, result_b) = reserve_read(&mut actor, 41);
                let receipt_a = cancel(&mut actor, a);
                let receipt_b = cancel(&mut actor, b);
                let events = vec![
                    read(b, 41),
                    terminal(a),
                    notification(10.into()),
                    read(a, 40),
                    terminal(b),
                    lost(10.into()),
                ];
                for event in &events {
                    actor.handle_ingress_event(event.clone());
                }
                let (other, mut other_result) = reserve_connect(&mut actor, 21, 11);
                let mut other_events = vec![connected(other, 11.into()), terminal(other)];
                for event in &other_events {
                    actor.handle_ingress_event(event.clone());
                }
                let (scan, mut scan_result) =
                    actor.register_waiter(CommandRoute::ScanStart).unwrap();
                actor
                    .reservations
                    .test_scan()
                    .reserve_scan_start(scan, 1.into());
                actor.reservations.resolve_dispatch(scan, &Ok(()));
                let scan_events = [
                    BleEvent::ScanStarted {
                        command_id: scan,
                        scan_id: 1.into(),
                    },
                    terminal(scan),
                ];
                for event in &scan_events {
                    actor.handle_ingress_event(event.clone());
                }
                other_events.extend(scan_events);
                assert_eq!(
                    scan_result.try_recv(),
                    Ok(Ok(WaiterSuccess::ScanStarted(1.into())))
                );
                assert_eq!(
                    drain(&mut rx),
                    other_events,
                    "only the pending connection is delayed"
                );
                assert_eq!(
                    other_result.try_recv(),
                    Ok(Ok(WaiterSuccess::Connected(11.into())))
                );
                let controls = if reverse_receipts {
                    [(b, accept_b), (a, accept_a)]
                } else {
                    [(a, accept_a), (b, accept_b)]
                };
                actor.handle_cancellation_result(
                    controls[0].0,
                    control(controls[0].0, controls[0].1),
                );
                assert!(
                    drain(&mut rx).is_empty(),
                    "one receipt must not release a scope with another pending control"
                );
                // Events arriving after one receipt still follow the same scope order.
                let after_first = notification(10.into());
                actor.handle_ingress_event(after_first.clone());
                assert!(drain(&mut rx).is_empty());
                actor.handle_cancellation_result(
                    controls[1].0,
                    control(controls[1].0, controls[1].1),
                );
                let mut expected: Vec<_> = events
                    .into_iter()
                    .filter(|event| {
                        let accepted_target = (accept_a && event.command_id() == Some(a))
                            || (accept_b && event.command_id() == Some(b));
                        !accepted_target || matches!(event, BleEvent::CommandCompleted { .. })
                    })
                    .collect();
                expected.push(after_first);
                assert_eq!(
                    drain(&mut rx),
                    expected,
                    "accept_a={accept_a}, accept_b={accept_b}, reverse={reverse_receipts}"
                );
                assert_eq!(*receipt_a.borrow(), Some(control(a, accept_a)));
                assert_eq!(*receipt_b.borrow(), Some(control(b, accept_b)));
                for (mut result, accepted, characteristic) in
                    [(result_a, accept_a, 40), (result_b, accept_b, 41)]
                {
                    assert_eq!(
                        result.try_recv(),
                        Ok(if accepted {
                            Err(WaiterError::Cancelled)
                        } else {
                            Ok(WaiterSuccess::CharacteristicRead {
                                connection_id: 10.into(),
                                gatt_session_id: 30.into(),
                                characteristic_id: characteristic.into(),
                                value: vec![1],
                            })
                        })
                    );
                    assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Closed));
                }
                actor.handle_cancellation_result(a, control(a, accept_a));
                actor.handle_cancellation_result(b, control(b, accept_b));
                assert!(drain(&mut rx).is_empty());
                assert!(lifecycle.is_open());
            }
        }
    }
}

#[test]
fn publication_order_dispatch_rejection_finishes_pending_control_without_stranding_scope() {
    for other_pending in [false, true] {
        let (mut actor, mut rx, lifecycle) = fixture();
        ready_connection(&mut actor);
        drain(&mut rx);
        // A pending dispatch excludes new child admission on this connection.
        let sibling = other_pending.then(|| {
            let (b, result_b) = reserve_read(&mut actor, 41);
            let receipt_b = cancel(&mut actor, b);
            (b, result_b, receipt_b)
        });
        let (a, mut result_a) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor
            .reservations
            .test_connections()
            .reserve_read(20.into(), a, 30.into(), 40.into());
        let receipt_a = match actor.reservations.request_cancellation(a) {
            Some(CancellationDecision::Accepted(receipt)) => receipt,
            _ => panic!("pre-dispatch cancellation must be admitted"),
        };
        assert!(!actor.reservations.try_claim_cancellation_dispatch(a));
        let event = notification(10.into());
        actor.handle_ingress_event(event.clone());
        assert!(drain(&mut rx).is_empty());
        // Rejection takes no native-control dispatch path: the command is already terminal with the
        // backend's dispatch rejection, so cancellation reports `AlreadyTerminal` without forging
        // `Requested` or swallowing the rejection error.
        let rejection = bleng_core::CommandDispatchError::InvalidState {
            detail: "test dispatch rejection".into(),
        };
        actor.handle_dispatch_result(a, Err(rejection.clone()));
        assert_eq!(
            *receipt_a.borrow(),
            Some(Ok(CancelOutcome::AlreadyTerminal))
        );
        assert_eq!(
            result_a.try_recv(),
            Ok(Err(WaiterError::DispatchRejected(rejection)))
        );
        if let Some((b, _result_b, receipt_b)) = sibling {
            assert!(
                drain(&mut rx).is_empty(),
                "a sibling control still owns the scope hold"
            );
            actor.handle_cancellation_result(b, control(b, false));
            assert_eq!(*receipt_b.borrow(), Some(control(b, false)));
        }
        assert_eq!(
            drain(&mut rx),
            vec![event],
            "the scope releases exactly once after its last control"
        );
        assert!(lifecycle.is_open());
    }
}

#[test]
fn publication_order_retired_sibling_keeps_fifo_without_restoring_command_route() {
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    assert_eq!(drain(&mut rx).len(), 2);
    let reserve_rssi = |actor: &mut BlengActor| {
        let peripheral_id = actor.reservations.validate_rssi(10.into()).unwrap();
        let (id, result) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor.reservations.reserve_rssi(peripheral_id, id);
        assert_eq!(
            actor.reservations.validate_rssi(10.into()),
            Err(WaiterError::OperationBusy),
            "another child cannot be admitted before this dispatch resolves"
        );
        actor.handle_dispatch_result(id, Ok(()));
        let completion = actor.reservations.attach_completion_observer(id);
        (id, result, completion)
    };
    // Each dispatch is accepted before the next command's admission check.
    let (a, mut result_a, completion_a) = reserve_rssi(&mut actor);
    let (b, mut result_b, completion_b) = reserve_rssi(&mut actor);
    let receipt_a = cancel(&mut actor, a);
    assert!(!actor.reservations.is_cancellation_requested(b));
    assert!(actor.reservations.command_completion(b).is_some());

    let domain_b = BleEvent::RssiRead {
        command_id: b,
        connection_id: 10.into(),
        rssi: -41,
    };
    let mut events = vec![notification(10.into()), domain_b, terminal(b)];
    for event in &events[..2] {
        actor.handle_ingress_event(event.clone());
        assert_eq!(
            result_b.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );
        assert!(!completion_b.is_completed());
        assert!(drain(&mut rx).is_empty());
    }
    actor.handle_ingress_event(events[2].clone());
    assert_eq!(
        result_b.try_recv(),
        Ok(Ok(WaiterSuccess::RssiRead(10.into(), -41)))
    );
    assert_eq!(
        result_b.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    );
    assert!(completion_b.is_completed());
    assert!(
        !actor
            .reservations
            .accepted_command_ids(10.into())
            .contains(&b),
        "B's native reservation retires independently of the connection FIFO"
    );
    assert!(actor.reservations.completion_observer(b).is_none());
    assert!(
        actor.reservations.command_completion(b).is_none(),
        "the attached directory entry must retire with B's reservation"
    );
    assert!(actor.reservations.request_cancellation(b).is_none());
    assert_eq!(
        result_a.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    );
    assert!(!completion_a.is_completed());
    assert!(matches!(receipt_a.has_changed(), Ok(false)));
    assert!(drain(&mut rx).is_empty());

    let mut after_b = notification(10.into());
    if let BleEvent::NotificationReceived { value, .. } = &mut after_b {
        *value = vec![2, 0xfe];
    }
    actor.handle_ingress_event(after_b.clone());
    events.push(after_b);
    assert!(drain(&mut rx).is_empty());
    actor.handle_cancellation_result(a, control(a, false));
    assert_eq!(*receipt_a.borrow(), Some(control(a, false)));
    assert_eq!(
        drain(&mut rx),
        events,
        "retired B's domain and terminal retain their original connection FIFO order"
    );
    assert!(actor.reservations.command_completion(b).is_none());
    assert!(actor.reservations.completion_observer(b).is_none());
    assert!(actor.reservations.request_cancellation(b).is_none());
    assert_eq!(
        result_b.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    );
    assert_eq!(
        result_a.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    );
    actor.handle_cancellation_result(a, control(a, false));
    assert!(drain(&mut rx).is_empty(), "FIFO release is exactly once");
    assert_eq!(
        actor.reservations.require_peripheral_available(20.into()),
        Err(WaiterError::PeripheralBusy)
    );

    let domain_a = BleEvent::RssiRead {
        command_id: a,
        connection_id: 10.into(),
        rssi: -40,
    };
    actor.handle_ingress_event(domain_a.clone());
    assert_eq!(
        result_a.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    );
    actor.handle_ingress_event(terminal(a));
    assert_eq!(drain(&mut rx), vec![domain_a, terminal(a)]);
    assert_eq!(
        result_a.try_recv(),
        Ok(Ok(WaiterSuccess::RssiRead(10.into(), -40)))
    );
    assert_eq!(
        result_a.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    );
    assert!(completion_a.is_completed());
    assert!(actor.reservations.command_completion(a).is_none());
    assert!(actor.reservations.command_completion(b).is_none());
    actor.handle_ingress_event(lost(10.into()));
    assert_eq!(drain(&mut rx), vec![lost(10.into())]);
    assert_eq!(
        actor.reservations.require_peripheral_available(20.into()),
        Ok(()),
        "released publication evidence must not strand the disconnected root"
    );
    assert!(
        actor
            .reservations
            .accepted_command_ids(10.into())
            .is_empty()
    );
    assert_eq!(
        actor.reservations.validate_rssi(10.into()),
        Err(WaiterError::ConnectionNotActive)
    );
    assert!(drain(&mut rx).is_empty());
    assert!(lifecycle.is_open());
}

#[test]
fn completed_loss_connect_success_and_partial_evidence_after_rejected_control() {
    connect_result_after_rejected_control(&[0, 1, 2, 3]);
}

#[test]
fn completed_loss_connect_typed_failure_after_rejected_control() {
    connect_result_after_rejected_control(&[4]);
}

fn connect_result_after_rejected_control(stages: &[u8]) {
    for &stage in stages {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (id, mut result) = reserve_connect(&mut actor, 20, 10);
        let completion = actor.reservations.completion_observer(id).unwrap();
        let receipt = cancel(&mut actor, id);
        let error = bleng_core::BleEventError {
            category: bleng_core::BleErrorCategory::Connection,
            message: "original connect failure, not later loss".into(),
            platform_details: None,
        };
        let (mut events, expected) = match stage {
            0 => (vec![], None),
            1 => (vec![connected(id, 10.into())], None),
            2 => (vec![terminal(id)], None),
            3 => (
                vec![connected(id, 10.into()), terminal(id)],
                Some(Ok(WaiterSuccess::Connected(10.into()))),
            ),
            _ => (
                vec![
                    BleEvent::ConnectionStateChanged {
                        command_id: Some(id),
                        connection_id: 10.into(),
                        result: ConnectionStateResult::Err {
                            error: error.clone(),
                        },
                    },
                    BleEvent::CommandCompleted {
                        command_id: id,
                        error: Some(error.clone()),
                    },
                ],
                Some(Err(WaiterError::Operation(error))),
            ),
        };
        for event in &events {
            actor.handle_ingress_event(event.clone());
        }
        assert_eq!(completion.is_completed(), expected.is_some());
        assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        let loss = lost(10.into());
        actor.handle_ingress_event(loss.clone());
        events.push(loss);
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .validate_rssi(10.into()),
            Err(WaiterError::ConnectionNotActive)
        );
        if expected.is_some() {
            assert_eq!(
                result.try_recv(),
                Err(oneshot::error::TryRecvError::Empty),
                "stage={stage}: completed result must survive loss while its receipt is pending"
            );
        } else {
            assert_eq!(
                result.try_recv(),
                Ok(Err(WaiterError::Disconnected)),
                "stage={stage}: partial evidence must not defer loss until the receipt"
            );
        }
        // Late completion cannot revive loss-first or replace the original failure.
        for event in [connected(id, 10.into()), terminal(id)] {
            actor.handle_ingress_event(event.clone());
            events.push(event);
        }
        assert!(drain(&mut rx).is_empty());
        assert!(receipt.borrow().is_none());
        actor.handle_cancellation_result(id, control(id, false));
        assert_eq!(*receipt.borrow(), Some(control(id, false)));
        if let Some(expected) = expected {
            assert_eq!(result.try_recv(), Ok(expected), "stage={stage}");
        }
        assert_eq!(drain(&mut rx), events);
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .require_peripheral_available(20.into()),
            Ok(())
        );
        actor.handle_cancellation_result(id, control(id, false));
        assert!(drain(&mut rx).is_empty());
        assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Closed));
        assert!(lifecycle.is_open());
    }
}

#[test]
fn completed_loss_read_success_and_partial_evidence_fail_unfinished_sibling_immediately() {
    read_result_after_rejected_control(&[0, 1, 2, 3]);
}

#[test]
fn completed_loss_read_typed_failure_fails_unfinished_sibling_immediately() {
    read_result_after_rejected_control(&[4]);
}

fn read_result_after_rejected_control(stages: &[u8]) {
    for &stage in stages {
        let (mut actor, mut rx, lifecycle) = fixture();
        ready_connection(&mut actor);
        drain(&mut rx);
        let (id, mut result) = reserve_read(&mut actor, 40);
        let (_, mut sibling_result) = reserve_read(&mut actor, 41);
        let completion = actor.reservations.completion_observer(id).unwrap();
        let receipt = cancel(&mut actor, id);
        let error = bleng_core::BleEventError {
            category: bleng_core::BleErrorCategory::Permission,
            message: "original read failure, not later loss".into(),
            platform_details: None,
        };
        let domain = BleEvent::CharacteristicRead {
            command_id: id,
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            characteristic_id: 40.into(),
            value: vec![0, 255, 128],
        };
        let (mut events, expected) = match stage {
            0 => (vec![], None),
            1 => (vec![domain.clone()], None),
            2 => (vec![terminal(id)], None),
            3 => (
                vec![domain.clone(), terminal(id)],
                Some(Ok(WaiterSuccess::CharacteristicRead {
                    connection_id: 10.into(),
                    gatt_session_id: 30.into(),
                    characteristic_id: 40.into(),
                    value: vec![0, 255, 128],
                })),
            ),
            _ => (
                vec![BleEvent::CommandCompleted {
                    command_id: id,
                    error: Some(error.clone()),
                }],
                Some(Err(WaiterError::Operation(error))),
            ),
        };
        for event in &events {
            actor.handle_ingress_event(event.clone());
        }
        assert_eq!(completion.is_completed(), expected.is_some());
        assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        let loss = lost(10.into());
        actor.handle_ingress_event(loss.clone());
        events.push(loss);
        assert_eq!(
            sibling_result.try_recv(),
            Ok(Err(WaiterError::Disconnected))
        );
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .validate_rssi(10.into()),
            Err(WaiterError::ConnectionNotActive)
        );
        if expected.is_some() {
            assert_eq!(
                result.try_recv(),
                Err(oneshot::error::TryRecvError::Empty),
                "stage={stage}: completed result must survive loss while its receipt is pending"
            );
        } else {
            assert_eq!(
                result.try_recv(),
                Ok(Err(WaiterError::Disconnected)),
                "stage={stage}: partial evidence must not defer loss until the receipt"
            );
        }
        for event in [domain, terminal(id)] {
            actor.handle_ingress_event(event.clone());
            events.push(event);
        }
        assert!(drain(&mut rx).is_empty());
        assert!(receipt.borrow().is_none());
        let rejection = Ok(CancelOutcome::NotCancellable);
        actor.handle_cancellation_result(id, rejection.clone());
        assert_eq!(*receipt.borrow(), Some(rejection.clone()));
        if let Some(expected) = expected {
            assert_eq!(result.try_recv(), Ok(expected), "stage={stage}");
        }
        assert_eq!(drain(&mut rx), events);
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .require_peripheral_available(20.into()),
            Ok(())
        );
        actor.handle_cancellation_result(id, rejection);
        assert!(drain(&mut rx).is_empty());
        assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Closed));
        assert_eq!(
            sibling_result.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert!(lifecycle.is_open());
    }
}

#[test]
fn cancel_loss_cancelled_terminal_before_loss_preserves_target_without_delaying_siblings() {
    for terminal_first in [true, false] {
        let (mut actor, mut rx, lifecycle) = fixture();
        ready_connection(&mut actor);
        drain(&mut rx);
        let (target, mut target_result) = reserve_read(&mut actor, 40);
        let (sibling, mut sibling_result) = reserve_read(&mut actor, 41);
        let receipt = cancel(&mut actor, target);
        let cancelled = BleEvent::CommandCompleted {
            command_id: target,
            error: Some(bleng_core::BleEventError {
                category: bleng_core::BleErrorCategory::Cancelled,
                message: "native cancellation won before its control receipt".into(),
                platform_details: None,
            }),
        };
        let loss = lost(10.into());
        let value = notification(10.into());
        let events = if terminal_first {
            vec![cancelled, value, loss]
        } else {
            vec![loss, value, cancelled]
        };
        for event in &events {
            actor.handle_ingress_event(event.clone());
            if matches!(event, BleEvent::ConnectionStateChanged { .. }) {
                assert_eq!(
                    sibling_result.try_recv(),
                    Ok(Err(WaiterError::Disconnected)),
                    "loss must settle an unfinished sibling before the next callback or receipt"
                );
                assert_eq!(
                    actor
                        .reservations
                        .test_connections()
                        .validate_rssi(10.into()),
                    Err(WaiterError::ConnectionNotActive),
                    "pending cancellation must not postpone recording connection loss"
                );
                if terminal_first {
                    assert_eq!(
                        target_result.try_recv(),
                        Err(oneshot::error::TryRecvError::Empty),
                        "loss must not overwrite an already observed cancellation terminal"
                    );
                } else {
                    assert_eq!(
                        target_result.try_recv(),
                        Ok(Err(WaiterError::Disconnected)),
                        "loss first must settle the cancelling target before its terminal or receipt"
                    );
                }
            }
        }
        assert!(receipt.borrow().is_none());
        assert!(drain(&mut rx).is_empty());
        actor.handle_cancellation_result(target, Ok(CancelOutcome::Requested));
        assert_eq!(*receipt.borrow(), Some(Ok(CancelOutcome::Requested)));
        if terminal_first {
            assert_eq!(target_result.try_recv(), Ok(Err(WaiterError::Cancelled)));
        }
        assert_eq!(
            drain(&mut rx),
            events,
            "public evidence retains its FIFO order"
        );
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .require_peripheral_available(20.into()),
            Ok(())
        );
        actor.handle_cancellation_result(target, Ok(CancelOutcome::Requested));
        assert!(drain(&mut rx).is_empty());
        assert_eq!(
            target_result.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert_eq!(
            sibling_result.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert!(actor.reservations.request_cancellation(sibling).is_none());
        assert!(lifecycle.is_open());
    }
}

#[test]
fn cancel_loss_completed_disconnect_is_completed_while_sibling_control_retains_root() {
    for terminal_first in [false, true] {
        let (mut actor, mut rx, lifecycle) = fixture();
        ready_connection(&mut actor);
        drain(&mut rx);
        let (read, mut read_result) = reserve_read(&mut actor, 40);
        let receipt = cancel(&mut actor, read);
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .validate_disconnect(10.into()),
            Ok(20.into())
        );
        let (disconnect, mut disconnect_result) = actor
            .register_disconnect_waiter_for_test(10.into())
            .unwrap();
        actor
            .reservations
            .test_connections()
            .reserve_disconnect(20.into(), disconnect);
        actor.reservations.resolve_dispatch(disconnect, &Ok(()));
        let request_cancel =
            |actor: &mut BlengActor| actor.request_operation_cancellation(disconnect);
        assert!(matches!(
            request_cancel(&mut actor),
            Ok(CancellationStart::Answered(CancelOutcome::NotCancellable))
        ));
        let completion = actor.reservations.completion_observer(disconnect).unwrap();
        let domain = BleEvent::ConnectionStateChanged {
            command_id: Some(disconnect),
            connection_id: 10.into(),
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        };
        let events = if terminal_first {
            vec![terminal(disconnect), domain]
        } else {
            vec![domain, terminal(disconnect)]
        };
        actor.handle_ingress_event(events[0].clone());
        assert_eq!(
            disconnect_result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );
        assert!(matches!(
            request_cancel(&mut actor),
            Ok(CancellationStart::Answered(CancelOutcome::NotCancellable))
        ));
        actor.handle_ingress_event(events[1].clone());
        assert_eq!(
            disconnect_result.try_recv(),
            Ok(Ok(WaiterSuccess::Disconnected(10.into())))
        );
        assert_eq!(read_result.try_recv(), Ok(Err(WaiterError::Disconnected)));
        assert!(completion.is_completed());
        assert!(receipt.borrow().is_none());
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .require_peripheral_available(20.into()),
            Err(WaiterError::PeripheralBusy),
            "the unresolved sibling receipt still owns the retired connection root"
        );
        assert!(matches!(
            request_cancel(&mut actor),
            Ok(CancellationStart::Answered(CancelOutcome::AlreadyTerminal))
        ));
        assert!(drain(&mut rx).is_empty());
        actor.handle_cancellation_result(read, control(read, false));
        assert_eq!(*receipt.borrow(), Some(control(read, false)));
        assert_eq!(drain(&mut rx), events);
        assert_eq!(
            actor
                .reservations
                .test_connections()
                .require_peripheral_available(20.into()),
            Ok(())
        );
        actor.handle_cancellation_result(read, control(read, false));
        assert!(drain(&mut rx).is_empty());
        assert_eq!(
            disconnect_result.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert_eq!(
            read_result.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert!(lifecycle.is_open());
    }
}

#[test]
fn publication_order_connection_has_one_aggregate_64_event_bound() {
    // 65 control events across sibling commands on one connection still fail closed.
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        ready_connection(&mut actor);
        drain(&mut rx);
        let (a, mut result_a) = reserve_read(&mut actor, 40);
        let (b, mut result_b) = reserve_read(&mut actor, 41);
        let _receipt_a = cancel(&mut actor, a);
        let _receipt_b = cancel(&mut actor, b);
        for index in 0..64 {
            actor.handle_ingress_event(if index % 2 == 0 {
                read(a, 40)
            } else {
                read(b, 41)
            });
        }
        assert!(lifecycle.is_open());
        actor.handle_ingress_event(read(a, 40));
        assert_eq!(
            lifecycle.phase(),
            RuntimePhase::Faulted,
            "the control cap is per connection, not 64 per pending command"
        );
        assert!(drain(&mut rx).is_empty());
        drop(actor);
        assert_eq!(result_a.try_recv(), Ok(Err(WaiterError::TransportFault)));
        assert_eq!(result_b.try_recv(), Ok(Err(WaiterError::TransportFault)));
    }
    // A high-rate notification burst during pending cancellation stays isolated to its own lane
    // and leaves reserved control slots intact so the runtime never faults.
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        ready_connection(&mut actor);
        drain(&mut rx);
        let (a, _result_a) = reserve_read(&mut actor, 40);
        let _receipt_a = cancel(&mut actor, a);
        for _ in 0..100 {
            actor.handle_ingress_event(notification(10.into()));
        }
        assert_eq!(
            lifecycle.phase(),
            RuntimePhase::Open,
            "notification burst during cancellation must never fault the Bleng runtime"
        );
        assert!(drain(&mut rx).is_empty());
    }
}

#[test]
fn publication_order_scan_has_a_64_event_bound_including_passive_stop() {
    let (mut actor, mut rx, lifecycle) = fixture();
    let (id, mut result) = actor.register_waiter(CommandRoute::ScanStart).unwrap();
    actor
        .reservations
        .test_scan()
        .reserve_scan_start(id, 1.into());
    actor.reservations.resolve_dispatch(id, &Ok(()));
    assert!(matches!(
        actor.reservations.request_cancellation(id),
        Some(CancellationDecision::Accepted(_))
    ));
    assert!(actor.reservations.try_claim_cancellation_dispatch(id));
    for _ in 0..64 {
        actor.handle_ingress_event(stopped());
    }
    assert!(lifecycle.is_open());
    actor.handle_ingress_event(stopped());
    assert_eq!(lifecycle.phase(), RuntimePhase::Faulted);
    assert!(drain(&mut rx).is_empty());
    drop(actor);
    assert_eq!(result.try_recv(), Ok(Err(WaiterError::TransportFault)));
}

#[test]
fn flooding_subscription_overflows_itself_without_killing_healthy_sibling_during_cancellation() {
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    drain(&mut rx);

    let sub_a = bleng_core::SubscriptionId { value: 21 };
    let sub_b = bleng_core::SubscriptionId { value: 22 };
    let char_a = bleng_core::GattCharacteristicId { value: 40 };
    let char_b = bleng_core::GattCharacteristicId { value: 41 };

    let (read_cmd, _read_rx) = reserve_read(&mut actor, 42);
    let _receipt = cancel(&mut actor, read_cmd);

    // Sub A fills all 48 high-rate data slots in the connection deferral buffer.
    for index in 0..48_u8 {
        let decision = actor
            .reservations
            .decide_publication(&BleEvent::NotificationReceived {
                connection_id: 10.into(),
                gatt_session_id: 20.into(),
                subscription_id: sub_a,
                characteristic_id: char_a,
                value: vec![index],
            })
            .expect("defer sub A");
        assert_eq!(
            decision,
            crate::runtime::reservations::PublicationDecision::Defer
        );
    }

    // Sub B emits its first notification: Sub A must be selected as the overflow victim and
    // evicted, while Sub B's notification is admitted and survives cancellation resolution.
    let sub_b_event = BleEvent::NotificationReceived {
        connection_id: 10.into(),
        gatt_session_id: 20.into(),
        subscription_id: sub_b,
        characteristic_id: char_b,
        value: vec![0xBB],
    };
    let decision = actor
        .reservations
        .decide_publication(&sub_b_event)
        .expect("evict flooder sub A");
    assert_eq!(
        decision,
        crate::runtime::reservations::PublicationDecision::OverflowNotification {
            connection_id: 10.into(),
            gatt_session_id: 20.into(),
            subscription_id: sub_a,
            characteristic_id: char_a,
        }
    );

    // Subsequent Sub A bursts are suppressed immediately without consuming buffer slots.
    for index in 0..64_u8 {
        let decision = actor
            .reservations
            .decide_publication(&BleEvent::NotificationReceived {
                connection_id: 10.into(),
                gatt_session_id: 20.into(),
                subscription_id: sub_a,
                characteristic_id: char_a,
                value: vec![index],
            })
            .expect("suppress already-overflowed sub A");
        assert_eq!(
            decision,
            crate::runtime::reservations::PublicationDecision::Suppress
        );
    }
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);

    // Resolve the cancellation: only healthy Sub B's notification is released.
    let (released, _) = actor
        .reservations
        .resolve_cancellation_and_release_public_events(
            read_cmd,
            Ok(CancelOutcome::NotCancellable),
        );
    assert_eq!(released, vec![sub_b_event]);
}

#[test]
fn notification_order_rejected_enable_after_self_overflow_still_faults_fail_closed() {
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    let (id, mut result) = reserve_notification_transition(&mut actor, false);
    drain(&mut rx);

    // 49 same-route notifications overflow and evict the enable dispatch buffer's own
    // buffered events, yet rejected dispatch must still fault the runtime fail-closed.
    for index in 0..49_u8 {
        actor.handle_ingress_event(BleEvent::NotificationReceived {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: 50.into(),
            characteristic_id: 40.into(),
            value: vec![index],
        });
    }
    let error = bleng_core::CommandDispatchError::InvalidState {
        detail: "rejected enable".into(),
    };
    resolve_notification_dispatch(&mut actor, id, Err(error.clone()));
    assert_eq!(
        lifecycle.phase(),
        RuntimePhase::Faulted,
        "self-overflowed enable notifications must not mask DispatchEvidenceConflict"
    );
    assert_eq!(
        result.try_recv(),
        Ok(Err(WaiterError::DispatchRejected(error)))
    );
}

#[test]
fn dead_post_disable_notifications_are_purged_before_evicting_sibling_or_failing_disabled_lane() {
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    drain(&mut rx);

    let sub_a = bleng_core::SubscriptionId { value: 31 };
    let sub_b = bleng_core::SubscriptionId { value: 32 };
    let char_a = bleng_core::GattCharacteristicId { value: 40 };
    let char_b = bleng_core::GattCharacteristicId { value: 41 };

    let (read_cmd, _read_rx) = reserve_read(&mut actor, 42);
    let _receipt = cancel(&mut actor, read_cmd);

    // Sub A receives a clean Disabled terminal followed by 25 late post-disable notifications.
    let disabled_a = BleEvent::NotificationStateChanged {
        command_id: 99.into(),
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: sub_a,
        characteristic_id: char_a,
        state: bleng_core::NotificationState::Disabled,
    };
    assert_eq!(
        actor.reservations.decide_publication(&disabled_a).unwrap(),
        crate::runtime::reservations::PublicationDecision::Defer
    );
    for index in 0..25_u8 {
        assert_eq!(
            actor
                .reservations
                .decide_publication(&BleEvent::NotificationReceived {
                    connection_id: 10.into(),
                    gatt_session_id: 30.into(),
                    subscription_id: sub_a,
                    characteristic_id: char_a,
                    value: vec![index],
                })
                .unwrap(),
            crate::runtime::reservations::PublicationDecision::Defer
        );
    }

    // Sub B emits 24 healthy notifications (total 49 > 48 data cap): dead post-disable
    // notifications for Sub A must be purged silently without reporting OverflowNotification.
    let mut expected_b = Vec::new();
    for index in 0..24_u8 {
        let ev = BleEvent::NotificationReceived {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: sub_b,
            characteristic_id: char_b,
            value: vec![0xB0 + index],
        };
        assert_eq!(
            actor.reservations.decide_publication(&ev).unwrap(),
            crate::runtime::reservations::PublicationDecision::Defer,
            "Sub B event {index} must be admitted after purging Sub A's dead post-disable traffic"
        );
        expected_b.push(ev);
    }
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);

    let (released, _) = actor
        .reservations
        .resolve_cancellation_and_release_public_events(
            read_cmd,
            Ok(CancelOutcome::NotCancellable),
        );
    assert_eq!(released.first(), Some(&disabled_a));
    assert_eq!(&released[1..], expected_b.as_slice());
}

#[test]
fn overlapping_cancellations_keep_overflowed_subscription_suppressed_and_control_events_purge_dead_traffic()
 {
    // Part 1: Resolving one cancellation while a second remains pending must not wipe
    // `overflowed_subscriptions`, so an already-overflowed flooder stays suppressed.
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    drain(&mut rx);

    let sub_a = bleng_core::SubscriptionId { value: 61 };
    let sub_b = bleng_core::SubscriptionId { value: 62 };
    let char_a = bleng_core::GattCharacteristicId { value: 40 };
    let char_b = bleng_core::GattCharacteristicId { value: 41 };

    let (read_1, _rx_1) = reserve_read(&mut actor, 42);
    let (read_2, _rx_2) = reserve_read(&mut actor, 43);
    let _c1 = cancel(&mut actor, read_1);
    let _c2 = cancel(&mut actor, read_2);

    assert_eq!(
        actor
            .reservations
            .decide_publication(&read(read_1, 42))
            .unwrap(),
        crate::runtime::reservations::PublicationDecision::Defer
    );
    for index in 0..48_u8 {
        assert_eq!(
            actor
                .reservations
                .decide_publication(&BleEvent::NotificationReceived {
                    connection_id: 10.into(),
                    gatt_session_id: 30.into(),
                    subscription_id: sub_a,
                    characteristic_id: char_a,
                    value: vec![index],
                })
                .unwrap(),
            crate::runtime::reservations::PublicationDecision::Defer
        );
    }
    assert_eq!(
        actor
            .reservations
            .decide_publication(&BleEvent::NotificationReceived {
                connection_id: 10.into(),
                gatt_session_id: 30.into(),
                subscription_id: sub_a,
                characteristic_id: char_a,
                value: vec![48],
            })
            .unwrap(),
        crate::runtime::reservations::PublicationDecision::OverflowNotification {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: sub_a,
            characteristic_id: char_a,
        }
    );
    // Resolve read_1 (stripping Read(read_1) and leaving events empty) while read_2 is still pending.
    assert!(
        actor
            .reservations
            .resolve_cancellation_and_release_public_events(read_1, Ok(CancelOutcome::Requested))
            .0
            .is_empty()
    );
    // sub_a must remain suppressed so it cannot refill the buffer and evict healthy sub_b.
    for index in 0..24_u8 {
        assert_eq!(
            actor
                .reservations
                .decide_publication(&BleEvent::NotificationReceived {
                    connection_id: 10.into(),
                    gatt_session_id: 30.into(),
                    subscription_id: sub_a,
                    characteristic_id: char_a,
                    value: vec![index],
                })
                .unwrap(),
            crate::runtime::reservations::PublicationDecision::Suppress
        );
    }
    let mut expected_b = Vec::new();
    for index in 0..25_u8 {
        let ev = BleEvent::NotificationReceived {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: sub_b,
            characteristic_id: char_b,
            value: vec![0xD0 + index],
        };
        assert_eq!(
            actor.reservations.decide_publication(&ev).unwrap(),
            crate::runtime::reservations::PublicationDecision::Defer
        );
        expected_b.push(ev);
    }
    let (released, _) = actor
        .reservations
        .resolve_cancellation_and_release_public_events(read_2, Ok(CancelOutcome::NotCancellable));
    assert_eq!(released, expected_b);
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);

    // Part 2: Control events hitting MAX_BUFFERED_EVENTS purge dead post-disable notifications
    // instead of faulting the runtime with BufferOverflow.
    let (read_3, _rx_3) = reserve_read(&mut actor, 44);
    let _c3 = cancel(&mut actor, read_3);
    let disabled_a = BleEvent::NotificationStateChanged {
        command_id: 101.into(),
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: sub_a,
        characteristic_id: char_a,
        state: bleng_core::NotificationState::Disabled,
    };
    assert_eq!(
        actor.reservations.decide_publication(&disabled_a).unwrap(),
        crate::runtime::reservations::PublicationDecision::Defer
    );
    for index in 0..48_u8 {
        assert_eq!(
            actor
                .reservations
                .decide_publication(&BleEvent::NotificationReceived {
                    connection_id: 10.into(),
                    gatt_session_id: 30.into(),
                    subscription_id: sub_a,
                    characteristic_id: char_a,
                    value: vec![index],
                })
                .unwrap(),
            crate::runtime::reservations::PublicationDecision::Defer
        );
    }
    for n in 0..16_u64 {
        let ctrl = read((200 + n).into(), 44);
        assert_eq!(
            actor.reservations.decide_publication(&ctrl).unwrap(),
            crate::runtime::reservations::PublicationDecision::Defer,
            "control event {n} must purge dead post-disable notifications rather than BufferOverflow"
        );
    }
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);
}

#[test]
fn bond_progress_preserves_bonding_and_error_across_sibling_and_self_cancel_deferral() {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    use bleng_core::{BleErrorCategory, BleEventError, BondState};

    use crate::lanes::{BondProgressDelivery, BondProgressEnd, BondProgressStep};
    use crate::runtime::shared::OperationSubmission;
    use crate::waiter::WaiterSender;

    fn poll_next(lane: &BondProgressDelivery) -> Poll<BondProgressStep> {
        let mut fut = std::pin::pin!(lane.next_state());
        match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(Ok(step)) => Poll::Ready(step),
            Poll::Ready(Err(err)) => panic!("unexpected lane error: {err:?}"),
            Poll::Pending => Poll::Pending,
        }
    }

    fn attach_bond(
        actor: &mut BlengActor,
        connection: ConnectionId,
    ) -> (CommandId, ResultReceiver, Arc<BondProgressDelivery>) {
        let (bond_id, result_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: connection,
            })
            .unwrap();
        let (dummy_tx, _dummy_rx) = WaiterSender::new();
        let submission = OperationSubmission::<()>::new(bond_id, dummy_tx, true);
        let lane = actor
            .observations
            .install_bond_for_test(bond_id, connection, BondState::Bonded);
        submission.attach_start_target(
            Arc::downgrade(&lane) as std::sync::Weak<dyn crate::runtime::StartFailureTarget>
        );
        actor
            .reservations
            .test_connections()
            .reserve_create_bond(20.into(), bond_id);
        let completion = actor.reservations.attach_completion_observer(bond_id);
        submission.observe_completion(completion);
        actor.reservations.resolve_dispatch(bond_id, &Ok(()));
        (bond_id, result_rx, lane)
    }

    // Case 1: Sibling read cancellation defers BondStateChanged(Bonding) + CommandCompleted(Err).
    // BondProgressDelivery must wait for deferred publication rather than stamping StartFailed.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (read_id, _read_rx) = reserve_read(&mut actor, 40);
    let (bond_id, mut bond_rx, lane) = attach_bond(&mut actor, 10.into());
    let _read_cancel = cancel(&mut actor, read_id);

    let err = BleEventError {
        category: BleErrorCategory::Gatt,
        message: "pairing rejected".to_owned(),
        platform_details: None,
    };
    actor.handle_ingress_event(BleEvent::BondStateChanged {
        command_id: Some(bond_id),
        connection_id: 10.into(),
        state: BondState::Bonding,
    });
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: bond_id,
        error: Some(err.clone()),
    });
    assert_eq!(
        bond_rx.try_recv(),
        Ok(Err(WaiterError::Operation(err.clone())))
    );
    assert_eq!(
        poll_next(&lane),
        Poll::Pending,
        "bond lane must not stamp StartFailed while sibling cancel defers BondStateChanged/CommandCompleted"
    );

    actor.handle_cancellation_result(read_id, control(read_id, true));
    assert_eq!(
        poll_next(&lane),
        Poll::Ready(BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        })
    );
    assert_eq!(
        poll_next(&lane),
        Poll::Ready(BondProgressStep::Failed(err.clone()))
    );

    // Case 2: Self-cancellation resolves AlreadyTerminal: public events publish BEFORE
    // resolve_cancellation_outcome so Bonding + Failed(err) are delivered in order.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (bond_id, mut bond_rx, lane) = attach_bond(&mut actor, 10.into());
    let _bond_cancel = cancel(&mut actor, bond_id);

    actor.handle_ingress_event(BleEvent::BondStateChanged {
        command_id: Some(bond_id),
        connection_id: 10.into(),
        state: BondState::Bonding,
    });
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: bond_id,
        error: Some(err.clone()),
    });
    assert_eq!(poll_next(&lane), Poll::Pending);

    actor.handle_cancellation_result(bond_id, control(bond_id, false));
    assert_eq!(
        bond_rx.try_recv(),
        Ok(Err(WaiterError::Operation(err.clone())))
    );
    assert_eq!(
        poll_next(&lane),
        Poll::Ready(BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        })
    );
    assert_eq!(poll_next(&lane), Poll::Ready(BondProgressStep::Failed(err)));

    // Case 3: Accepted self-cancellation (Requested) still ends the bond lane with StartFailed.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (bond_id, mut bond_rx, lane) = attach_bond(&mut actor, 10.into());
    let _bond_cancel = cancel(&mut actor, bond_id);

    actor.handle_cancellation_result(bond_id, control(bond_id, true));
    assert_eq!(bond_rx.try_recv(), Ok(Err(WaiterError::Cancelled)));
    assert_eq!(
        poll_next(&lane),
        Poll::Ready(BondProgressStep::End(BondProgressEnd::StartFailed))
    );

    // Case 4: Accepted self-cancellation with deferred `ConnectionStateChanged(Disconnected)`
    // publishes `ConnectionLost` BEFORE `resolve_cancellation_outcome` marks `start_failed`.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (bond_id, _bond_rx, lane) = attach_bond(&mut actor, 10.into());
    actor.handle_ingress_event(BleEvent::BondStateChanged {
        command_id: Some(bond_id),
        connection_id: 10.into(),
        state: BondState::Bonding,
    });
    let _bond_cancel = cancel(&mut actor, bond_id);
    actor.handle_ingress_event(lost(10.into()));
    actor.handle_cancellation_result(bond_id, control(bond_id, true));
    assert_eq!(
        poll_next(&lane),
        Poll::Ready(BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        })
    );
    assert_eq!(
        poll_next(&lane),
        Poll::Ready(BondProgressStep::End(BondProgressEnd::ConnectionLost))
    );
}

#[test]
fn cancellation_resolution_preserves_buffered_scan_and_bound_notification_values() {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    use bleng_core::{
        AdvertisementObservation, NotificationEndReason, NotificationState, ScanStopReason,
        ScanStopResult,
    };

    use crate::lanes::{NotificationDelivery, NotificationEvent, NotificationSource, ScanEvent};
    use crate::runtime::shared::OperationSubmission;
    use crate::waiter::WaiterSender;

    // 1. ScanDelivery: buffered advertisement + deferred ScanStopped survive cancel Requested.
    let (mut actor, _rx, _lifecycle) = fixture();
    let (scan_cmd, _scan_rx) = actor.register_waiter(CommandRoute::ScanStart).unwrap();
    let scan_lane = actor.observations.install_scan_for_test(scan_cmd);
    let (dummy_tx, _dummy_rx) = WaiterSender::new();
    let scan_sub = OperationSubmission::<()>::new(scan_cmd, dummy_tx, true);
    scan_sub.attach_start_target(
        Arc::downgrade(&scan_lane) as std::sync::Weak<dyn crate::runtime::StartFailureTarget>
    );
    actor.reservations.reserve_scan_start(scan_cmd, 7.into());
    let completion = actor.reservations.attach_completion_observer(scan_cmd);
    scan_sub.observe_completion(completion);
    actor.handle_dispatch_result(scan_cmd, Ok(()));
    actor.handle_ingress_event(BleEvent::ScanStarted {
        command_id: scan_cmd,
        scan_id: 7.into(),
    });
    let ad = AdvertisementObservation {
        scan_session_id: 7.into(),
        peripheral_id: PeripheralId { value: 1 },
        local_name: Some("Peer".to_owned()),
        advertised_services: vec![],
        manufacturer_data: vec![],
        service_data: vec![],
        rssi: Some(-50),
        connectable: Some(true),
    };
    actor.handle_ingress_event(BleEvent::AdvertisementObserved {
        advertisement: ad.clone(),
    });
    let _scan_cancel = cancel(&mut actor, scan_cmd);
    actor.handle_ingress_event(BleEvent::ScanStopped {
        scan_id: 7.into(),
        result: ScanStopResult::Ok {
            reason: ScanStopReason::SystemSuspended,
        },
    });
    actor.handle_cancellation_result(scan_cmd, control(scan_cmd, true));

    let mut scan_fut1 = std::pin::pin!(scan_lane.next_event());
    assert_eq!(
        scan_fut1
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(ScanEvent::Advertisement { advertisement: ad }))
    );
    let mut scan_fut2 = std::pin::pin!(scan_lane.next_event());
    assert_eq!(
        scan_fut2
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(ScanEvent::Stopped {
            scan_id: 7.into(),
            result: ScanStopResult::Ok {
                reason: ScanStopReason::SystemSuspended,
            },
        }))
    );

    // 2. Bound NotificationDelivery: buffered value + deferred GattInvalidated survive cancel Requested.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (enable_id, _enable_rx) = reserve_notification_transition(&mut actor, false);
    let source = NotificationSource {
        connection: 10.into(),
        session: 30.into(),
        characteristic: 40.into(),
    };
    let lane = Arc::new(NotificationDelivery::new(enable_id, source));
    actor.observations.install_notification_for_test(&lane);
    let (dummy_tx, _dummy_rx) = WaiterSender::new();
    let sub = OperationSubmission::<()>::new(enable_id, dummy_tx, true);
    sub.attach_start_target(
        Arc::downgrade(&lane) as std::sync::Weak<dyn crate::runtime::StartFailureTarget>
    );
    let completion = actor.reservations.attach_completion_observer(enable_id);
    sub.observe_completion(completion);
    resolve_notification_dispatch(&mut actor, enable_id, Ok(()));

    // Bind subscription and deliver one value BEFORE cancel() is requested.
    actor.handle_ingress_event(BleEvent::NotificationStateChanged {
        command_id: enable_id,
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: 50.into(),
        characteristic_id: 40.into(),
        state: NotificationState::Enabled { actual_mode: None },
    });
    actor.handle_ingress_event(notification(10.into()));
    let _cancel = cancel(&mut actor, enable_id);
    actor.handle_ingress_event(BleEvent::GattInvalidated {
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
    });
    actor.handle_cancellation_result(enable_id, control(enable_id, true));

    let mut fut1 = std::pin::pin!(lane.next_event());
    assert_eq!(
        fut1.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(NotificationEvent::Value { value: vec![9] }))
    );
    let mut fut2 = std::pin::pin!(lane.next_event());
    assert_eq!(
        fut2.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(NotificationEvent::Ended(
            crate::lanes::NotificationEnd {
                reason: NotificationEndReason::GattInvalidated,
            }
        )))
    );
}

#[test]
fn overlapping_sibling_cancellation_defers_start_observer_actions_until_scope_releases() {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    use bleng_core::{BondState, NotificationEndReason, NotificationState};

    use crate::lanes::{
        BondProgressEnd, BondProgressStep, NotificationDelivery, NotificationEvent,
        NotificationSource,
    };
    use crate::runtime::shared::OperationSubmission;
    use crate::waiter::WaiterSender;

    // 1. Overlapping sibling read cancel + bound NotificationDelivery self-cancel:
    //    enable_id's Requested resolution arrives BEFORE read_id's cancel finishes.
    //    ResolveCancellation must be deferred behind read_id so deferred GattInvalidated
    //    publishes first and buffered Value + Ended(GattInvalidated) are never overtaken by StartFailed.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (read_id, _read_rx) = reserve_read(&mut actor, 41);
    let (enable_id, _enable_rx) = reserve_notification_transition(&mut actor, false);
    let source = NotificationSource {
        connection: 10.into(),
        session: 30.into(),
        characteristic: 40.into(),
    };
    let lane = Arc::new(NotificationDelivery::new(enable_id, source));
    actor.observations.install_notification_for_test(&lane);
    let (dummy_tx, _dummy_rx) = WaiterSender::new();
    let sub = OperationSubmission::<()>::new(enable_id, dummy_tx, true);
    sub.attach_start_target(
        Arc::downgrade(&lane) as std::sync::Weak<dyn crate::runtime::StartFailureTarget>
    );
    let completion = actor.reservations.attach_completion_observer(enable_id);
    sub.observe_completion(completion);
    resolve_notification_dispatch(&mut actor, enable_id, Ok(()));

    // Bind subscription and deliver one value BEFORE sibling read cancel starts, then
    // defer GattInvalidated behind sibling read cancel while enable_id itself resolves Requested.
    actor.handle_ingress_event(BleEvent::NotificationStateChanged {
        command_id: enable_id,
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: 50.into(),
        characteristic_id: 40.into(),
        state: NotificationState::Enabled { actual_mode: None },
    });
    actor.handle_ingress_event(notification(10.into()));
    let _read_cancel = cancel(&mut actor, read_id);
    let _enable_cancel = cancel(&mut actor, enable_id);
    actor.handle_ingress_event(BleEvent::GattInvalidated {
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
    });

    // enable_id resolves Requested while read_id still holds the connection's ScopedPublication.
    // Without DeferredStartAction, ResolveCancellation would stamp StartFailed now and wipe
    // the buffered value [9] before GattInvalidated publishes.
    actor.handle_cancellation_result(enable_id, control(enable_id, true));

    // Resolving read_id drains deferred GattInvalidated first, then runs DeferredStartAction.
    actor.handle_cancellation_result(read_id, control(read_id, false));
    let mut fut1 = std::pin::pin!(lane.next_event());
    assert_eq!(
        fut1.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(NotificationEvent::Value { value: vec![9] }))
    );
    let mut fut2 = std::pin::pin!(lane.next_event());
    assert_eq!(
        fut2.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(NotificationEvent::Ended(
            crate::lanes::NotificationEnd {
                reason: NotificationEndReason::GattInvalidated,
            }
        )))
    );

    // 2. Overlapping sibling read cancel + BondProgressDelivery self-cancel:
    //    bond_id already emitted Bonding, then read_id & bond_id cancel while Disconnected
    //    is deferred behind read_id. bond_id resolves Requested BEFORE read_id resolves.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (read_id, _read_rx) = reserve_read(&mut actor, 41);
    let (bond_id, _bond_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor.reservations.reserve_io(
        20.into(),
        bond_id,
        crate::runtime::reservations::IoKind::Bond(BondState::Bonded),
    );
    let bond_lane = actor
        .observations
        .install_bond_for_test(bond_id, 10.into(), BondState::Bonded);
    let (dummy_tx, _dummy_rx) = WaiterSender::new();
    let bond_sub = OperationSubmission::<()>::new(bond_id, dummy_tx, true);
    bond_sub.attach_start_target(
        Arc::downgrade(&bond_lane) as std::sync::Weak<dyn crate::runtime::StartFailureTarget>
    );
    let bond_completion = actor.reservations.attach_completion_observer(bond_id);
    bond_sub.observe_completion(bond_completion);
    actor.handle_dispatch_result(bond_id, Ok(()));

    actor.handle_ingress_event(BleEvent::BondStateChanged {
        command_id: Some(bond_id),
        connection_id: 10.into(),
        state: BondState::Bonding,
    });
    let _read_cancel = cancel(&mut actor, read_id);
    let _bond_cancel = cancel(&mut actor, bond_id);
    actor.handle_ingress_event(lost(10.into()));

    actor.handle_cancellation_result(bond_id, control(bond_id, true));
    // First step is the already-queued Bonding state; the terminal must still be pending until read_id resolves.
    {
        let mut step1 = std::pin::pin!(bond_lane.next_state());
        assert_eq!(
            step1.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Ok(BondProgressStep::State {
                state: BondState::Bonding,
                ended: false,
            }))
        );
        let mut bond_pending = std::pin::pin!(bond_lane.next_state());
        assert_eq!(
            bond_pending
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending,
            "bond ResolveCancellation must remain deferred behind sibling read cancel"
        );
    }

    actor.handle_cancellation_result(read_id, control(read_id, false));
    let mut step2 = std::pin::pin!(bond_lane.next_state());
    assert_eq!(
        step2.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(BondProgressStep::End(BondProgressEnd::ConnectionLost)))
    );

    // 3. Sibling-only read cancel + enable_notifications failing with CommandCompleted(Err)
    //    after Enabled + Value + GattInvalidated were all deferred behind read_id:
    //    RecordOperationFailure must wait until read_id resolves so Enabled + Value +
    //    GattInvalidated publish first.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (read_id, _read_rx) = reserve_read(&mut actor, 41);
    let (enable_id, _enable_rx) = reserve_notification_transition(&mut actor, false);
    let lane3 = Arc::new(NotificationDelivery::new(enable_id, source));
    actor.observations.install_notification_for_test(&lane3);
    let (dummy_tx, _dummy_rx) = WaiterSender::new();
    let sub3 = OperationSubmission::<()>::new(enable_id, dummy_tx, true);
    sub3.attach_start_target(
        Arc::downgrade(&lane3) as std::sync::Weak<dyn crate::runtime::StartFailureTarget>
    );
    let completion3 = actor.reservations.attach_completion_observer(enable_id);
    sub3.observe_completion(completion3);
    resolve_notification_dispatch(&mut actor, enable_id, Ok(()));

    let _read_cancel = cancel(&mut actor, read_id);
    actor.handle_ingress_event(BleEvent::NotificationStateChanged {
        command_id: enable_id,
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: 50.into(),
        characteristic_id: 40.into(),
        state: NotificationState::Enabled { actual_mode: None },
    });
    actor.handle_ingress_event(notification(10.into()));
    actor.handle_ingress_event(BleEvent::GattInvalidated {
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
    });
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: enable_id,
        error: Some(bleng_core::BleEventError {
            category: bleng_core::BleErrorCategory::Gatt,
            message: "late cccd error".into(),
            platform_details: None,
        }),
    });
    {
        let mut pending = std::pin::pin!(lane3.next_event());
        assert_eq!(
            pending
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending,
            "RecordOperationFailure must remain deferred while sibling read cancel holds ScopedPublication"
        );
    }
    actor.handle_cancellation_result(read_id, control(read_id, false));
    let mut f1 = std::pin::pin!(lane3.next_event());
    assert_eq!(
        f1.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(NotificationEvent::Value { value: vec![9] }))
    );
    let mut f2 = std::pin::pin!(lane3.next_event());
    assert_eq!(
        f2.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(NotificationEvent::Ended(
            crate::lanes::NotificationEnd {
                reason: NotificationEndReason::GattInvalidated,
            }
        )))
    );

    // 4. Retried cancellation under an overlapping sibling cancellation must not deadlock:
    //    cancel attempt #1 on enable_id resolves NotInFlight before completion while read_id
    //    keeps ScopedPublication deferred; attempt #2 later resolves Requested after Enabled +
    //    CommandCompleted(Ok) were deferred. No stale requested=false action may poison attempt #2.
    let (mut actor, _rx, _lifecycle) = fixture();
    ready_connection(&mut actor);
    let (read_id, _read_rx) = reserve_read(&mut actor, 41);
    let (enable_id, _enable_rx) = reserve_notification_transition(&mut actor, false);
    let lane4 = Arc::new(NotificationDelivery::new(enable_id, source));
    actor.observations.install_notification_for_test(&lane4);
    let (dummy_tx, _dummy_rx) = WaiterSender::new();
    let sub4 = OperationSubmission::<()>::new(enable_id, dummy_tx, true);
    sub4.attach_start_target(
        Arc::downgrade(&lane4) as std::sync::Weak<dyn crate::runtime::StartFailureTarget>
    );
    let completion4 = actor.reservations.attach_completion_observer(enable_id);
    sub4.observe_completion(completion4);
    resolve_notification_dispatch(&mut actor, enable_id, Ok(()));

    let _read_cancel = cancel(&mut actor, read_id);
    let _enable_cancel_1 = cancel(&mut actor, enable_id);
    // Attempt #1 resolves non-Requested (NotInFlight) BEFORE any completion for enable_id.
    actor.handle_cancellation_result(enable_id, Ok(CancelOutcome::NotInFlight));

    // Attempt #2 is retried while read_id is still cancelling.
    let _enable_cancel_2 = cancel(&mut actor, enable_id);
    actor.handle_ingress_event(BleEvent::NotificationStateChanged {
        command_id: enable_id,
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: 50.into(),
        characteristic_id: 40.into(),
        state: NotificationState::Enabled { actual_mode: None },
    });
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: enable_id,
        error: None,
    });
    // read_id resolves while enable_id attempt #2 is still awaiting cancellation.
    actor.handle_cancellation_result(read_id, control(read_id, false));
    // Attempt #2 resolves Requested: NotificationStateChanged(Enabled) is suppressed,
    // and AcceptCancellation must mark lane4 StartFailed rather than deadlocking!
    actor.handle_cancellation_result(enable_id, control(enable_id, true));

    let mut f4 = std::pin::pin!(lane4.next_event());
    assert_eq!(
        f4.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Err(crate::lanes::NotificationDeliveryError::StartFailed))
    );
}

#[test]
fn rejected_enable_after_post_invalidation_suppression_or_control_purge_still_faults() {
    // Path A: Register an active sibling subscription (sub=51, char=41) so GattInvalidated sets
    // `invalidation_gate` and routes all 48 sibling NotificationReceived events into sub=50's
    // `dispatch_pending_events`, filling `MAX_BUFFERED_DATA_EVENTS` (48). Then sub=50's own
    // NotificationReceived hits `has_earlier_subscription_terminal` + `record_discarded` and is
    // suppressed with zero sub=50 events remaining in `events`. Rejected enable MUST still fault.
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    {
        let (sib_id, mut sib_result) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor
            .reservations
            .test_connections()
            .reserve_notification_enable(
                20.into(),
                sib_id,
                51.into(),
                30.into(),
                41.into(),
                bleng_core::NotificationModeRequest::PlatformDefault,
            );
        actor.handle_ingress_event(BleEvent::NotificationStateChanged {
            command_id: sib_id,
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: 51.into(),
            characteristic_id: 41.into(),
            state: bleng_core::NotificationState::Enabled {
                actual_mode: Some(bleng_core::NotificationMode::Notification),
            },
        });
        actor.handle_ingress_event(terminal(sib_id));
        resolve_notification_dispatch(&mut actor, sib_id, Ok(()));
        assert!(sib_result.try_recv().is_ok());
    }
    let (id, mut result) = reserve_notification_transition(&mut actor, false);
    drain(&mut rx);

    actor.handle_ingress_event(BleEvent::GattInvalidated {
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
    });
    for index in 0..48_u8 {
        actor.handle_ingress_event(BleEvent::NotificationReceived {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: 51.into(),
            characteristic_id: 41.into(),
            value: vec![index],
        });
    }
    // Verify none of the 48 sibling notifications escaped dispatch buffering.
    assert!(
        drain(&mut rx).is_empty(),
        "sibling notifications must fill dispatch_pending_events via invalidation_gate"
    );
    actor.handle_ingress_event(BleEvent::NotificationReceived {
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: 50.into(),
        characteristic_id: 40.into(),
        value: vec![0xEE],
    });
    let err = bleng_core::CommandDispatchError::InvalidState {
        detail: "rejected enable".into(),
    };
    resolve_notification_dispatch(&mut actor, id, Err(err.clone()));
    assert_eq!(
        lifecycle.phase(),
        RuntimePhase::Faulted,
        "post-invalidation suppressed enable value must still trigger DispatchEvidenceConflict"
    );
    assert_eq!(
        result.try_recv(),
        Ok(Err(WaiterError::DispatchRejected(err)))
    );

    // Path B: GattInvalidated + 48 enable values + 16 more GattInvalidated triggers
    // purge_dead_post_terminal_notifications(). Rejected enable MUST still fault.
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    let (id, mut result) = reserve_notification_transition(&mut actor, false);
    drain(&mut rx);

    actor.handle_ingress_event(BleEvent::GattInvalidated {
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
    });
    for index in 0..48_u8 {
        actor.handle_ingress_event(BleEvent::NotificationReceived {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: 50.into(),
            characteristic_id: 40.into(),
            value: vec![index],
        });
    }
    for _ in 0..16 {
        actor.handle_ingress_event(BleEvent::GattInvalidated {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
        });
    }
    let err = bleng_core::CommandDispatchError::InvalidState {
        detail: "rejected enable after purge".into(),
    };
    resolve_notification_dispatch(&mut actor, id, Err(err.clone()));
    assert_eq!(
        lifecycle.phase(),
        RuntimePhase::Faulted,
        "purged post-invalidation enable values must still trigger DispatchEvidenceConflict"
    );
    assert_eq!(
        result.try_recv(),
        Ok(Err(WaiterError::DispatchRejected(err)))
    );
}

#[test]
fn accepted_disable_cancellation_preserves_notification_disabled_terminal() {
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    let (disable_id, _result) = reserve_notification_transition(&mut actor, true);
    resolve_notification_dispatch(&mut actor, disable_id, Ok(()));
    drain(&mut rx);

    assert!(
        actor
            .reservations
            .request_cancellation(disable_id)
            .is_some()
    );
    // Native stack already disabled CCCD and emitted NotificationStateChanged(Disabled) while
    // cancellation was pending.
    let disabled = notification_state(disable_id, true);
    actor.handle_ingress_event(disabled.clone());
    // Fill data budget with sibling notifications and send a post-Disabled value for sub=50
    // (which will be suppressed because `disabled` is in the buffer).
    for index in 0..48_u8 {
        actor.handle_ingress_event(BleEvent::NotificationReceived {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: 51.into(),
            characteristic_id: 41.into(),
            value: vec![index],
        });
    }
    actor.handle_ingress_event(BleEvent::NotificationReceived {
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        subscription_id: 50.into(),
        characteristic_id: 40.into(),
        value: vec![0xAA],
    });
    assert!(drain(&mut rx).is_empty());

    // Cancellation resolves `Requested`: `NotificationStateChanged(Disabled)` must NOT be stripped.
    actor.handle_cancellation_result(disable_id, control(disable_id, true));
    let published = drain(&mut rx);
    assert!(
        published.contains(&disabled),
        "NotificationStateChanged(Disabled) must survive accepted DisableNotifications cancellation: {published:?}"
    );
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);
}

#[test]
fn overflow_across_too_many_distinct_subscriptions_fails_closed_boundedly() {
    let (mut actor, mut rx, lifecycle) = fixture();
    ready_connection(&mut actor);
    let (read_id, _result) = reserve_read(&mut actor, 41);
    actor.handle_dispatch_result(read_id, Ok(()));
    drain(&mut rx);

    assert!(actor.reservations.request_cancellation(read_id).is_some());
    // 48 distinct subscriptions fill MAX_BUFFERED_DATA_EVENTS, then 49 more force >48 distinct
    // subscriptions into `overflowed_subscriptions`, which must fail closed with BufferOverflow
    // rather than growing unboundedly.
    for sub_id in 1_u64..=100 {
        if lifecycle.phase() == RuntimePhase::Faulted {
            break;
        }
        actor.handle_ingress_event(BleEvent::NotificationReceived {
            connection_id: 10.into(),
            gatt_session_id: 30.into(),
            subscription_id: sub_id.into(),
            characteristic_id: 40.into(),
            value: vec![1],
        });
    }
    assert_eq!(
        lifecycle.phase(),
        RuntimePhase::Faulted,
        "exceeding MAX_TRACKED_SUBSCRIPTIONS distinct overflows must fail closed"
    );
}

#[test]
fn accepted_connect_cancellation_preserves_link_teardown_and_retires_child_waiters() {
    // 1. Accepted connect cancellation must NEVER strip/suppress ConnectionStateChanged(Disconnected).
    let (mut actor, mut rx, lifecycle) = fixture();
    let (connect_id, _connect_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor
        .reservations
        .reserve_connection(20.into(), connect_id, 10.into());
    actor.handle_dispatch_result(connect_id, Ok(()));
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(connect_id),
        connection_id: 10.into(),
        result: bleng_core::ConnectionStateResult::Ok {
            state: bleng_core::ConnectionState::Connected,
        },
    });
    drain(&mut rx);

    assert!(
        actor
            .reservations
            .request_cancellation(connect_id)
            .is_some()
    );
    let disconnected = BleEvent::ConnectionStateChanged {
        command_id: Some(connect_id),
        connection_id: 10.into(),
        result: bleng_core::ConnectionStateResult::Ok {
            state: bleng_core::ConnectionState::Disconnected,
        },
    };
    actor.handle_ingress_event(disconnected.clone());
    actor.handle_cancellation_result(connect_id, control(connect_id, true));
    let published = drain(&mut rx);
    assert!(
        published.contains(&disconnected),
        "ConnectionStateChanged(Disconnected) must survive accepted Connect cancellation: {published:?}"
    );
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);

    // 2. Child waiter admitted after Connected must settle with Disconnected if Connect then fails
    //    via CommandCompleted(Err) without a separate ConnectionStateChanged(Disconnected).
    let (mut actor, mut rx, lifecycle) = fixture();
    let (connect_id, mut connect_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor
        .reservations
        .reserve_connection(20.into(), connect_id, 10.into());
    actor.handle_dispatch_result(connect_id, Ok(()));
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(connect_id),
        connection_id: 10.into(),
        result: bleng_core::ConnectionStateResult::Ok {
            state: bleng_core::ConnectionState::Connected,
        },
    });
    let (bond_id, mut bond_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor.reservations.reserve_io(
        20.into(),
        bond_id,
        crate::runtime::reservations::IoKind::Bond(bleng_core::BondState::Bonded),
    );
    let bond_lane =
        actor
            .observations
            .install_bond_for_test(bond_id, 10.into(), bleng_core::BondState::Bonded);
    actor.handle_dispatch_result(bond_id, Ok(()));
    drain(&mut rx);

    let err = bleng_core::BleEventError {
        category: bleng_core::BleErrorCategory::Connection,
        message: "link dropped".into(),
        platform_details: None,
    };
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: connect_id,
        error: Some(err.clone()),
    });
    assert_eq!(connect_rx.try_recv(), Ok(Err(WaiterError::Operation(err))));
    assert_eq!(
        bond_rx.try_recv(),
        Ok(Err(WaiterError::Disconnected)),
        "child waiter admitted after Connected must settle Disconnected on Connect failure"
    );
    let mut next_state = std::pin::pin!(bond_lane.next_state());
    assert_eq!(
        next_state
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
        std::task::Poll::Ready(Ok(crate::lanes::BondProgressStep::End(
            crate::lanes::BondProgressEnd::ConnectionLost,
        ))),
        "child BondProgressDelivery must end with ConnectionLost when Connect fails"
    );
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);

    // 3. Connect failure after Connected while RemoveBond holds the reservation must STILL
    //    immediately settle non-surviving child waiters, end child lanes, and revoke GattSessionValidity.
    let (mut actor, mut rx, lifecycle) = fixture();
    let (connect_id, mut connect_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor
        .reservations
        .reserve_connection(20.into(), connect_id, 10.into());
    actor.handle_dispatch_result(connect_id, Ok(()));
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(connect_id),
        connection_id: 10.into(),
        result: bleng_core::ConnectionStateResult::Ok {
            state: bleng_core::ConnectionState::Connected,
        },
    });
    // Admit RemoveBond (retirement blocker, survives disconnect) + ReadRssi (non-surviving child).
    let (remove_bond_id, mut remove_bond_rx) = actor
        .register_disconnect_waiter_for_test(10.into())
        .unwrap();
    actor.reservations.reserve_io(
        20.into(),
        remove_bond_id,
        crate::runtime::reservations::IoKind::Bond(bleng_core::BondState::None),
    );
    actor.handle_dispatch_result(remove_bond_id, Ok(()));
    let (rssi_id, mut rssi_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor.reservations.reserve_io(
        20.into(),
        rssi_id,
        crate::runtime::reservations::IoKind::Rssi,
    );
    actor.handle_dispatch_result(rssi_id, Ok(()));
    drain(&mut rx);

    let err2 = bleng_core::BleEventError {
        category: bleng_core::BleErrorCategory::Connection,
        message: "connect failed while remove_bond pending".into(),
        platform_details: None,
    };
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: connect_id,
        error: Some(err2.clone()),
    });
    assert_eq!(connect_rx.try_recv(), Ok(Err(WaiterError::Operation(err2))));
    assert_eq!(
        rssi_rx.try_recv(),
        Ok(Err(WaiterError::Disconnected)),
        "non-surviving child waiter must settle immediately even while RemoveBond blocks retirement"
    );
    assert!(
        remove_bond_rx.try_recv().is_err(),
        "RemoveBond must continue surviving disconnect"
    );
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);

    // 4. ConnectionStateChanged(Some(connect_cmd), Err) must buffer behind a pre-dispatch child
    //    so early BondStateChanged(Bonding) is delivered BEFORE ConnectionLost on dispatch Ok(()).
    let (mut actor, mut rx, lifecycle) = fixture();
    let (connect_id, _connect_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor
        .reservations
        .reserve_connection(20.into(), connect_id, 10.into());
    actor.handle_dispatch_result(connect_id, Ok(()));
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(connect_id),
        connection_id: 10.into(),
        result: bleng_core::ConnectionStateResult::Ok {
            state: bleng_core::ConnectionState::Connected,
        },
    });
    let (bond_id, _bond_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor.reservations.reserve_io(
        20.into(),
        bond_id,
        crate::runtime::reservations::IoKind::Bond(bleng_core::BondState::Bonded),
    );
    let bond_lane =
        actor
            .observations
            .install_bond_for_test(bond_id, 10.into(), bleng_core::BondState::Bonded);
    drain(&mut rx);

    // Early Bonding callback + connect error arrive BEFORE bond dispatch resolves.
    actor.handle_ingress_event(BleEvent::BondStateChanged {
        command_id: Some(bond_id),
        connection_id: 10.into(),
        state: bleng_core::BondState::Bonding,
    });
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(connect_id),
        connection_id: 10.into(),
        result: bleng_core::ConnectionStateResult::Err {
            error: bleng_core::BleEventError {
                category: bleng_core::BleErrorCategory::Connection,
                message: "connect aborted".into(),
                platform_details: None,
            },
        },
    });
    // Neither event may overtake pre-dispatch buffering.
    assert!(drain(&mut rx).is_empty());
    actor.handle_dispatch_result(bond_id, Ok(()));
    // Replayed in causal order: Bonding first, then ConnectionLost.
    let mut step1 = std::pin::pin!(bond_lane.next_state());
    assert_eq!(
        step1
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
        std::task::Poll::Ready(Ok(crate::lanes::BondProgressStep::State {
            state: bleng_core::BondState::Bonding,
            ended: false,
        }))
    );
    let mut step2 = std::pin::pin!(bond_lane.next_state());
    assert_eq!(
        step2
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
        std::task::Poll::Ready(Ok(crate::lanes::BondProgressStep::End(
            crate::lanes::BondProgressEnd::ConnectionLost,
        )))
    );
    assert_eq!(lifecycle.phase(), RuntimePhase::Open);
}

#[test]
fn connect_failure_c5r5_edge_cases() {
    let conn_err = |msg: &str| bleng_core::BleEventError {
        category: bleng_core::BleErrorCategory::Connection,
        message: msg.into(),
        platform_details: None,
    };

    // 1a. Defect 1: CommandCompleted(connect_cmd, Err) buffers behind pre-dispatch CreateBond so
    //     early Bonding replays BEFORE ConnectionLost on dispatch Ok(()).
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, _connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        let (bond_id, _bond_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor.reservations.reserve_io(
            20.into(),
            bond_id,
            crate::runtime::reservations::IoKind::Bond(bleng_core::BondState::Bonded),
        );
        let bond_lane = actor.observations.install_bond_for_test(
            bond_id,
            10.into(),
            bleng_core::BondState::Bonded,
        );
        drain(&mut rx);

        actor.handle_ingress_event(BleEvent::BondStateChanged {
            command_id: Some(bond_id),
            connection_id: 10.into(),
            state: bleng_core::BondState::Bonding,
        });
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: Some(conn_err("connect terminal failed")),
        });
        assert!(drain(&mut rx).is_empty());
        actor.handle_dispatch_result(bond_id, Ok(()));
        let mut s1 = std::pin::pin!(bond_lane.next_state());
        assert_eq!(
            s1.as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
            std::task::Poll::Ready(Ok(crate::lanes::BondProgressStep::State {
                state: bleng_core::BondState::Bonding,
                ended: false,
            }))
        );
        let mut s2 = std::pin::pin!(bond_lane.next_state());
        assert_eq!(
            s2.as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
            std::task::Poll::Ready(Ok(crate::lanes::BondProgressStep::End(
                crate::lanes::BondProgressEnd::ConnectionLost,
            )))
        );
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }

    // 1b. Defect 1 (rejected child): CommandCompleted(connect_cmd, Err) buffered behind a rejected
    //     CreateBond replays cleanly without faulting and leaves bond_lane as StartFailed.
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, _connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        let (bond_id, _bond_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let (dummy_tx, _dummy_rx) = crate::waiter::WaiterSender::new();
        let submission =
            crate::runtime::shared::OperationSubmission::<()>::new(bond_id, dummy_tx, true);
        let bond_lane = actor.observations.install_bond_for_test(
            bond_id,
            10.into(),
            bleng_core::BondState::Bonded,
        );
        submission.attach_start_target(std::sync::Arc::downgrade(&bond_lane)
            as std::sync::Weak<dyn crate::runtime::StartFailureTarget>);
        actor.reservations.reserve_io(
            20.into(),
            bond_id,
            crate::runtime::reservations::IoKind::Bond(bleng_core::BondState::Bonded),
        );
        let completion = actor.reservations.attach_completion_observer(bond_id);
        submission.observe_completion(completion);
        drain(&mut rx);

        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: Some(conn_err("connect terminal failed")),
        });
        actor.handle_dispatch_result(
            bond_id,
            Err(bleng_core::CommandDispatchError::InvalidState {
                detail: "already dropped".into(),
            }),
        );
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
        let mut s1 = std::pin::pin!(bond_lane.next_state());
        assert_eq!(
            s1.as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
            std::task::Poll::Ready(Ok(crate::lanes::BondProgressStep::End(
                crate::lanes::BondProgressEnd::StartFailed,
            )))
        );
    }

    // 2. Defect 2: Overlapping cancellations (`read_cmd` + `bond_cmd`) with deferred
    //    CommandCompleted(connect_cmd, Err) retire connection lanes BEFORE deferred_start_actions,
    //    so BondProgressDelivery ends with ConnectionLost (not StartFailed).
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, _connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        let (rssi_id, _rssi_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor.reservations.reserve_io(
            20.into(),
            rssi_id,
            crate::runtime::reservations::IoKind::Rssi,
        );
        actor.handle_dispatch_result(rssi_id, Ok(()));
        let (bond_id, _bond_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor.reservations.reserve_io(
            20.into(),
            bond_id,
            crate::runtime::reservations::IoKind::Bond(bleng_core::BondState::Bonded),
        );
        let bond_lane = actor.observations.install_bond_for_test(
            bond_id,
            10.into(),
            bleng_core::BondState::Bonded,
        );
        actor.handle_dispatch_result(bond_id, Ok(()));
        drain(&mut rx);

        assert!(actor.reservations.request_cancellation(rssi_id).is_some());
        assert!(actor.reservations.request_cancellation(bond_id).is_some());
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: Some(conn_err("connect failed during overlapping cancels")),
        });
        // bond_id cancellation resolves first while rssi_id still holds ScopedPublication.
        actor.handle_cancellation_result(bond_id, control(bond_id, true));
        // rssi_id cancellation releases the scope -> retire_connection_lanes must precede AcceptCancellation.
        actor.handle_cancellation_result(rssi_id, control(rssi_id, false));
        let mut s1 = std::pin::pin!(bond_lane.next_state());
        assert_eq!(
            s1.as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
            std::task::Poll::Ready(Ok(crate::lanes::BondProgressStep::End(
                crate::lanes::BondProgressEnd::ConnectionLost,
            )))
        );
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }

    // 3. Defect 3: Failed Disconnect while CommandCompleted(connect_cmd, Err) is deferred behind
    //    a cancelling sibling must NOT clear operator_disconnect (`ConnectionEndReason::Requested`).
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, _connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let conn_lane = actor.observations.install_connection_for_test(connect_id);
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        let (rssi_id, _rssi_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor.reservations.reserve_io(
            20.into(),
            rssi_id,
            crate::runtime::reservations::IoKind::Rssi,
        );
        actor.handle_dispatch_result(rssi_id, Ok(()));
        assert!(actor.reservations.request_cancellation(rssi_id).is_some());

        let (disc_id, _disc_rx) = actor
            .register_disconnect_waiter_for_test(10.into())
            .unwrap();
        actor.reservations.reserve_disconnect(20.into(), disc_id);
        actor
            .observations
            .expect_operator_disconnect(connect_id, 10.into());
        actor.handle_dispatch_result(disc_id, Ok(()));
        drain(&mut rx);

        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: Some(conn_err("connect failed while deferred")),
        });
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: disc_id,
            error: Some(conn_err("disconnect timeout")),
        });
        actor.handle_cancellation_result(rssi_id, control(rssi_id, false));
        let mut ended = std::pin::pin!(conn_lane.next_end());
        let end = match ended
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(Ok(end)) => end,
            other => panic!("expected ConnectionLane ended, got {other:?}"),
        };
        assert_eq!(end.reason, bleng_core::ConnectionEndReason::Requested);
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }

    // 4. Defect 4: Accepted DisconnectReservation completes when connect_cmd emits Ok(Disconnected)
    //    (while ordinary Io rejection preserves the reviewed DispatchEvidenceConflict policy for
    //    commanded Ok(Disconnected), replaying only connect error / passive loss).
    {
        let (mut actor2, mut rx2, lifecycle2) = fixture();
        let (connect_id2, _c2) = actor2
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor2
            .reservations
            .reserve_connection(20.into(), connect_id2, 10.into());
        actor2.handle_dispatch_result(connect_id2, Ok(()));
        actor2.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id2),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        let (disc_id2, mut disc_rx2) = actor2
            .register_disconnect_waiter_for_test(10.into())
            .unwrap();
        actor2.reservations.reserve_disconnect(20.into(), disc_id2);
        actor2.handle_dispatch_result(disc_id2, Ok(()));
        drain(&mut rx2);

        actor2.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id2),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Disconnected,
            },
        });
        actor2.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: disc_id2,
            error: None,
        });
        assert_eq!(
            disc_rx2.try_recv(),
            Ok(Ok(crate::waiter::WaiterSuccess::Disconnected(10.into())))
        );
        assert!(
            actor2
                .reservations
                .connection_for_command(connect_id2)
                .is_none()
        );
        assert_eq!(lifecycle2.phase(), RuntimePhase::Open);
    }

    // 5. Defect 5: Duplicate CommandCompleted(connect_cmd, Err) after CommandCompleted(connect_cmd, Ok)
    //    must NOT revoke GattSessionValidity or destroy committed GATT database.
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, _c) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: None,
        });
        let (disc_id, _d) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let validity = tokio_util::sync::CancellationToken::new();
        actor.reservations.reserve_gatt_discovery(
            20.into(),
            disc_id,
            30.into(),
            Some(validity.clone().drop_guard()),
        );
        actor.handle_dispatch_result(disc_id, Ok(()));
        actor.handle_ingress_event(BleEvent::GattDiscovered {
            command_id: disc_id,
            database: bleng_core::GattDatabase {
                connection_id: 10.into(),
                gatt_session_id: 30.into(),
                services: Vec::new(),
            },
        });
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: disc_id,
            error: None,
        });
        drain(&mut rx);
        assert!(!validity.is_cancelled());

        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: Some(conn_err("stray duplicate connect error")),
        });
        assert!(
            !validity.is_cancelled(),
            "duplicate CommandCompleted(connect_cmd, Err) after Ok must not revoke GATT validity"
        );
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }

    // 6. Defect 6: Faulted runtime before handle_cancellation_result must NOT stamp synthetic
    //    ConnectionLost / Unrequested on unrevoked lanes before observations.revoke().
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, _c) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let conn_lane = actor.observations.install_connection_for_test(connect_id);
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        let (rssi_id, _r) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor.reservations.reserve_io(
            20.into(),
            rssi_id,
            crate::runtime::reservations::IoKind::Rssi,
        );
        actor.handle_dispatch_result(rssi_id, Ok(()));
        assert!(actor.reservations.request_cancellation(rssi_id).is_some());
        drain(&mut rx);

        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Err {
                error: conn_err("real connect failure"),
            },
        });
        // Runtime faults before cancellation resolves and before observations.revoke().
        lifecycle.fault();
        actor.handle_cancellation_result(rssi_id, Err(WaiterError::TransportFault));
        actor.observations.revoke();
        let mut ended = std::pin::pin!(conn_lane.next_end());
        let end = match ended
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(Ok(end)) => end,
            other => panic!("expected ConnectionLane ended, got {other:?}"),
        };
        assert_eq!(end.reason, bleng_core::ConnectionEndReason::OwnerClosed);
    }

    // 7. C5R6 Defect 1: Duplicate CommandCompleted(connect_cmd, Ok) arriving while an earlier
    //    CommandCompleted(connect_cmd, Err) is buffered behind a pre-dispatch child must NOT
    //    overtake the Err terminal (tested for both accepted and rejected child dispatch).
    for accept_child in [true, false] {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, mut connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        let (rssi_id, mut rssi_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor.reservations.reserve_io(
            20.into(),
            rssi_id,
            crate::runtime::reservations::IoKind::Rssi,
        );
        drain(&mut rx);

        let err = conn_err("authoritative connect failure");
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: Some(err.clone()),
        });
        // Duplicate Ok arrives before rssi_id dispatch resolves.
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: None,
        });
        assert!(
            connect_rx.try_recv().is_err(),
            "duplicate Ok must not overtake buffered Err behind pre-dispatch child"
        );
        if accept_child {
            actor.handle_dispatch_result(rssi_id, Ok(()));
            assert_eq!(rssi_rx.try_recv(), Ok(Err(WaiterError::Disconnected)));
        } else {
            actor.handle_dispatch_result(
                rssi_id,
                Err(bleng_core::CommandDispatchError::InvalidState {
                    detail: "rejected".into(),
                }),
            );
            assert!(matches!(
                rssi_rx.try_recv(),
                Ok(Err(WaiterError::DispatchRejected(_)))
            ));
        }
        assert_eq!(connect_rx.try_recv(), Ok(Err(WaiterError::Operation(err))));
        assert!(
            actor
                .reservations
                .connection_for_command(connect_id)
                .is_none()
        );
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }

    // 8. C5R7 Defect 1: CommandCompleted(connect_cmd, Ok) must NOT overtake buffered
    //    ConnectionStateChanged(None, Disconnected) or ConnectionStateChanged(Some(connect_cmd), Err)
    //    behind a pre-dispatch child and falsely settle connect with Ok(Connected).
    for passive_drop in [true, false] {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, mut connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        let (rssi_id, _rssi_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        actor.reservations.reserve_io(
            20.into(),
            rssi_id,
            crate::runtime::reservations::IoKind::Rssi,
        );
        drain(&mut rx);

        let err = conn_err("connect aborted before terminal");
        if passive_drop {
            actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id: 10.into(),
                result: bleng_core::ConnectionStateResult::Ok {
                    state: bleng_core::ConnectionState::Disconnected,
                },
            });
        } else {
            actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
                command_id: Some(connect_id),
                connection_id: 10.into(),
                result: bleng_core::ConnectionStateResult::Err { error: err.clone() },
            });
        }
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: None,
        });
        assert!(
            connect_rx.try_recv().is_err(),
            "CommandCompleted(connect, Ok) must not overtake buffered link-end ConnectionStateChanged"
        );
        actor.handle_dispatch_result(
            rssi_id,
            Err(bleng_core::CommandDispatchError::InvalidState {
                detail: "dropped".into(),
            }),
        );
        let expected = if passive_drop {
            Err(WaiterError::Disconnected)
        } else {
            Err(WaiterError::Operation(err))
        };
        assert_eq!(connect_rx.try_recv(), Ok(expected));
        assert!(
            actor
                .reservations
                .connection_for_command(connect_id)
                .is_none()
        );
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }

    // 9. C5R7 Defect 2: Late Connected after connect failure (retained root OR pre-dispatch
    //    Disconnect) must be dropped as foreign and never transition ConnectionLane to Linked/Ended.
    {
        // Path A: Retained failed root pinned by accepted Disconnect.
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, mut connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let conn_lane = actor.observations.install_connection_for_test(connect_id);
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        let (disc_id, _disc_rx) = actor
            .register_disconnect_waiter_for_test(10.into())
            .unwrap();
        actor.reservations.reserve_disconnect(20.into(), disc_id);
        actor
            .observations
            .expect_operator_disconnect(connect_id, 10.into());
        actor.handle_dispatch_result(disc_id, Ok(()));
        drain(&mut rx);

        let err = conn_err("connect failed before Connected");
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: Some(err.clone()),
        });
        assert_eq!(connect_rx.try_recv(), Ok(Err(WaiterError::Operation(err))));
        // Late zombie Connected arrives while root is still retained by Disconnect.
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        assert!(!conn_lane.is_connected());
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: disc_id,
            error: None,
        });
        let mut ended = std::pin::pin!(conn_lane.next_end());
        assert_eq!(
            ended
                .as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
            std::task::Poll::Pending,
            "failed connect must never fabricate ConnectionEnd on late zombie Connected"
        );
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);

        // Path B: Pre-dispatch Disconnect before Connected buffers late Connected behind connect Err.
        let (mut actor2, mut rx2, lifecycle2) = fixture();
        let (connect_id2, mut connect_rx2) = actor2
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let conn_lane2 = actor2.observations.install_connection_for_test(connect_id2);
        actor2
            .reservations
            .reserve_connection(20.into(), connect_id2, 10.into());
        actor2.handle_dispatch_result(connect_id2, Ok(()));
        let (disc_id2, _disc_rx2) = actor2
            .register_disconnect_waiter_for_test(10.into())
            .unwrap();
        actor2.reservations.reserve_disconnect(20.into(), disc_id2);
        actor2
            .observations
            .expect_operator_disconnect(connect_id2, 10.into());
        drain(&mut rx2);

        let err2 = conn_err("connect failed before pre-dispatch disconnect");
        actor2.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id2),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Err {
                error: err2.clone(),
            },
        });
        actor2.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id2),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        actor2.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id2,
            error: None,
        });
        assert!(!conn_lane2.is_connected());
        actor2.handle_dispatch_result(
            disc_id2,
            Err(bleng_core::CommandDispatchError::InvalidState {
                detail: "connect failed".into(),
            }),
        );
        assert_eq!(
            connect_rx2.try_recv(),
            Ok(Err(WaiterError::Operation(err2)))
        );
        assert!(!conn_lane2.is_connected());
        let mut ended2 = std::pin::pin!(conn_lane2.next_end());
        assert_eq!(
            ended2
                .as_mut()
                .poll(&mut std::task::Context::from_waker(std::task::Waker::noop())),
            std::task::Poll::Pending
        );
        assert_eq!(lifecycle2.phase(), RuntimePhase::Open);
    }

    // 10. C5R8 Defect 1: Mismatched (Some(connect_cmd), unreserved_conn) Err/Disconnected must be
    //     dropped by is_foreign_disconnect and never brick ConnectionLane into ConnectFailed.
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, mut connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let conn_lane = actor.observations.install_connection_for_test(connect_id);
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        drain(&mut rx);

        // Mismatched unreserved connection_id = 99 with connect_id must be ignored as foreign.
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 99.into(),
            result: bleng_core::ConnectionStateResult::Err {
                error: conn_err("foreign unreserved connection"),
            },
        });
        assert!(drain(&mut rx).is_empty());

        // Real Connected + CommandCompleted(Ok) still binds ConnectionLane normally.
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: None,
        });
        assert_eq!(
            connect_rx.try_recv(),
            Ok(Ok(crate::waiter::WaiterSuccess::Connected(10.into())))
        );
        assert!(conn_lane.is_connected());
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }

    // 11. C5R9 Defect 1: Duplicate CommandCompleted(connect_cmd, Err) after CommandCompleted(connect_cmd, Ok)
    //     before Connected must NOT brick ConnectionLane into Phase::ConnectFailed.
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, mut connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let conn_lane = actor.observations.install_connection_for_test(connect_id);
        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        drain(&mut rx);

        // Terminal-first Ok wins as authoritative first terminal.
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: None,
        });
        // Stray duplicate Err must be ignored by both reservations and ConnectionLane.
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: Some(conn_err("stray duplicate connect error before Connected")),
        });
        // Real Connected arrives -> ConnectionLane binds to Linked(10).
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        assert_eq!(
            connect_rx.try_recv(),
            Ok(Ok(crate::waiter::WaiterSuccess::Connected(10.into())))
        );
        assert!(conn_lane.is_connected());
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }

    // 12. C5R9 Defect 2: Pre-admission (Some(connect_cmd), unreserved_conn) Err/Disconnected
    //     arriving after ConnectionLane is installed but before reserve_connection is dropped
    //     as foreign and cannot brick ConnectionLane.
    {
        let (mut actor, mut rx, lifecycle) = fixture();
        let (connect_id, mut connect_rx) = actor
            .register_waiter(CommandRoute::Connection {
                connection_id: 10.into(),
            })
            .unwrap();
        let conn_lane = actor.observations.install_connection_for_test(connect_id);
        // Ingress arrives BEFORE actor.reservations.reserve_connection(...) runs.
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 99.into(),
            result: bleng_core::ConnectionStateResult::Err {
                error: conn_err("pre-admission stray disconnect"),
            },
        });
        assert!(drain(&mut rx).is_empty());

        actor
            .reservations
            .reserve_connection(20.into(), connect_id, 10.into());
        actor.handle_dispatch_result(connect_id, Ok(()));
        actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
            command_id: Some(connect_id),
            connection_id: 10.into(),
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Connected,
            },
        });
        actor.handle_ingress_event(BleEvent::CommandCompleted {
            command_id: connect_id,
            error: None,
        });
        assert_eq!(
            connect_rx.try_recv(),
            Ok(Ok(crate::waiter::WaiterSuccess::Connected(10.into())))
        );
        assert!(conn_lane.is_connected());
        assert_eq!(lifecycle.phase(), RuntimePhase::Open);
    }
}
