use super::*;
use crate::connection::handle_adapter_state_change;
use objc2_core_bluetooth::{CBManagerAuthorization, CBManagerState};

fn loss_with_missing_terminal() -> State {
    let mut state = State::new(Duration::from_secs(30));
    let auth = CBManagerAuthorization::AllowedAlways;
    handle_adapter_state_change(&mut state, CBManagerState::PoweredOn, auth, &mut Vec::new());
    state.insert_connection(Connection::new(
        ConnectionId { value: 11 },
        PeripheralId { value: 7 },
        "peer".to_owned(),
        CommandId { value: 4 },
    ));
    for code in [
        CBManagerState::PoweredOff,
        CBManagerState::PoweredOff,
        CBManagerState::Resetting,
    ] {
        handle_adapter_state_change(&mut state, code, auth, &mut Vec::new());
        assert_eq!(state.recovery, Recovery::Lost);
        assert!(state.is_quarantined("peer"));
    }
    state
}

#[test]
fn recovery_survives_transient_unknown_until_authorized_power_returns() {
    let auth = CBManagerAuthorization::AllowedAlways;
    let on = CBManagerState::PoweredOn;
    for already_queued in [false, true] {
        let mut state = loss_with_missing_terminal();
        if already_queued {
            assert!(state.queue_recovery(on, auth));
        }
        let mut events = Vec::new();
        for authorization in [auth, CBManagerAuthorization::NotDetermined, auth] {
            handle_adapter_state_change(
                &mut state,
                CBManagerState::Unknown,
                authorization,
                &mut events,
            );
            assert_eq!(state.recovery, Recovery::Lost);
            assert_eq!(state.adapter.state, bleng_core::AdapterState::Unknown);
            assert!(state.is_quarantined("peer"));
            assert!(!state.queue_recovery(on, CBManagerAuthorization::NotDetermined));
        }
        assert_eq!(events.len(), 3);
        assert!(state.queue_recovery(on, auth));
        assert!(state.queue_recovery(on, auth));
        assert_eq!(state.recovery, Recovery::Queued);
    }
}

#[test]
fn recovery_unknown_cannot_override_denial_or_a_late_terminal() {
    let auth = CBManagerAuthorization::AllowedAlways;
    for denied in [
        CBManagerAuthorization::Denied,
        CBManagerAuthorization::Restricted,
    ] {
        let mut state = loss_with_missing_terminal();
        for authorization in [denied, auth] {
            handle_adapter_state_change(
                &mut state,
                CBManagerState::Unknown,
                authorization,
                &mut Vec::new(),
            );
            assert_eq!(state.recovery, Recovery::Idle);
            assert!(!state.queue_recovery(CBManagerState::PoweredOn, auth));
        }
        assert!(state.is_quarantined("peer"));
    }
    let mut state = loss_with_missing_terminal();
    state.route_link_terminal("peer");
    handle_adapter_state_change(&mut state, CBManagerState::Unknown, auth, &mut Vec::new());
    assert_eq!(state.recovery, Recovery::Idle);
    assert!(!state.queue_recovery(CBManagerState::PoweredOn, auth));
}

#[test]
fn recovery_first_unknown_belongs_to_the_new_manager() {
    let mut state = loss_with_missing_terminal();
    let auth = CBManagerAuthorization::AllowedAlways;
    assert!(state.queue_recovery(CBManagerState::PoweredOn, auth));
    state.recovery = Recovery::AwaitingState;
    state.manager_replaced();
    let id = state.identities.allocate("restored").unwrap();
    state.pin_restored(PeripheralId { value: id });
    for _ in 0..2 {
        handle_adapter_state_change(&mut state, CBManagerState::Unknown, auth, &mut Vec::new());
        assert_eq!(state.recovery, Recovery::Idle);
        assert!(state.recovery_watchdog.active().is_none());
        assert!(state.restored.contains(&id));
        assert_eq!(state.identities.id_for("restored"), Some(id));
    }
}

#[test]
fn recovery_rechecks_late_terminals_restoration_and_live_work() {
    let on = CBManagerState::PoweredOn;
    let auth = CBManagerAuthorization::AllowedAlways;
    let mut state = loss_with_missing_terminal();
    assert!(!state.queue_recovery(on, CBManagerAuthorization::Denied));
    assert!(state.queue_recovery(on, auth));
    assert_eq!(state.route_link_terminal("peer"), None);
    assert!(!state.queue_recovery(on, auth));
    handle_adapter_state_change(&mut state, on, auth, &mut Vec::new());
    assert_eq!(state.recovery, Recovery::Idle);

    for case in 0..6 {
        let mut state = loss_with_missing_terminal();
        match case {
            0 => state.restored_scan = true,
            1 => {
                state.pin_restored(PeripheralId { value: 8 });
            }
            2 => state.insert_connection(Connection::new(
                ConnectionId { value: 12 },
                PeripheralId { value: 8 },
                "live".to_owned(),
                CommandId { value: 5 },
            )),
            3 => state
                .scans
                .start(bleng_core::ScanSessionId { value: 3 }, Default::default()),
            4 => state.disposed = true,
            _ => state.recovery = Recovery::Idle,
        }
        assert!(!state.queue_recovery(on, auth));
        assert!(state.is_quarantined("peer"));
    }
}

