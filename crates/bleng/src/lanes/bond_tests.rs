use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, BondState, ConnectionState, ConnectionStateResult,
};

use super::{BondProgressDelivery, BondProgressEnd, BondProgressStep, RetainedLaneError};

const COMMAND: u64 = 3;
const CONNECTION: u64 = 2;

fn lane() -> BondProgressDelivery {
    BondProgressDelivery::new(COMMAND.into(), CONNECTION.into(), BondState::Bonded)
}

fn bond(command: Option<u64>, connection: u64, state: BondState) -> BleEvent {
    BleEvent::BondStateChanged {
        command_id: command.map(Into::into),
        connection_id: connection.into(),
        state,
    }
}

fn failure() -> BleEventError {
    BleEventError {
        category: BleErrorCategory::Gatt,
        message: "pairing failed".to_owned(),
        platform_details: None,
    }
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn next(lane: &BondProgressDelivery) -> BondProgressStep {
    let mut future = std::pin::pin!(lane.next_state());
    match poll_once(future.as_mut()) {
        Poll::Ready(Ok(step)) => step,
        other => panic!("expected one ready progress step, got {other:?}"),
    }
}

#[test]
fn bonding_then_terminal_is_delivered_in_order_and_ends() {
    let lane = lane();
    lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonding));
    assert_eq!(
        next(&lane),
        BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        }
    );

    lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonded));
    assert_eq!(
        next(&lane),
        BondProgressStep::State {
            state: BondState::Bonded,
            ended: true,
        }
    );
    assert_eq!(
        next(&lane),
        BondProgressStep::End(BondProgressEnd::Terminal)
    );
}

#[test]
fn another_command_or_connection_cannot_advance_this_lane() {
    let lane = lane();
    lane.offer(&bond(Some(COMMAND + 1), CONNECTION, BondState::Bonding));
    lane.offer(&bond(Some(COMMAND), CONNECTION + 1, BondState::Bonding));
    lane.offer(&bond(None, CONNECTION, BondState::Bonding));

    lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonding));
    assert_eq!(
        next(&lane),
        BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        }
    );
}

#[test]
fn overflow_ends_the_lane_instead_of_dropping_progress() {
    let lane = lane();
    for _ in 0..=super::MAX_BOND_STATES {
        lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonding));
    }
    assert_eq!(
        next(&lane),
        BondProgressStep::End(BondProgressEnd::Overflow)
    );
}

#[test]
fn a_terminal_failure_is_retained_instead_of_becoming_progress() {
    let lane = lane();
    lane.offer(&BleEvent::CommandCompleted {
        command_id: COMMAND.into(),
        error: Some(failure()),
    });

    assert_eq!(next(&lane), BondProgressStep::Failed(failure()));
    assert_eq!(next(&lane), BondProgressStep::Failed(failure()));
}

#[test]
fn connection_loss_ends_a_lane_that_never_reached_its_terminal() {
    let lane = lane();
    lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonding));
    lane.offer(&BleEvent::ConnectionStateChanged {
        command_id: None,
        connection_id: CONNECTION.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        },
    });

    assert_eq!(
        next(&lane),
        BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        }
    );
    assert_eq!(
        next(&lane),
        BondProgressStep::End(BondProgressEnd::ConnectionLost)
    );
}

#[test]
fn owner_retirement_ends_the_lane() {
    let lane = lane();
    lane.close();
    assert_eq!(
        next(&lane),
        BondProgressStep::End(BondProgressEnd::OwnerRetired)
    );
}

#[test]
fn fail_unavailable_returns_unavailable_error() {
    let lane = lane();
    lane.fail_unavailable();
    let mut future = std::pin::pin!(lane.next_state());
    assert_eq!(
        poll_once(future.as_mut()),
        Poll::Ready(Err(RetainedLaneError::Unavailable))
    );
}

#[test]
fn a_second_concurrent_pull_is_refused() {
    let lane = lane();
    let mut first = std::pin::pin!(lane.next_state());
    assert!(poll_once(first.as_mut()).is_pending());

    let mut second = std::pin::pin!(lane.next_state());
    assert!(matches!(
        poll_once(second.as_mut()),
        Poll::Ready(Err(RetainedLaneError::Pending))
    ));
}

#[test]
fn successful_command_completed_before_bond_state_does_not_drop_bond_states() {
    let lane = lane();
    lane.offer(&BleEvent::CommandCompleted {
        command_id: COMMAND.into(),
        error: None,
    });
    lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonding));
    lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonded));

    assert_eq!(
        next(&lane),
        BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        }
    );
    assert_eq!(
        next(&lane),
        BondProgressStep::State {
            state: BondState::Bonded,
            ended: true,
        }
    );
    assert_eq!(
        next(&lane),
        BondProgressStep::End(BondProgressEnd::Terminal)
    );
}

#[test]
fn post_start_cancellation_preserves_queued_bonding_state() {
    let delivery = lane();
    delivery.offer(&BleEvent::CommandCompleted {
        command_id: COMMAND.into(),
        error: None,
    });
    delivery.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonding));
    delivery.offer(&BleEvent::CommandCompleted {
        command_id: COMMAND.into(),
        error: Some(BleEventError {
            category: BleErrorCategory::Cancelled,
            message: "bond cancelled".to_owned(),
            platform_details: None,
        }),
    });

    assert_eq!(
        next(&delivery),
        BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        }
    );
    assert!(matches!(
        next(&delivery),
        BondProgressStep::Failed(err) if err.category == BleErrorCategory::Cancelled
    ));

    // `mark_start_failed` before deferred `CommandCompleted` must neither drop queued states
    // nor block the real command failure from being recorded, and without `CommandCompleted`
    // must report an error-bearing `StartFailed` end (never `Terminal`).
    use crate::runtime::StartFailureTarget;
    let deferred_lane = lane();
    deferred_lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonding));
    deferred_lane.mark_start_failed();
    deferred_lane.offer(&BleEvent::CommandCompleted {
        command_id: COMMAND.into(),
        error: Some(BleEventError {
            category: BleErrorCategory::Cancelled,
            message: "deferred cancel".to_owned(),
            platform_details: None,
        }),
    });
    assert_eq!(
        next(&deferred_lane),
        BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        }
    );
    assert!(matches!(
        next(&deferred_lane),
        BondProgressStep::Failed(err) if err.category == BleErrorCategory::Cancelled
    ));

    let fallback_lane = lane();
    fallback_lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonding));
    fallback_lane.mark_start_failed();
    assert_eq!(
        next(&fallback_lane),
        BondProgressStep::State {
            state: BondState::Bonding,
            ended: false,
        }
    );
    assert_eq!(
        next(&fallback_lane),
        BondProgressStep::End(BondProgressEnd::StartFailed)
    );
    // Once StartFailed is observed, it is latched and cannot be overwritten by later events/close.
    fallback_lane.offer(&bond(Some(COMMAND), CONNECTION, BondState::Bonded));
    fallback_lane.close();
    assert_eq!(
        next(&fallback_lane),
        BondProgressStep::End(BondProgressEnd::StartFailed)
    );
}
