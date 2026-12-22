use super::BlengActor;
use crate::{
    runtime::{CommandRoute, RuntimeLifecycle, shared::IdGenerator},
    waiter::WaiterError,
};
use bleng_core::{BleEvent, CancelOutcome, GattCharacteristicId, GattSessionId, PeripheralId};
use std::sync::Arc;

#[path = "publication.rs"]
mod publication;

#[test]
fn explicit_cancellation_retains_pre_dispatch_reservation_until_dispatch_resolves() {
    use tokio::sync::mpsc::channel;

    let lifecycle = Arc::new(RuntimeLifecycle::new());
    let (event_tx, _event_rx) = channel(1);
    let (internal_tx, _) = tokio::sync::mpsc::unbounded_channel();
    let mut actor = BlengActor::new(
        Arc::new(crate::lanes::ObservationRouter::new()),
        Some(event_tx),
        internal_tx,
        lifecycle,
        Arc::default(),
        Arc::new(IdGenerator::default()),
    );
    let connection_id = 10.into();
    let peripheral_id = PeripheralId { value: 20 };
    let session_id = GattSessionId { value: 30 };
    let characteristic_id = GattCharacteristicId { value: 40 };

    actor.reservations.test_connections().reserve_connection(
        peripheral_id,
        0.into(),
        connection_id,
    );
    let (command_id, mut result_rx) = actor
        .register_waiter(CommandRoute::Connection { connection_id })
        .unwrap();
    actor.reservations.test_connections().reserve_read(
        peripheral_id,
        command_id,
        session_id,
        characteristic_id,
    );

    let receiver = match actor.reservations.request_cancellation(command_id) {
        Some(crate::runtime::reservations::CancellationDecision::Accepted(receiver)) => receiver,
        _ => panic!("unexpected cancellation decision"),
    };
    assert!(result_rx.try_recv().is_err());
    assert!(receiver.borrow().is_none());
    assert!(matches!(
        actor.reservations.request_cancellation(command_id),
        Some(crate::runtime::reservations::CancellationDecision::AlreadyRequested(_))
    ));
    assert!(
        !actor
            .reservations
            .try_claim_cancellation_dispatch(command_id)
    );
}

#[test]
fn cancellation_receipt_survives_cancelled_terminal_before_control_returns() {
    for terminal_first in [false, true] {
        cancellation_receipt_survives_early_terminal(
            Ok(CancelOutcome::Requested),
            terminal_first,
            true,
        );
    }
}

#[test]
fn cancellation_rejection_preserves_read_completed_before_control_returns() {
    for terminal_first in [false, true] {
        cancellation_receipt_survives_early_terminal(
            Ok(CancelOutcome::AlreadyTerminal),
            terminal_first,
            false,
        );
    }
}

#[test]
fn typed_boundary_pending_cancel_preserves_public_evidence_until_accept_or_reject() {
    for terminal_first in [false, true] {
        for accepted in [false, true] {
            cancellation_receipt_survives_early_terminal(
                if accepted {
                    Ok(CancelOutcome::Requested)
                } else {
                    Ok(CancelOutcome::NotCancellable)
                },
                terminal_first,
                false,
            );
        }
    }
}