#[test]
fn replacement_deadline_is_single_shot_and_cannot_fabricate_power_or_expire_a_new_manager() {
    for timeout_first in [false, true] {
        let mut state = loss_with_missing_terminal();
        let auth = CBManagerAuthorization::AllowedAlways;
        assert!(state.queue_recovery(CBManagerState::PoweredOn, auth));
        state.recovery = Recovery::AwaitingState;
        state.manager_replaced();
        let (token, ()) = state.recovery_watchdog.active().unwrap();
        let mut events = Vec::new();
        if timeout_first {
            crate::shared::expire_locked(&mut state, 0, token, &mut events);
            crate::shared::expire_locked(&mut state, 0, token, &mut events);
            assert!(
                matches!(events.as_slice(), [BleEvent::BackendError { error }] if error.category == bleng_core::BleErrorCategory::Timeout)
            );
            assert_eq!(state.recovery, Recovery::AwaitingState);
            events.clear();
        }
        handle_adapter_state_change(&mut state, CBManagerState::PoweredOn, auth, &mut events);
        crate::shared::expire_locked(&mut state, 0, token, &mut events);
        assert!(matches!(
            events.as_slice(),
            [BleEvent::AdapterSnapshotChanged {
                command_id: None,
                ..
            }]
        ));
        assert_eq!(state.recovery, Recovery::Idle);
        assert!(!state.queue_recovery(CBManagerState::PoweredOn, auth));
        assert!(state.admit_new_link("peer").is_ok());
    }
}

#[test]
fn idle_adapter_loss_fences_the_peer_until_its_old_disconnect() {
    use crate::connection::{ConnectTransition, handle_connected, handle_disconnected};
    use bleng_core::{BleEvent, CommandDispatchError, ConnectionStateResult};

    let mut state = State::new(Duration::from_secs(30));
    let auth = CBManagerAuthorization::AllowedAlways;
    let mut events = Vec::new();
    handle_adapter_state_change(&mut state, CBManagerState::PoweredOn, auth, &mut events);
    let peer = "idle";
    let peripheral = PeripheralId {
        value: state.identities.allocate(peer).unwrap(),
    };
    let old = ConnectionId { value: 11 };
    let new = ConnectionId { value: 22 };
    state.insert_connection(Connection::new(
        old,
        peripheral,
        peer.to_owned(),
        CommandId { value: 101 },
    ));
    assert!(matches!(
        handle_connected(&mut state, old, &mut events),
        ConnectTransition::SetDelegate
    ));
    events.clear();
    handle_adapter_state_change(&mut state, CBManagerState::PoweredOff, auth, &mut events);
    assert!(matches!(
        events.as_slice(),
        [BleEvent::AdapterSnapshotChanged { .. }, BleEvent::ConnectionStateChanged {
            connection_id, result: ConnectionStateResult::Err { .. }, ..
        }] if *connection_id == old
    ));
    handle_adapter_state_change(&mut state, CBManagerState::PoweredOn, auth, &mut events);
    assert_eq!(state.identities.id_for(peer), Some(peripheral.value));
    assert!(state.connections.is_empty() && state.connection_by_identifier.is_empty());
    assert!(state.admit_new_link("other").is_ok());
    assert!(matches!(
        state.admit_new_link(peer),
        Err(CommandDispatchError::InvalidState { .. })
    ));

    events.clear();
    if let Some(id) = state.route_link_terminal(peer) {
        handle_disconnected(&mut state, id, None, &mut events);
    }
    assert!(events.is_empty());
    state.admit_new_link(peer).unwrap();
    state.insert_connection(Connection::new(
        new,
        peripheral,
        peer.to_owned(),
        CommandId { value: 202 },
    ));
    assert!(matches!(
        handle_connected(&mut state, new, &mut events),
        ConnectTransition::SetDelegate
    ));
    assert_eq!(state.route_link_terminal(peer), Some(new));
}

