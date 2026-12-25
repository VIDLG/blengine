use std::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll, Waker},
};

use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, ConnectionState, ConnectionStateResult,
};

use super::{ConnectionEnd, ConnectionEndReason, ConnectionLane, RetainedLaneError};

const CONNECT: u64 = 3;
const CONNECTION: u64 = 2;

fn lane() -> ConnectionLane {
    ConnectionLane::new(CONNECT.into())
}

fn state(command: Option<u64>, connection: u64, state: ConnectionState) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: command.map(Into::into),
        connection_id: connection.into(),
        result: ConnectionStateResult::Ok { state },
    }
}

fn error(command: Option<u64>, connection: u64) -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: command.map(Into::into),
        connection_id: connection.into(),
        result: ConnectionStateResult::Err {
            error: BleEventError {
                category: BleErrorCategory::Connection,
                message: "link lost".to_owned(),
                platform_details: None,
            },
        },
    }
}

fn connected(command: Option<u64>, connection: u64) -> BleEvent {
    state(command, connection, ConnectionState::Connected)
}

fn disconnected(command: Option<u64>, connection: u64) -> BleEvent {
    state(command, connection, ConnectionState::Disconnected)
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn next_ready(lane: &ConnectionLane) -> Result<ConnectionEnd, RetainedLaneError> {
    let mut next = pin!(lane.next_end());
    match poll_once(next.as_mut()) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("expected an immediately available end or error"),
    }
}

fn is_pending(lane: &ConnectionLane) -> bool {
    let mut next = pin!(lane.next_end());
    matches!(poll_once(next.as_mut()), Poll::Pending)
}

#[test]
fn is_connected_tracks_the_bound_link_and_its_terminal() {
    let lane = lane();
    assert!(!lane.is_connected(), "a fresh lane has no link yet");
    lane.offer(&state(
        Some(CONNECT),
        CONNECTION,
        ConnectionState::Connecting,
    ));
    assert!(!lane.is_connected(), "a connect in progress is not a link");
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    assert!(lane.is_connected());
    lane.offer(&disconnected(Some(CONNECT), CONNECTION));
    assert!(!lane.is_connected(), "the first terminal ends the lane");
}

#[test]
fn a_lane_binds_only_to_its_own_connect_completion() {
    let lane = lane();
    lane.offer(&connected(Some(CONNECT + 1), CONNECTION));
    lane.offer(&connected(None, CONNECTION));
    assert!(is_pending(&lane), "an unbound lane cannot report an end");

    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.offer(&disconnected(None, CONNECTION + 1));
    assert!(
        is_pending(&lane),
        "another connection's end is not this lane's end"
    );

    lane.offer(&disconnected(None, CONNECTION));
    assert_eq!(
        next_ready(&lane).expect("retained end").reason,
        ConnectionEndReason::Unrequested
    );
}

#[test]
fn the_first_terminal_wins_over_a_later_operator_request() {
    let lane = lane();
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.offer(&error(None, CONNECTION));
    lane.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    lane.offer(&disconnected(Some(CONNECT + 1), CONNECTION));

    let end = next_ready(&lane).expect("retained end");
    assert_eq!(end.reason, ConnectionEndReason::Unrequested);
    assert_eq!(
        end.error.as_ref().expect("reported error").message,
        "link lost"
    );
    assert_eq!(next_ready(&lane).expect("retained end"), end);
}

#[test]
fn a_submitted_disconnect_attributes_the_terminal_to_the_operator() {
    let lane = lane();
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    lane.offer(&disconnected(Some(CONNECT + 4), CONNECTION));
    let end = next_ready(&lane).expect("retained end");
    assert_eq!(end.reason, ConnectionEndReason::Requested);
    assert!(end.error.is_none());
}

#[test]
fn a_disconnect_mark_for_another_connection_is_ignored() {
    let lane = lane();
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.expect_operator_disconnect(CONNECT.into(), (CONNECTION + 1).into());
    lane.offer(&disconnected(None, CONNECTION));
    assert_eq!(
        next_ready(&lane).expect("retained end").reason,
        ConnectionEndReason::Unrequested
    );
}

#[test]
fn a_disconnect_marked_while_connecting_attributes_only_the_matching_link() {
    let marked = lane();
    marked.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    marked.offer(&connected(Some(CONNECT), CONNECTION));
    marked.offer(&disconnected(None, CONNECTION));
    assert_eq!(
        next_ready(&marked).expect("retained end").reason,
        ConnectionEndReason::Requested
    );

    let other = lane();
    other.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    other.offer(&connected(Some(CONNECT), CONNECTION + 1));
    other.offer(&disconnected(None, CONNECTION + 1));
    assert_eq!(
        next_ready(&other).expect("retained end").reason,
        ConnectionEndReason::Unrequested
    );
}

#[test]
fn a_second_pending_pull_is_refused_and_the_first_keeps_its_claim() {
    let lane = lane();
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    let mut first = pin!(lane.next_end());
    assert!(matches!(poll_once(first.as_mut()), Poll::Pending));
    assert_eq!(next_ready(&lane), Err(RetainedLaneError::Pending));

    lane.offer(&disconnected(None, CONNECTION));
    match poll_once(first.as_mut()) {
        Poll::Ready(Ok(end)) => assert_eq!(end.reason, ConnectionEndReason::Unrequested),
        other => panic!("the first pull must still own the terminal: {other:?}"),
    }
}