fn cancellation_receipt_survives_early_terminal(
    control_result: Result<CancelOutcome, WaiterError>,
    terminal_first: bool,
    cancelled_terminal: bool,
) {
    use crate::{runtime::reservations::CancellationDecision, waiter::WaiterSuccess};
    use bleng_core::{BleErrorCategory, BleEventError, ConnectionState, ConnectionStateResult};
    use tokio::sync::{mpsc::channel, oneshot::error::TryRecvError};

    let lifecycle = Arc::new(RuntimeLifecycle::new());
    let (event_tx, mut event_rx) = channel(16);
    let (internal_tx, _) = tokio::sync::mpsc::unbounded_channel();
    let mut actor = BlengActor::new(
        Arc::new(crate::lanes::ObservationRouter::new()),
        Some(event_tx),
        internal_tx,
        Arc::clone(&lifecycle),
        Arc::default(),
        Arc::new(IdGenerator::default()),
    );
    let connection_id = 10.into();
    let peripheral_id = PeripheralId { value: 20 };
    let session_id = GattSessionId { value: 30 };
    let characteristic_id = GattCharacteristicId { value: 40 };
    actor.reservations.test_connections().reserve_connection(
        peripheral_id,
        0.into(),
        connection_id,
    );
    actor
        .reservations
        .test_connections()
        .resolve_dispatch_for_conn(connection_id, 0.into(), &Ok(()));
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(0.into()),
        connection_id,
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    });
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: 0.into(),
        error: None,
    });

    let (command_id, mut result_rx) = actor
        .register_waiter(CommandRoute::Connection { connection_id })
        .unwrap();
    actor.reservations.test_connections().reserve_read(
        peripheral_id,
        command_id,
        session_id,
        characteristic_id,
    );
    actor.reservations.resolve_dispatch(command_id, &Ok(()));
    assert!(event_rx.try_recv().is_ok());
    assert!(event_rx.try_recv().is_ok());
    assert_eq!(
        event_rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    );
    let receipt = match actor.reservations.request_cancellation(command_id) {
        Some(CancellationDecision::Accepted(receipt)) => receipt,
        _ => panic!("first cancellation must have its own receipt"),
    };
    assert!(
        actor
            .reservations
            .try_claim_cancellation_dispatch(command_id)
    );
    let repeated_receipt = match actor.reservations.request_cancellation(command_id) {
        Some(CancellationDecision::AlreadyRequested(receipt)) => receipt,
        _ => panic!("concurrent cancellation must share the receipt"),
    };
    assert!(
        !actor
            .reservations
            .try_claim_cancellation_dispatch(command_id)
    );

    let domain = BleEvent::CharacteristicRead {
        command_id,
        connection_id,
        gatt_session_id: session_id,
        characteristic_id,
        value: vec![0xde, 0xad],
    };
    let terminal = BleEvent::CommandCompleted {
        command_id,
        error: cancelled_terminal.then(|| BleEventError {
            category: BleErrorCategory::Cancelled,
            message: "native cancellation won".to_owned(),
            platform_details: None,
        }),
    };
    if !terminal_first {
        actor.handle_ingress_event(domain.clone());
    }
    actor.handle_ingress_event(terminal.clone());
    if terminal_first {
        actor.handle_ingress_event(domain.clone());
    }
    actor.handle_ingress_event(terminal.clone());
    assert_eq!(result_rx.try_recv(), Err(TryRecvError::Empty));
    assert!(
        matches!(receipt.has_changed(), Ok(false)),
        "terminal must not close an unresolved cancellation receipt"
    );

    assert_eq!(
        event_rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty),
        "pending control must not prematurely publish target evidence"
    );
    actor.handle_cancellation_result(command_id, control_result.clone());
    let expected_events = if matches!(control_result, Ok(CancelOutcome::Requested)) {
        vec![terminal.clone(), terminal.clone()]
    } else if terminal_first {
        vec![terminal.clone(), domain.clone(), terminal.clone()]
    } else {
        vec![domain.clone(), terminal.clone(), terminal.clone()]
    };
    for expected_event in expected_events {
        assert_eq!(
            event_rx.try_recv(),
            Ok(expected_event),
            "control={control_result:?}, terminal_first={terminal_first}"
        );
    }
    assert_eq!(
        event_rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty),
        "control release must not duplicate events"
    );
    assert_eq!(*receipt.borrow(), Some(control_result.clone()));
    assert_eq!(*repeated_receipt.borrow(), Some(control_result.clone()));
    let expected = if matches!(control_result, Ok(CancelOutcome::Requested)) {
        Err(WaiterError::Cancelled)
    } else {
        Ok(WaiterSuccess::CharacteristicRead {
            connection_id,
            gatt_session_id: session_id,
            characteristic_id,
            value: vec![0xde, 0xad],
        })
    };
    assert_eq!(result_rx.try_recv(), Ok(expected));
    assert!(
        actor
            .reservations
            .request_cancellation(command_id)
            .is_none()
    );
    assert_eq!(
        actor
            .reservations
            .test_connections()
            .validate_gatt_discovery(connection_id),
        Ok(peripheral_id),
        "completed native reservation must retire after receipt settlement"
    );

    actor.handle_cancellation_result(command_id, control_result.clone());
    assert_eq!(
        event_rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty),
        "duplicate control must not replay public evidence again"
    );
    actor.handle_ingress_event(domain);
    actor.handle_ingress_event(terminal);
    assert_eq!(result_rx.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(*receipt.borrow(), Some(control_result));
    assert!(lifecycle.is_open());
}

