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

fn two_links() -> (
    crate::lanes::ObservationRouter,
    std::sync::Arc<NotificationDelivery>,
    std::sync::Arc<NotificationDelivery>,
) {
    let router = crate::lanes::ObservationRouter::new();
    let slow = std::sync::Arc::new(NotificationDelivery::new(
        11.into(),
        NotificationSource {
            connection: 5.into(),
            session: 6.into(),
            ..source()
        },
    ));
    let fast = std::sync::Arc::new(NotificationDelivery::new(ENABLE_CMD.into(), source()));
    router.install_notification_for_test(&slow);
    router.install_notification_for_test(&fast);
    router.publish(BleEvent::NotificationStateChanged {
        command_id: 11.into(),
        connection_id: 5.into(),
        gatt_session_id: 6.into(),
        subscription_id: 7.into(),
        characteristic_id: CHAR_ID.into(),
        state: NotificationState::Enabled { actual_mode: None },
    });
    router.publish(enabled_event());
    (router, slow, fast)
}

#[test]
fn reenable_keeps_old_backlog_without_routing_values_or_overflow_to_the_wrong_lane() {
    let (router, _slow, old) = two_links();
    router.publish(value_event(vec![1]));
    router.publish(disabled_event());
    let new = std::sync::Arc::new(NotificationDelivery::new(12.into(), source()));
    router.install_notification_for_test(&new);
    router.fail_notification_overflow(
        CONN_ID.into(),
        SESSION_ID.into(),
        SUB_ID.into(),
        CHAR_ID.into(),
    );
    router.publish(BleEvent::NotificationStateChanged {
        command_id: 12.into(),
        connection_id: CONN_ID.into(),
        gatt_session_id: SESSION_ID.into(),
        subscription_id: 13.into(),
        characteristic_id: CHAR_ID.into(),
        state: NotificationState::Enabled { actual_mode: None },
    });
    router.publish(value_event(vec![2]));
    router.publish(BleEvent::NotificationReceived {
        connection_id: CONN_ID.into(),
        gatt_session_id: SESSION_ID.into(),
        subscription_id: 13.into(),
        characteristic_id: CHAR_ID.into(),
        value: vec![3],
    });
    assert_eq!(
        next_ready(&new),
        Ok(NotificationEvent::Value { value: vec![3] })
    );
    assert_eq!(
        next_ready(&old),
        Ok(NotificationEvent::Value { value: vec![1] })
    );
    assert_eq!(
        next_ready(&old),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::Disabled
        }))
    );
    assert_eq!(new.snapshot().queued_values, 0);
}

#[test]
fn independent_notification_does_not_wait_for_another_links_queue_lock() {
    let (router, slow, fast) = two_links();
    std::thread::scope(|scope| {
        let guard = slow.state.lock().unwrap();
        let (done, progress) = std::sync::mpsc::channel();
        scope.spawn(move || {
            router.publish(value_event(vec![1]));
            done.send(()).unwrap();
        });
        let result = progress.recv_timeout(std::time::Duration::from_secs(2));
        drop(guard);
        result.expect("delivery blocked on an unrelated connection");
    });
    assert_eq!(
        next_ready(&fast),
        Ok(NotificationEvent::Value { value: vec![1] })
    );
}

#[test]
fn overflow_on_a_slow_link_does_not_drop_or_reorder_peer_batches() {
    let (router, slow, fast) = two_links();
    let mut expected = 0u32;
    let count = super::MAX_NOTIFICATION_VALUES as u32 + 1;
    for sequence in 0..count {
        router.publish(BleEvent::NotificationReceived {
            connection_id: 5.into(),
            gatt_session_id: 6.into(),
            subscription_id: 7.into(),
            characteristic_id: CHAR_ID.into(),
            value: vec![0xff],
        });
        router.publish(value_event(sequence.to_le_bytes().to_vec()));
        if (sequence + 1) % 64 == 0 {
            let mut pull = pin!(fast.next_events(64));
            let Poll::Ready(Ok(batch)) = poll_once(pull.as_mut()) else {
                panic!("missing burst")
            };
            assert_eq!(batch.len(), 64);
            for item in batch {
                assert_eq!(
                    item,
                    NotificationEvent::Value {
                        value: expected.to_le_bytes().to_vec()
                    }
                );
                expected += 1;
            }
            assert_eq!(fast.snapshot().queued_bytes, 0);
        }
    }
    assert_eq!(
        next_ready(&slow),
        Err(NotificationDeliveryError::ValueOverflow)
    );
    assert_eq!(slow.snapshot().queued_bytes, 0);
    assert!(!slow.is_native_ended());
    router.publish(disabled_event());
    while expected < count {
        assert_eq!(
            next_ready(&fast),
            Ok(NotificationEvent::Value {
                value: expected.to_le_bytes().to_vec()
            })
        );
        expected += 1;
    }
    assert_eq!(
        next_ready(&fast),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::Disabled
        }))
    );
    assert_eq!(fast.snapshot().queued_bytes, 0);
    assert!(!slow.is_native_ended());
}

#[test]
fn disabled_must_match_the_full_bound_source() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.offer(&enabled_event());
    for (conn, session, characteristic, subscription) in [
        (99, SESSION_ID, CHAR_ID, SUB_ID),
        (CONN_ID, 99, CHAR_ID, SUB_ID),
        (CONN_ID, SESSION_ID, 99, SUB_ID),
        (CONN_ID, SESSION_ID, CHAR_ID, 99),
    ] {
        delivery.offer(&BleEvent::NotificationStateChanged {
            command_id: (ENABLE_CMD + 1).into(),
            connection_id: conn.into(),
            gatt_session_id: session.into(),
            characteristic_id: characteristic.into(),
            subscription_id: subscription.into(),
            state: NotificationState::Disabled,
        });
    }
    delivery.offer(&value_event(vec![42]));
    assert!(!delivery.is_native_ended());
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Value { value: vec![42] })
    );
}

