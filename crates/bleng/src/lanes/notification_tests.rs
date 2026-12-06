use std::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll, Waker},
};

use bleng_core::NotificationEndReason;
use bleng_core::{BleEvent, ConnectionState, ConnectionStateResult, NotificationState};

use super::{
    NotificationDelivery, NotificationDeliveryError, NotificationEnd, NotificationEvent,
    NotificationSource,
};

const ENABLE_CMD: u64 = 10;
const CONN_ID: u64 = 1;
const SESSION_ID: u64 = 2;
const CHAR_ID: u64 = 3;
const SUB_ID: u64 = 4;

fn source() -> NotificationSource {
    NotificationSource {
        connection: CONN_ID.into(),
        session: SESSION_ID.into(),
        characteristic: CHAR_ID.into(),
    }
}

fn enabled_event() -> BleEvent {
    BleEvent::NotificationStateChanged {
        command_id: ENABLE_CMD.into(),
        connection_id: CONN_ID.into(),
        gatt_session_id: SESSION_ID.into(),
        subscription_id: SUB_ID.into(),
        characteristic_id: CHAR_ID.into(),
        state: NotificationState::Enabled { actual_mode: None },
    }
}

fn disabled_event() -> BleEvent {
    BleEvent::NotificationStateChanged {
        command_id: (ENABLE_CMD + 1).into(),
        connection_id: CONN_ID.into(),
        gatt_session_id: SESSION_ID.into(),
        subscription_id: SUB_ID.into(),
        characteristic_id: CHAR_ID.into(),
        state: NotificationState::Disabled,
    }
}

fn value_event(bytes: Vec<u8>) -> BleEvent {
    BleEvent::NotificationReceived {
        connection_id: CONN_ID.into(),
        gatt_session_id: SESSION_ID.into(),
        subscription_id: SUB_ID.into(),
        characteristic_id: CHAR_ID.into(),
        value: bytes,
    }
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn next_ready(
    delivery: &NotificationDelivery,
) -> Result<NotificationEvent, NotificationDeliveryError> {
    let mut next = pin!(delivery.next_event());
    match poll_once(next.as_mut()) {
        Poll::Ready(result) => result,
        Poll::Pending => {
            panic!("expected an immediately available notification event or error")
        }
    }
}

#[test]
fn normal_disabled_drains_buffered_values_before_ended() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.offer(&enabled_event());
    assert_eq!(delivery.observed_subscription_id(), Some(SUB_ID.into()));
    delivery.offer(&value_event(vec![1, 2]));
    delivery.offer(&value_event(vec![3, 4]));
    delivery.offer(&disabled_event());

    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Value { value: vec![1, 2] })
    );
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Value { value: vec![3, 4] })
    );
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::Disabled,
        }))
    );
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::Disabled,
        }))
    );
}

#[test]
fn normal_connection_closed_drains_buffered_values_before_ended() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.offer(&enabled_event());
    delivery.offer(&value_event(vec![9]));
    delivery.offer(&BleEvent::ConnectionStateChanged {
        command_id: None,
        connection_id: CONN_ID.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        },
    });

    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Value { value: vec![9] })
    );
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::ConnectionClosed,
        }))
    );
}

#[test]
fn gatt_invalidation_of_the_lane_session_ends_it_after_buffered_values() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.offer(&enabled_event());
    delivery.offer(&value_event(vec![7]));
    delivery.offer(&BleEvent::GattInvalidated {
        connection_id: CONN_ID.into(),
        gatt_session_id: (SESSION_ID + 1).into(),
    });
    delivery.offer(&BleEvent::GattInvalidated {
        connection_id: CONN_ID.into(),
        gatt_session_id: SESSION_ID.into(),
    });
    delivery.offer(&value_event(vec![8]));

    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Value { value: vec![7] })
    );
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::GattInvalidated,
        }))
    );
}

#[test]
fn ingress_overflow_fails_only_the_bound_lane() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.offer(&enabled_event());
    delivery.fail_overflow(
        CONN_ID.into(),
        SESSION_ID.into(),
        (SUB_ID + 1).into(),
        CHAR_ID.into(),
    );
    delivery.fail_overflow(
        CONN_ID.into(),
        (SESSION_ID + 1).into(),
        SUB_ID.into(),
        CHAR_ID.into(),
    );
    delivery.offer(&value_event(vec![1]));
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Value { value: vec![1] })
    );
    delivery.fail_overflow(
        CONN_ID.into(),
        SESSION_ID.into(),
        SUB_ID.into(),
        CHAR_ID.into(),
    );
    assert_eq!(
        next_ready(&delivery),
        Err(NotificationDeliveryError::ValueOverflow)
    );
}

#[test]
fn ingress_overflow_before_bind_fails_lane_once_enabled_binds() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.fail_overflow(
        CONN_ID.into(),
        SESSION_ID.into(),
        SUB_ID.into(),
        CHAR_ID.into(),
    );
    delivery.offer(&enabled_event());
    assert_eq!(
        next_ready(&delivery),
        Err(NotificationDeliveryError::ValueOverflow)
    );
}

#[test]
fn a_batched_pull_takes_a_burst_in_order_and_ends_after_the_last_value() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.offer(&enabled_event());
    for byte in 1..=5u8 {
        delivery.offer(&value_event(vec![byte]));
    }
    delivery.offer(&disabled_event());
    let take = |max| {
        let mut next = pin!(delivery.next_events(max));
        match poll_once(next.as_mut()) {
            Poll::Ready(result) => result,
            Poll::Pending => panic!("a ready burst must not wait"),
        }
    };
    let values = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| NotificationEvent::Value { value: vec![*byte] })
            .collect::<Vec<_>>()
    };
    assert_eq!(take(3), Ok(values(&[1, 2, 3])));
    let mut tail = values(&[4, 5]);
    tail.push(NotificationEvent::Ended(NotificationEnd {
        reason: NotificationEndReason::Disabled,
    }));
    assert_eq!(take(10), Ok(tail));
    assert_eq!(delivery.snapshot().queued_bytes, 0);
    assert_eq!(
        take(0),
        Ok(vec![NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::Disabled,
        })])
    );
}

#[test]
fn concurrent_pull_returns_pull_busy_and_preserves_first_puller() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    let mut first = pin!(delivery.next_event());
    assert!(matches!(poll_once(first.as_mut()), Poll::Pending));
    assert_eq!(
        next_ready(&delivery),
        Err(NotificationDeliveryError::PullBusy)
    );
}

#[test]
fn poisoned_lane_reports_unavailable_fail_closed() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = delivery.state.lock().unwrap();
        panic!("poison notification delivery");
    }));
    assert_eq!(
        next_ready(&delivery),
        Err(NotificationDeliveryError::Unavailable)
    );
}
