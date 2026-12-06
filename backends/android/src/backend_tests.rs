//! The invariant the authorization gate depends on.
//!
//! A runtime permission on Android is answered *after* this backend is assembled, so the gate must
//! read what the platform says now — and, because the adapter lane is what a window renders, a
//! snapshot that moved has to reach it exactly once. Both are decided here, without a JVM.

use super::{State, adopt_adapter};
use bleng_core::{AdapterSnapshot, AdapterState, AuthorizationState, BleEvent};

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
