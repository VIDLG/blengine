use bleng_core::{BleErrorCategory, BleEvent, CancelOutcome, CommandId};

use crate::event_error;
use crate::lane::{OperationLane, OrphanFence, QueuedOperation};

#[derive(Debug, PartialEq, Eq)]
struct Op(CommandId);

impl QueuedOperation for Op {
    fn command_id(&self) -> CommandId {
        self.0
    }
}

#[test]
fn cancel_reports_not_cancellable_for_active_and_withdraws_queued() {
    let mut lane = OperationLane::new();
    lane.set_active(Op(1.into()));
    lane.try_push_back(Op(2.into())).unwrap();
    lane.try_push_back(Op(3.into())).unwrap();
    assert_eq!(lane.len(), 3);

    let mut events = Vec::new();
    assert_eq!(
        lane.cancel(1.into(), &mut events),
        Some(CancelOutcome::NotCancellable)
    );
    assert!(events.is_empty());

    assert_eq!(
        lane.cancel(2.into(), &mut events),
        Some(CancelOutcome::Requested)
    );
    assert_eq!(lane.len(), 2);
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0],
        BleEvent::CommandCompleted {
            command_id,
            error: Some(error),
        } if *command_id == CommandId::from(2) && error.category == BleErrorCategory::Cancelled
    ));

    assert_eq!(lane.cancel(99.into(), &mut events), None);
    assert_eq!(lane.pop_front(), Some(Op(3.into())));
}

#[test]
fn native_lane_cancellation_reopens_one_slot_without_reordering() {
    let mut lane = OperationLane::new();
    lane.set_active(Op(1.into()));
    for id in 2..=1_024 {
        lane.try_push_back(Op(id.into())).unwrap();
    }
    assert!(matches!(
        lane.try_push_back(Op(1_025.into())),
        Err(bleng_core::CommandDispatchError::ResourceExhausted { .. })
    ));
    let mut other = OperationLane::new();
    other.try_push_back(Op(1_026.into())).unwrap();
    let mut events = Vec::new();
    assert_eq!(lane.cancel(1_025.into(), &mut events), None);
    assert!(events.is_empty());
    assert_eq!(
        lane.cancel(2.into(), &mut events),
        Some(CancelOutcome::Requested)
    );
    assert_eq!(events.len(), 1);
    lane.try_push_back(Op(1_027.into())).unwrap();
    assert_eq!(lane.len(), 1_024);
    assert_eq!(lane.active(), Some(&Op(1.into())));
    for id in 3..=1_024 {
        assert_eq!(lane.pop_front(), Some(Op(id.into())));
    }
    assert_eq!(lane.pop_front(), Some(Op(1_027.into())));
}

#[test]
fn retire_completes_active_and_queued_in_order() {
    let mut lane = OperationLane::new();
    lane.set_active(Op(10.into()));
    lane.try_push_back(Op(11.into())).unwrap();
    lane.try_push_back(Op(12.into())).unwrap();

    let mut events = Vec::new();
    lane.retire(
        event_error(BleErrorCategory::Timeout, "timed out"),
        event_error(BleErrorCategory::OperationAborted, "aborted"),
        &mut events,
    );
    assert!(lane.is_free());
    assert_eq!(events.len(), 3);
    assert!(matches!(
        &events[0],
        BleEvent::CommandCompleted {
            command_id,
            error: Some(error),
        } if *command_id == CommandId::from(10) && error.category == BleErrorCategory::Timeout
    ));
    assert!(matches!(
        &events[1],
        BleEvent::CommandCompleted {
            command_id,
            error: Some(error),
        } if *command_id == CommandId::from(11) && error.category == BleErrorCategory::OperationAborted
    ));
    assert!(matches!(
        &events[2],
        BleEvent::CommandCompleted {
            command_id,
            error: Some(error),
        } if *command_id == CommandId::from(12) && error.category == BleErrorCategory::OperationAborted
    ));
}

#[test]
fn retire_where_retires_matching_active_and_queued_preserving_remaining_order() {
    let mut lane = OperationLane::new();
    lane.set_active(Op(10.into()));
    lane.try_push_back(Op(11.into())).unwrap();
    lane.try_push_back(Op(12.into())).unwrap();
    lane.try_push_back(Op(13.into())).unwrap();

    let mut events = Vec::new();
    let retired = lane.retire_where(
        |op| op.0.value.is_multiple_of(2),
        &event_error(BleErrorCategory::OperationAborted, "session changed"),
        &mut events,
    );
    assert_eq!(retired, Some(Op(10.into())));
    assert_eq!(lane.active(), None);
    assert_eq!(lane.pop_front(), Some(Op(11.into())));
    assert_eq!(lane.pop_front(), Some(Op(13.into())));
    assert!(lane.is_free());
    assert_eq!(events.len(), 2);
    assert!(matches!(
        &events[0],
        BleEvent::CommandCompleted {
            command_id,
            error: Some(error),
        } if *command_id == CommandId::from(10) && error.category == BleErrorCategory::OperationAborted
    ));
    assert!(matches!(
        &events[1],
        BleEvent::CommandCompleted {
            command_id,
            error: Some(error),
        } if *command_id == CommandId::from(12) && error.category == BleErrorCategory::OperationAborted
    ));
}

#[test]
fn orphan_fence_keeps_watchdog_armed_until_both_io_and_discovery_clear() {
    let mut fence: OrphanFence<u64, u64> = OrphanFence::new();
    let mut next_token = 0;
    let timeout = std::time::Duration::from_secs(5);

    fence.set_io(10, None, 1, timeout, &mut next_token);
    let first_token = next_token;
    fence.set_discovery(20, None, 1, timeout, &mut next_token);
    let second_token = next_token;
    assert_ne!(first_token, second_token);
    assert!(fence.is_busy());

    assert_eq!(fence.take_io(None, 1), Some(10));
    assert!(
        fence.is_busy(),
        "clearing orphan I/O alone must keep the fence busy while discovery remains"
    );
    assert!(
        !fence.expire_matching(first_token),
        "older token was superseded"
    );
    assert!(
        fence.expire_matching(second_token),
        "watchdog must stay armed while orphan discovery remains"
    );

    fence.set_discovery(21, None, 1, timeout, &mut next_token);
    let third_token = next_token;
    assert_eq!(fence.take_discovery(None, 1), Some(21));
    assert!(!fence.is_busy());
    assert!(
        !fence.expire_matching(third_token),
        "clearing the last orphan slot must disarm the watchdog"
    );
}