#[test]
fn detached_before_bind_tracks_only_matching_native_disable() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.detach();
    delivery.offer(&enabled_event());
    assert_eq!(delivery.observed_subscription_id(), Some(SUB_ID.into()));
    let mut unrelated = disabled_event();
    if let BleEvent::NotificationStateChanged {
        characteristic_id, ..
    } = &mut unrelated
    {
        *characteristic_id = 99.into();
    }
    delivery.offer(&unrelated);
    delivery.offer(&value_event(vec![1]));
    assert_eq!(delivery.native_end_reason(), None);
    assert_eq!(delivery.snapshot().queued_values, 0);
    delivery.offer(&disabled_event());
    delivery.close();
    assert_eq!(
        delivery.native_end_reason(),
        Some(NotificationEndReason::Disabled)
    );
    assert_eq!(
        next_ready(&delivery),
        Err(NotificationDeliveryError::Detached)
    );
}

#[test]
fn byte_overflow_preserves_late_invalidation_without_changing_the_pull_error() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.offer(&enabled_event());
    delivery.offer(&value_event(vec![
        1;
        super::MAX_NOTIFICATION_BYTES as usize + 1
    ]));
    assert!(!delivery.is_native_ended());
    delivery.offer(&BleEvent::GattInvalidated {
        connection_id: CONN_ID.into(),
        gatt_session_id: SESSION_ID.into(),
    });
    delivery.offer(&disabled_event());
    assert_eq!(
        delivery.native_end_reason(),
        Some(NotificationEndReason::GattInvalidated)
    );
    assert_eq!(
        next_ready(&delivery),
        Err(NotificationDeliveryError::ByteOverflow)
    );
}

#[test]
fn overflow_staging_is_bounded_and_still_binds_for_native_retirement() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    for id in 1..=super::MAX_NOTIFICATION_VALUES as u64 + 100 {
        delivery.fail_overflow(CONN_ID.into(), SESSION_ID.into(), id.into(), CHAR_ID.into());
    }
    assert!(delivery.lock().overflowed_before_bind.is_empty());
    delivery.offer(&enabled_event());
    assert!(!delivery.is_native_ended());
    delivery.offer(&BleEvent::ConnectionStateChanged {
        command_id: None,
        connection_id: CONN_ID.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        },
    });
    assert_eq!(
        delivery.native_end_reason(),
        Some(NotificationEndReason::ConnectionClosed)
    );
    assert_eq!(
        next_ready(&delivery),
        Err(NotificationDeliveryError::ValueOverflow)
    );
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

    assert!(delivery.is_native_ended());
    assert_eq!(
        delivery.native_end_reason(),
        Some(NotificationEndReason::GattInvalidated)
    );
    assert_eq!(delivery.snapshot().queued_values, 1);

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
#[ignore = "offline notification backlog stress; run with just test::offline-stress"]
fn offline_stress_notification_bursts_at_both_limits() {
    use super::{MAX_NOTIFICATION_BYTES, MAX_NOTIFICATION_VALUES};

    let (router, slow, fast) = two_links();
    let size = MAX_NOTIFICATION_BYTES as usize / MAX_NOTIFICATION_VALUES;
    let mut received = 0u64;
    for round in 0..128 {
        for index in 0..MAX_NOTIFICATION_VALUES {
            let mut bytes = vec![0x5a; size];
            bytes[..8].copy_from_slice(&(received + index as u64).to_le_bytes());
            router.publish(value_event(bytes));
        }
        let full = fast.snapshot();
        assert_eq!(full.queued_values, MAX_NOTIFICATION_VALUES as u64);
        assert_eq!(full.queued_bytes, MAX_NOTIFICATION_BYTES);
        let mut remaining = MAX_NOTIFICATION_VALUES;
        let batch_size = [1, 63, 64, 65, 129, 256][round % 6];
        while remaining > 0 {
            let mut pull = pin!(fast.next_events(batch_size));
            let Poll::Ready(Ok(batch)) = poll_once(pull.as_mut()) else {
                panic!("missing batch in round {round}");
            };
            assert_eq!(batch.len(), remaining.min(batch_size));
            remaining -= batch.len();
            for item in batch {
                let NotificationEvent::Value { value } = item else {
                    panic!("premature end")
                };
                assert_eq!(value.len(), size);
                assert_eq!(value[..8], received.to_le_bytes());
                received += 1;
            }
            let snapshot = fast.snapshot();
            assert_eq!(snapshot.queued_values, remaining as u64);
            assert_eq!(snapshot.queued_bytes, (remaining * size) as u64);
            assert!(!snapshot.pull_pending);
        }
    }
    assert_eq!(slow.snapshot().queued_values, 0);
    assert_eq!(received, 128 * MAX_NOTIFICATION_VALUES as u64);
    router.publish(disabled_event());
    assert_eq!(
        next_ready(&fast),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::Disabled
        }))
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

#[test]
fn late_start_failed_never_flips_already_observed_unbound_ended_terminal() {
    let delivery = NotificationDelivery::new(ENABLE_CMD.into(), source());
    delivery.offer(&BleEvent::GattInvalidated {
        connection_id: CONN_ID.into(),
        gatt_session_id: SESSION_ID.into(),
    });
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::GattInvalidated,
        }))
    );

    // A late start-failed signal must not contradict the already-observed Ended terminal.
    crate::runtime::StartFailureTarget::mark_start_failed(&delivery);
    assert_eq!(
        next_ready(&delivery),
        Ok(NotificationEvent::Ended(NotificationEnd {
            reason: NotificationEndReason::GattInvalidated,
        }))
    );
}
