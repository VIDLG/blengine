//! Presence is an observation with one identity rule: the platform address names the peer, and the
//! key it becomes is the id every other surface already uses.

use super::publish;
use crate::model::State;
use bleng_core::{AdapterSnapshot, AdapterState, AuthorizationState, BleEvent};

fn ready() -> State {
    let mut state = State::default();
    state.initialized = true;
    state.adapter = Some(AdapterSnapshot {
        state: AdapterState::PoweredOn,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: Some("phone".to_owned()),
    });
    state
}

fn presence(events: &[BleEvent]) -> Option<(bool, &str, Option<&str>)> {
    events.iter().find_map(|event| match event {
        BleEvent::CompanionPresenceChanged {
            present,
            key,
            local_name,
        } => Some((*present, key.as_str(), local_name.as_deref())),
        _ => None,
    })
}

#[test]
fn one_peer_keeps_one_key_across_transitions_and_address_case() {
    let mut state = ready();
    let mut appearing = Vec::new();
    let mut disappearing = Vec::new();

    publish(
        &mut state,
        &mut appearing,
        "AA:BB:CC:DD:EE:02",
        Some("Watch".to_owned()),
        true,
    );
    publish(
        &mut state,
        &mut disappearing,
        " aa:bb:cc:dd:ee:02 ",
        None,
        false,
    );

    let (present, key, name) = presence(&appearing).expect("the appear transition");
    assert!(present);
    assert_eq!(name, Some("Watch"));
    let (absent, absent_key, _) = presence(&disappearing).expect("the disappear transition");
    assert!(!absent);
    assert_eq!(
        key, absent_key,
        "the same peer must keep one owner-scoped key"
    );
    assert!(!key.is_empty(), "a presence key is never empty");
}

#[test]
fn a_key_is_the_id_another_surface_already_allocated() {
    // Scanning (or `adopt_platform`) allocates the peer's id first; presence must address that same
    // peer rather than minting a second identity for the same address.
    let mut state = ready();
    let id = state.peripheral_id("AA:BB:CC:DD:EE:02").expect("an id");
    let mut events = Vec::new();

    publish(&mut state, &mut events, "aa:bb:cc:dd:ee:02", None, true);

    let (_, key, _) = presence(&events).expect("the transition");
    assert_eq!(key, id.value.to_string());
}

#[test]
fn a_transition_before_the_backend_is_ready_is_dropped() {
    // No adapter means no event lane; replaying the transition later would invent a fact that was
    // not observed then.
    let mut state = State::default();
    let mut events = Vec::new();

    assert_eq!(
        publish(&mut state, &mut events, "AA:BB:CC:DD:EE:02", None, true),
        None
    );
    assert!(events.is_empty());
}

#[test]
fn a_disposed_backend_does_not_publish() {
    let mut state = ready();
    state.disposed = true;
    let mut events = Vec::new();

    assert_eq!(
        publish(&mut state, &mut events, "AA:BB:CC:DD:EE:02", None, true),
        None
    );
    assert!(events.is_empty());
}

#[test]
fn an_empty_address_is_not_a_peer() {
    let mut state = ready();
    let mut events = Vec::new();

    assert_eq!(publish(&mut state, &mut events, "   ", None, true), None);
    assert!(events.is_empty());
}