#[test]
fn owner_retirement_is_an_observation_end_not_a_link_fact() {
    let lane = lane();
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.close();
    let end = next_ready(&lane).expect("retained end");
    assert_eq!(end.reason, ConnectionEndReason::OwnerClosed);
    assert!(end.error.is_none());
    lane.offer(&disconnected(None, CONNECTION));
    assert_eq!(
        next_ready(&lane).expect("retained end").reason,
        ConnectionEndReason::OwnerClosed
    );
}

#[test]
fn unavailable_bookkeeping_is_a_terminal_failure() {
    let lane = lane();
    lane.fail_unavailable();
    assert_eq!(next_ready(&lane), Err(RetainedLaneError::Unavailable));
    lane.close();
    assert_eq!(next_ready(&lane), Err(RetainedLaneError::Unavailable));
}

#[test]
fn progress_states_never_end_a_linked_lane() {
    let lane = lane();
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.offer(&state(None, CONNECTION, ConnectionState::Connected));
    lane.offer(&state(None, CONNECTION, ConnectionState::Connecting));
    lane.offer(&state(None, CONNECTION, ConnectionState::Disconnecting));
    assert!(is_pending(&lane));
}

#[test]
fn poisoned_lane_reports_unavailable_fail_closed() {
    let lane = lane();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = lane.state.lock().unwrap();
        panic!("poison connection lane");
    }));
    assert_eq!(next_ready(&lane), Err(RetainedLaneError::Unavailable));
}

#[test]
fn unbound_lane_does_not_retain_other_links_disconnects() {
    let lane = lane();
    for id in 10..1010 {
        lane.expect_operator_disconnect((id + 1).into(), id.into());
        lane.offer(&disconnected(None, id));
    }
    assert_eq!(lane.lock().operator_disconnect, None);
    lane.expect_operator_disconnect((CONNECT - 1).into(), CONNECTION.into());
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.offer(&disconnected(None, CONNECTION));
    assert_eq!(
        next_ready(&lane).unwrap().reason,
        ConnectionEndReason::Unrequested
    );
}

#[test]
fn unrelated_disconnect_while_connecting_does_not_clobber_own_operator_disconnect() {
    let lane = lane();
    lane.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    lane.expect_operator_disconnect((CONNECT + 1).into(), (CONNECTION + 1).into());
    lane.clear_operator_disconnect((CONNECT + 1).into(), (CONNECTION + 1).into(), None);

    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.offer(&disconnected(None, CONNECTION));
    assert_eq!(
        next_ready(&lane).expect("retained end").reason,
        ConnectionEndReason::Requested
    );

    // An unrelated link's failed disconnect must also never overwrite this connecting lane's
    // own `failed_operator_disconnect` token.
    let lane_b = super::ConnectionLane::new(CONNECT.into());
    lane_b.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    lane_b.clear_operator_disconnect(CONNECT.into(), CONNECTION.into(), Some(3.into()));
    lane_b.clear_operator_disconnect(
        (CONNECT + 1).into(),
        (CONNECTION + 1).into(),
        Some(4.into()),
    );
    lane_b.offer(&connected(Some(CONNECT), CONNECTION));
    lane_b.offer(&disconnected(Some(3), CONNECTION));
    assert_eq!(
        next_ready(&lane_b).expect("retained end").reason,
        ConnectionEndReason::Requested
    );
}

#[test]
fn failed_operator_disconnect_preserves_requested_for_correlated_err_only() {
    let lane = lane();
    lane.offer(&connected(Some(CONNECT), CONNECTION));
    lane.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    lane.clear_operator_disconnect(CONNECT.into(), CONNECTION.into(), Some(4.into()));
    // Rejected retry disconnect must not clobber the earlier accepted disconnect's token.
    lane.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    lane.clear_operator_disconnect(CONNECT.into(), CONNECTION.into(), None);

    lane.offer(&BleEvent::ConnectionStateChanged {
        command_id: Some(4.into()),
        connection_id: CONNECTION.into(),
        result: ConnectionStateResult::Err {
            error: BleEventError {
                category: BleErrorCategory::Connection,
                message: "disconnect failed".into(),
                platform_details: None,
            },
        },
    });
    assert_eq!(
        next_ready(&lane).expect("retained end").reason,
        ConnectionEndReason::Requested
    );

    // Unsolicited passive loss after a failed disconnect stays Unrequested.
    let passive = super::ConnectionLane::new(CONNECT.into());
    passive.offer(&connected(Some(CONNECT), CONNECTION));
    passive.expect_operator_disconnect(CONNECT.into(), CONNECTION.into());
    passive.clear_operator_disconnect(CONNECT.into(), CONNECTION.into(), Some(4.into()));
    passive.offer(&disconnected(None, CONNECTION));
    assert_eq!(
        next_ready(&passive).expect("retained end").reason,
        ConnectionEndReason::Unrequested
    );
}