#[test]
fn typed_boundary_pending_public_evidence_overflow_fails_closed() {
    use crate::runtime::reservations::CancellationDecision;
    use tokio::sync::mpsc::channel;
    let lifecycle = Arc::new(RuntimeLifecycle::new());
    let (event_tx, mut event_rx) = channel(1);
    let (internal_tx, _) = tokio::sync::mpsc::unbounded_channel();
    let mut actor = BlengActor::new(
        Arc::new(crate::lanes::ObservationRouter::new()),
        Some(event_tx),
        internal_tx,
        Arc::clone(&lifecycle),
        Arc::default(),
        Arc::new(IdGenerator::default()),
    );
    let peripheral = PeripheralId { value: 20 };
    actor
        .reservations
        .test_connections()
        .reserve_connection(peripheral, 0.into(), 10.into());
    let (command_id, mut result_rx) = actor
        .register_waiter(CommandRoute::Connection {
            connection_id: 10.into(),
        })
        .unwrap();
    actor.reservations.test_connections().reserve_read(
        peripheral,
        command_id,
        30.into(),
        40.into(),
    );
    actor.reservations.resolve_dispatch(command_id, &Ok(()));
    let receipt = match actor.reservations.request_cancellation(command_id) {
        Some(CancellationDecision::Accepted(receipt)) => receipt,
        _ => panic!("cancellation must be admitted"),
    };
    assert!(
        actor
            .reservations
            .try_claim_cancellation_dispatch(command_id)
    );
    let domain = BleEvent::CharacteristicRead {
        command_id,
        connection_id: 10.into(),
        gatt_session_id: 30.into(),
        characteristic_id: 40.into(),
        value: vec![1],
    };
    for _ in 0..64 {
        actor.handle_ingress_event(domain.clone());
    }
    assert!(
        lifecycle.is_open(),
        "the connection publication scope admits 64 callbacks"
    );
    actor.handle_ingress_event(domain);
    assert!(receipt.borrow().is_none());
    assert_eq!(lifecycle.phase(), crate::runtime::RuntimePhase::Faulted);
    assert_eq!(
        event_rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    );
    drop(actor);
    assert_eq!(
        result_rx.try_recv(),
        Ok(Err(WaiterError::TransportFault)),
        "overflow must never settle target success"
    );
}

#[test]
fn event_publication_rejects_a_closed_or_faulted_gate_before_enqueueing() {
    use tokio::sync::mpsc::channel;

    for faulted in [false, true] {
        let lifecycle = Arc::new(RuntimeLifecycle::new());
        let (event_tx, mut event_rx) = channel(1);
        let (internal_tx, _) = tokio::sync::mpsc::unbounded_channel();
        let actor = BlengActor::new(
            Arc::new(crate::lanes::ObservationRouter::new()),
            Some(event_tx),
            internal_tx,
            Arc::clone(&lifecycle),
            Arc::default(),
            Arc::new(IdGenerator::default()),
        );
        if faulted {
            lifecycle.fault();
        } else {
            lifecycle.mark_closed();
        }
        assert_eq!(
            actor.publish_event(BleEvent::CommandCompleted {
                command_id: 1.into(),
                error: None,
            }),
            Err(if faulted {
                WaiterError::TransportFault
            } else {
                WaiterError::Closed
            })
        );
        assert_eq!(
            event_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        );
    }
}

#[test]
fn reordered_failed_disconnect_settles_in_flight_sibling_waiters() {
    use bleng_core::{BleErrorCategory, BleEventError, ConnectionState, ConnectionStateResult};
    use tokio::sync::mpsc::channel;

    let lifecycle = Arc::new(RuntimeLifecycle::new());
    let (event_tx, _event_rx) = channel(16);
    let (internal_tx, _) = tokio::sync::mpsc::unbounded_channel();
    let mut actor = BlengActor::new(
        Arc::new(crate::lanes::ObservationRouter::new()),
        Some(event_tx),
        internal_tx,
        Arc::clone(&lifecycle),
        Arc::default(),
        Arc::new(IdGenerator::default()),
    );
    let connection_id = 10.into();
    let peripheral_id = PeripheralId { value: 20 };
    let session_id = GattSessionId { value: 30 };
    let characteristic_id = GattCharacteristicId { value: 40 };

    // Bring connection up.
    actor.reservations.test_connections().reserve_connection(
        peripheral_id,
        0.into(),
        connection_id,
    );
    actor
        .reservations
        .test_connections()
        .resolve_dispatch_for_conn(connection_id, 0.into(), &Ok(()));
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(0.into()),
        connection_id,
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    });
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: 0.into(),
        error: None,
    });

    // Reserve an accepted sibling read command on the live connection.
    let (read_cmd, mut read_rx) = actor
        .register_waiter(CommandRoute::Connection { connection_id })
        .unwrap();
    actor.reservations.test_connections().reserve_read(
        peripheral_id,
        read_cmd,
        session_id,
        characteristic_id,
    );
    actor.reservations.resolve_dispatch(read_cmd, &Ok(()));

    // Reserve an explicit disconnect command.
    let (disconnect_cmd, _disconnect_rx) = actor
        .register_waiter(CommandRoute::Connection { connection_id })
        .unwrap();
    actor
        .reservations
        .test_connections()
        .reserve_disconnect(peripheral_id, disconnect_cmd);
    actor.reservations.resolve_dispatch(disconnect_cmd, &Ok(()));

    // Path B reordering: `CommandCompleted(disconnect_cmd, Err)` arrives BEFORE
    // `ConnectionStateChanged(Some(disconnect_cmd), Err)`.
    let err = BleEventError {
        category: BleErrorCategory::Internal,
        message: "disconnect failed".to_owned(),
        platform_details: None,
    };
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: disconnect_cmd,
        error: Some(err.clone()),
    });
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(disconnect_cmd),
        connection_id,
        result: ConnectionStateResult::Err { error: err },
    });

    // Sibling read waiter must settle immediately with Disconnected rather than hanging.
    assert_eq!(read_rx.try_recv(), Ok(Err(WaiterError::Disconnected)));
}

