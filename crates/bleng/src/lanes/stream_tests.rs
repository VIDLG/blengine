use std::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll, Waker},
};

use bleng_core::{AdapterSnapshot, AdapterState, AuthorizationState, CompanionPresence};

use super::{
    AdapterDelivery, BoundedStreamLane, CompanionPresenceDelivery, MAX_PENDING_STREAM_ITEMS,
    StreamDeliveryError,
};

fn snapshot(state: AdapterState) -> AdapterSnapshot {
    AdapterSnapshot {
        state,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: None,
    }
}

fn presence(present: bool, key: &str) -> CompanionPresence {
    CompanionPresence {
        present,
        key: key.to_owned(),
        local_name: None,
    }
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn next_ready<T>(delivery: &BoundedStreamLane<T>) -> Result<T, StreamDeliveryError> {
    let mut next = pin!(delivery.next_event());
    match poll_once(next.as_mut()) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("expected an immediately available stream item or error"),
    }
}

#[test]
fn snapshots_are_delivered_in_the_order_they_were_offered() {
    let delivery = AdapterDelivery::new();
    delivery.offer(snapshot(AdapterState::PoweredOff));
    delivery.offer(snapshot(AdapterState::PoweredOn));

    assert_eq!(
        next_ready(&delivery),
        Ok(snapshot(AdapterState::PoweredOff))
    );
    assert_eq!(next_ready(&delivery), Ok(snapshot(AdapterState::PoweredOn)));
}

#[test]
fn a_second_pending_pull_is_a_contract_violation_not_a_queue() {
    let delivery = AdapterDelivery::new();
    {
        let mut first = pin!(delivery.next_event());
        assert_eq!(poll_once(first.as_mut()), Poll::Pending);
        {
            let mut second = pin!(delivery.next_event());
            assert_eq!(
                poll_once(second.as_mut()),
                Poll::Ready(Err(StreamDeliveryError::PullBusy))
            );
        }
        assert_eq!(poll_once(first.as_mut()), Poll::Pending);
    }
    {
        let mut replacement = pin!(delivery.next_event());
        assert_eq!(poll_once(replacement.as_mut()), Poll::Pending);
    }
    delivery.offer(snapshot(AdapterState::PoweredOn));
    assert_eq!(next_ready(&delivery), Ok(snapshot(AdapterState::PoweredOn)));
}

#[test]
fn overflow_ends_observation_instead_of_dropping_a_snapshot_silently() {
    let delivery = AdapterDelivery::new();
    for _ in 0..MAX_PENDING_STREAM_ITEMS {
        delivery.offer(snapshot(AdapterState::PoweredOn));
    }
    delivery.offer(snapshot(AdapterState::PoweredOff));

    assert_eq!(next_ready(&delivery), Err(StreamDeliveryError::Overflow));
    assert_eq!(next_ready(&delivery), Err(StreamDeliveryError::Overflow));
}

#[test]
fn retirement_ends_observation_and_the_end_is_retained() {
    let delivery = AdapterDelivery::new();
    delivery.offer(snapshot(AdapterState::PoweredOff));
    delivery.close();

    assert_eq!(
        next_ready(&delivery),
        Err(StreamDeliveryError::OwnerRetired)
    );
    assert_eq!(
        next_ready(&delivery),
        Err(StreamDeliveryError::OwnerRetired)
    );
}

#[test]
fn the_first_failure_wins_over_a_later_close_or_detach() {
    let delivery = AdapterDelivery::new();
    delivery.offer(snapshot(AdapterState::PoweredOn));
    for _ in 0..MAX_PENDING_STREAM_ITEMS {
        delivery.offer(snapshot(AdapterState::PoweredOn));
    }
    assert_eq!(next_ready(&delivery), Err(StreamDeliveryError::Overflow));
    delivery.close();
    delivery.detach();
    assert_eq!(next_ready(&delivery), Err(StreamDeliveryError::Overflow));
}

#[test]
fn detach_ends_observation_and_stops_storing_new_snapshots() {
    let delivery = AdapterDelivery::new();
    delivery.offer(snapshot(AdapterState::PoweredOff));
    delivery.detach();
    delivery.offer(snapshot(AdapterState::PoweredOn));

    assert_eq!(next_ready(&delivery), Err(StreamDeliveryError::Detached));
    assert_eq!(next_ready(&delivery), Err(StreamDeliveryError::Detached));
}

#[test]
fn transitions_are_delivered_in_the_order_they_were_offered() {
    let delivery = CompanionPresenceDelivery::new();
    delivery.offer(presence(true, "1"));
    delivery.offer(presence(false, "1"));

    assert_eq!(next_ready(&delivery), Ok(presence(true, "1")));
    assert_eq!(next_ready(&delivery), Ok(presence(false, "1")));
}

#[test]
fn presence_overflow_ends_observation() {
    let delivery = CompanionPresenceDelivery::new();
    for _ in 0..MAX_PENDING_STREAM_ITEMS {
        delivery.offer(presence(true, "1"));
    }
    delivery.offer(presence(false, "1"));

    assert_eq!(next_ready(&delivery), Err(StreamDeliveryError::Overflow));
}

#[test]
fn a_poisoned_lane_reports_unavailable_rather_than_hanging() {
    let delivery = CompanionPresenceDelivery::new();
    delivery.offer(presence(true, "1"));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = delivery.state.lock().unwrap();
        panic!("poison the presence lane");
    }));
    assert_eq!(next_ready(&delivery), Err(StreamDeliveryError::Unavailable));
}
