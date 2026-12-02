//! `act` runs the mutation under the lock, hands the action a fresh event buffer, and returns the
//! action's own value — with or without a sink attached.

use blehub::{BackendEventIngressHandle, BleEvent};

use super::*;

struct State {
    value: u32,
}

impl EventSink for State {
    fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>> {
        // This double has no real ingress; the rule under test is the one that holds when there is
        // nothing to deliver to, plus the buffer and lock discipline around it.
        None
    }
}

fn state() -> State {
    State { value: 0 }
}

fn completed(command: u64) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: blehub::CommandId { value: command },
        error: None,
    }
}

#[test]
fn act_returns_the_actions_value_and_keeps_its_mutations() {
    let shared = Shared::new(state());
    let returned = shared.act(|state, _events| {
        state.value = 7;
        "done"
    });
    assert_eq!(returned, "done");
    assert_eq!(shared.lock().value, 7);
}

#[test]
fn every_act_gets_its_own_event_buffer() {
    let shared = Shared::new(state());
    // An action that leaves an event behind must not hand it to the next action.
    shared.act(|_, events| events.push(completed(1)));
    assert_eq!(shared.act(|_, events| events.len()), 0);
}

#[test]
fn a_panicking_action_does_not_poison_the_next_one() {
    let shared = Arc::new(Shared::new(state()));
    let inside = shared.clone();
    let panicked = std::thread::spawn(move || {
        inside.act(|state, _events| {
            state.value = 1;
            panic!("a simulated callback panics");
        });
    })
    .join();
    assert!(panicked.is_err());
    // The state is still readable and mutable: one bad callback is not a dead backend.
    assert_eq!(shared.lock().value, 1);
    shared.act(|state, _events| state.value = 2);
    assert_eq!(shared.lock().value, 2);
}

#[test]
fn a_mutation_still_collects_its_events_when_there_is_no_sink() {
    let shared = Shared::new(state());
    let produced = shared.act(|_, events| {
        events.push(completed(2));
        events.len()
    });
    assert_eq!(produced, 1);
    deliver(None, Vec::new());
}