#[test]
fn path_b_failed_disconnect_buffers_behind_pre_dispatch_child_and_reports_requested() {
    use bleng_core::{
        BleErrorCategory, BleEventError, CommandId, ConnectionState, ConnectionStateResult,
    };
    use tokio::sync::oneshot::error::TryRecvError;

    let lifecycle = Arc::new(RuntimeLifecycle::new());
    let observations = Arc::new(crate::lanes::ObservationRouter::new());
    let (internal_tx, _) = tokio::sync::mpsc::unbounded_channel();
    let mut actor = BlengActor::new(
        Arc::clone(&observations),
        None,
        internal_tx,
        Arc::clone(&lifecycle),
        Arc::default(),
        Arc::new(IdGenerator::default()),
    );
    let connection_id = 10.into();
    let peripheral_id = PeripheralId { value: 20 };
    let connect_cmd: CommandId = 0.into();
    let lane = Arc::new(crate::lanes::ConnectionLane::new(connect_cmd));
    observations.publish(BleEvent::ConnectionStateChanged {
        command_id: Some(connect_cmd),
        connection_id,
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    });
    // Register connection reservation & mark connected.
    actor.reservations.test_connections().reserve_connection(
        peripheral_id,
        connect_cmd,
        connection_id,
    );
    actor
        .reservations
        .test_connections()
        .resolve_dispatch_for_conn(connection_id, connect_cmd, &Ok(()));
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(connect_cmd),
        connection_id,
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    });
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: connect_cmd,
        error: None,
    });
    // Also mirror the live connect event on a standalone lane directly driven via observations.
    lane.offer(&BleEvent::ConnectionStateChanged {
        command_id: Some(connect_cmd),
        connection_id,
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    });

    // Disconnect D1 fails with CommandCompleted(Err) before ConnectionStateChanged(Some(D1), Err).
    let (d1, _d1_rx) = actor
        .register_waiter(CommandRoute::Connection { connection_id })
        .unwrap();
    actor
        .reservations
        .test_connections()
        .reserve_disconnect(peripheral_id, d1);
    observations.expect_operator_disconnect(connect_cmd, connection_id);
    actor.reservations.resolve_dispatch(d1, &Ok(()));
    let err = BleEventError {
        category: BleErrorCategory::Internal,
        message: "disconnect failed".to_owned(),
        platform_details: None,
    };
    actor.handle_ingress_event(BleEvent::CommandCompleted {
        command_id: d1,
        error: Some(err.clone()),
    });

    // Follow-up child RSSI read R2 is reserved pre-dispatch when D1's ConnectionStateChanged arrives.
    let (r2, mut r2_rx) = actor
        .register_waiter(CommandRoute::Connection { connection_id })
        .unwrap();
    actor
        .reservations
        .test_connections()
        .reserve_rssi(peripheral_id, r2);
    actor.handle_ingress_event(BleEvent::ConnectionStateChanged {
        command_id: Some(d1),
        connection_id,
        result: ConnectionStateResult::Err { error: err },
    });
    // Event was buffered behind R2's pending dispatch, so R2 has not settled yet.
    assert_eq!(r2_rx.try_recv(), Err(TryRecvError::Empty));
    // Once R2 dispatch resolves as accepted, buffered D1 loss replays and settles R2 cleanly!
    actor.handle_dispatch_result(r2, Ok(()));
    assert_eq!(r2_rx.try_recv(), Ok(Err(WaiterError::Disconnected)));
}