#[test]
fn missing_terminal_survives_reset_but_does_not_block_a_fresh_owner() {
    let mut state = State::new(Duration::from_secs(30));
    let peer = "undrained";
    let old = state.identities.allocate(peer).unwrap();
    let id = ConnectionId { value: 11 };
    let mut link = Connection::new(
        id,
        PeripheralId { value: old },
        peer.to_owned(),
        CommandId { value: 101 },
    );
    link.phase = ConnectionPhase::Connected;
    link.connect_command = None;
    state.insert_connection(link);
    for code in [
        CBManagerState::PoweredOff,
        CBManagerState::PoweredOn,
        CBManagerState::Resetting,
        CBManagerState::PoweredOn,
    ] {
        handle_adapter_state_change(
            &mut state,
            code,
            CBManagerAuthorization::AllowedAlways,
            &mut Vec::new(),
        );
        assert!(state.admit_new_link(peer).is_err());
    }
    assert_ne!(state.identities.allocate(peer).unwrap(), old);
    assert!(state.admit_new_link(peer).is_err());
    assert!(state.active_resource_counts().iter().all(|(_, n)| *n == 0));
    state.disposed = true;
    assert!(state.remove_all_connections().is_empty());
    assert!(!state.is_quarantined(peer));
    let fresh = State::new(Duration::from_secs(30));
    assert!(fresh.admit_new_link(peer).is_ok());
}

#[test]
fn adapter_invalidation_never_reissues_an_old_peripheral_handle() {
    for code in [
        CBManagerState::Resetting,
        CBManagerState::Unsupported,
        CBManagerState::Unauthorized,
        CBManagerState::Unknown,
    ] {
        let mut state = State::new(Duration::from_secs(30));
        let old = state.identities.allocate("peer").unwrap();
        state.pin_restored(PeripheralId { value: old });
        let mut events = Vec::new();
        for transition in [CBManagerState::PoweredOn, code, CBManagerState::PoweredOn] {
            let authorization = if transition == CBManagerState::Unauthorized {
                CBManagerAuthorization::Denied
            } else {
                CBManagerAuthorization::AllowedAlways
            };
            handle_adapter_state_change(&mut state, transition, authorization, &mut events);
        }
        assert!(state.restored.is_empty(), "{code:?}");
        assert!(state.identities.identity_of(old).is_none(), "{code:?}");
        assert_ne!(state.identities.allocate("peer"), Some(old), "{code:?}");
    }
}

#[test]
fn adapter_startup_unknown_and_powered_off_preserve_restored_identity() {
    let mut state = State::new(Duration::from_secs(30));
    let id = state.identities.allocate("restored").unwrap();
    state.pin_restored(PeripheralId { value: id });
    for code in [
        CBManagerState::Unknown,
        CBManagerState::PoweredOn,
        CBManagerState::PoweredOff,
    ] {
        handle_adapter_state_change(
            &mut state,
            code,
            CBManagerAuthorization::AllowedAlways,
            &mut Vec::new(),
        );
        assert!(state.restored.contains(&id));
        assert_eq!(state.identities.id_for("restored"), Some(id));
    }
}

#[test]
fn clear_restored_allows_manager_replacement_after_adoption() {
    let mut state = loss_with_missing_terminal();
    let id = state.identities.allocate("restored-peer").unwrap();
    state.pin_restored(PeripheralId { value: id });
    assert!(!state.can_replace_manager());
    state.clear_restored(PeripheralId { value: id });
    assert!(state.can_replace_manager());

    let second = state.identities.allocate("restored-peer-2").unwrap();
    state.pin_restored(PeripheralId { value: second });
    assert!(!state.can_replace_manager());
    state.clear_restored_identifier("restored-peer-2");
    assert!(state.can_replace_manager());
}

#[test]
fn resetting_invalidates_restored_state_before_arming_manager_recovery() {
    let mut state = loss_with_missing_terminal();
    let restored_id = state.identities.allocate("unadopted-restored").unwrap();
    state.pin_restored(PeripheralId { value: restored_id });
    state.restored_scan = true;
    // Before Resetting, unadopted restored state holds back manager replacement.
    assert!(!state.can_replace_manager());

    // Transitioning to Resetting invalidates all restored CBPeripherals and any restored scan
    // before evaluating `can_replace_manager()`, so recovery arms and later PoweredOn queues it.
    let mut events = Vec::new();
    handle_adapter_state_change(
        &mut state,
        CBManagerState::PoweredOn,
        CBManagerAuthorization::AllowedAlways,
        &mut events,
    );
    handle_adapter_state_change(
        &mut state,
        CBManagerState::Resetting,
        CBManagerAuthorization::AllowedAlways,
        &mut events,
    );
    assert!(state.restored.is_empty());
    assert!(!state.restored_scan);
    assert!(state.can_replace_manager());
    assert_eq!(state.recovery, Recovery::Lost);
    assert!(state.queue_recovery(
        CBManagerState::PoweredOn,
        CBManagerAuthorization::AllowedAlways,
    ));
    assert_eq!(state.recovery, Recovery::Queued);
}
