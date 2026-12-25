use crate::waiter::{
    WaiterCloseReason, WaiterError, WaiterOutcome, WaiterRegistry, WaiterSender, WaiterSuccess,
};
use bleng_core::{AdapterSnapshot, AdapterState, AuthorizationState, CommandId, ConnectionId};
use tokio::sync::oneshot::{self, error::TryRecvError};

impl WaiterRegistry {
    pub(crate) fn register(
        &mut self,
        command_id: CommandId,
        fails_on_disconnect: bool,
    ) -> Result<oneshot::Receiver<WaiterOutcome>, WaiterError> {
        let (result_tx, result_rx) = WaiterSender::new();
        self.register_sender(command_id, fails_on_disconnect, result_tx)?;
        Ok(result_rx)
    }

    pub(crate) fn timeout(&mut self, command_id: CommandId) {
        self.finish(command_id, Err(WaiterError::Timeout));
    }
}

fn id(value: u64) -> CommandId {
    CommandId { value }
}

fn connection(value: u64) -> ConnectionId {
    ConnectionId { value }
}

#[test]
fn failure_evidence_is_non_consuming_and_only_the_first_outcome_counts() {
    for (outcome, failed) in [
        (Ok(WaiterSuccess::Connected(connection(1))), false),
        (Err(WaiterError::Cancelled), false),
        (Err(WaiterError::Closed), false),
        (Err(WaiterError::Timeout), false),
        (Err(WaiterError::TransportFault), false),
        (Err(WaiterError::PeripheralBusy), true),
        (Err(WaiterError::Disconnected), true),
    ] {
        let (sender, mut receiver) = WaiterSender::new();
        assert!(!sender.has_definitive_failure());
        sender.send(outcome.clone());
        sender.send(if failed {
            Err(WaiterError::Closed)
        } else {
            Err(WaiterError::Disconnected)
        });
        assert_eq!(sender.has_definitive_failure(), failed);
        assert_eq!(receiver.try_recv(), Ok(outcome));
        assert_eq!(receiver.try_recv(), Err(TryRecvError::Closed));
    }
}

#[test]
fn registry_delivers_one_explicit_result_and_ignores_late_results() {
    let mut registry = WaiterRegistry::new();
    let mut result_rx = registry.register(id(1), false).unwrap();
    let success = Ok(WaiterSuccess::Initialized(AdapterSnapshot {
        state: AdapterState::PoweredOn,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: Some("adapter".to_owned()),
    }));

    registry.finish(id(1), success.clone());
    registry.finish(id(1), Err(WaiterError::TransportFault));

    assert_eq!(result_rx.try_recv(), Ok(success));
    assert_eq!(result_rx.try_recv(), Err(TryRecvError::Closed));
}

#[test]
fn registry_accepts_out_of_order_unique_ids_but_rejects_live_duplicates() {
    let mut registry = WaiterRegistry::new();
    let mut second = registry.register(id(2), false).unwrap();
    let mut first = registry.register(id(1), false).unwrap();
    assert!(matches!(
        registry.register(id(2), false),
        Err(WaiterError::InvalidCommandId)
    ));
    registry.cancel(id(1));
    assert_eq!(first.try_recv(), Ok(Err(WaiterError::Cancelled)));
    assert_eq!(second.try_recv(), Err(TryRecvError::Empty));
    registry.timeout(id(2));
    assert_eq!(second.try_recv(), Ok(Err(WaiterError::Timeout)));
}

#[test]
fn registry_retirement_at_maximum_keeps_independent_outcomes_and_rejects_zero() {
    let mut registry = WaiterRegistry::new();
    let mut penultimate = registry.register(id(u64::MAX - 1), true).unwrap();
    let mut last = registry.register(id(u64::MAX), true).unwrap();
    registry.cancel(id(u64::MAX - 1));
    registry.timeout(id(u64::MAX));
    assert_eq!(penultimate.try_recv(), Ok(Err(WaiterError::Cancelled)));
    assert_eq!(last.try_recv(), Ok(Err(WaiterError::Timeout)));

    assert!(matches!(
        registry.register(id(0), false),
        Err(WaiterError::InvalidCommandId)
    ));
    let mut earlier_submission = registry.register(id(1), false).unwrap();
    registry.cancel(id(u64::MAX));
    assert_eq!(earlier_submission.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn registry_retires_only_connection_bound_waiters_after_passive_loss() {
    let mut registry = WaiterRegistry::new();
    let mut connected_rx = registry.register(id(1), true).unwrap();
    let mut explicit_disconnect_rx = registry.register(id(2), false).unwrap();
    let mut unrelated_rx = registry.register(id(3), false).unwrap();

    registry.disconnect_commands([id(1), id(2), id(3)]);

    assert_eq!(connected_rx.try_recv(), Ok(Err(WaiterError::Disconnected)));
    assert_eq!(explicit_disconnect_rx.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(unrelated_rx.try_recv(), Err(TryRecvError::Empty));

    registry.finish(id(2), Ok(WaiterSuccess::Disconnected(connection(10))));
    assert_eq!(
        explicit_disconnect_rx.try_recv(),
        Ok(Ok(WaiterSuccess::Disconnected(connection(10))))
    );
}

#[test]
fn cancellation_and_timeout_only_retire_the_waiter() {
    let mut registry = WaiterRegistry::new();
    let mut cancelled_rx = registry.register(id(1), false).unwrap();
    let mut timed_out_rx = registry.register(id(2), false).unwrap();

    registry.cancel(id(1));
    registry.timeout(id(2));

    assert_eq!(cancelled_rx.try_recv(), Ok(Err(WaiterError::Cancelled)));
    assert_eq!(timed_out_rx.try_recv(), Ok(Err(WaiterError::Timeout)));
    let mut next_rx = registry.register(id(3), false).unwrap();
    registry.finish(id(1), Err(WaiterError::TransportFault));
    registry.finish(id(2), Err(WaiterError::TransportFault));
    assert_eq!(next_rx.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn close_fails_all_waiters_and_rejects_future_registration() {
    let mut registry = WaiterRegistry::new();
    let mut first_rx = registry.register(id(1), false).unwrap();
    let mut second_rx = registry.register(id(2), false).unwrap();

    registry.close(WaiterCloseReason::TransportFault);
    registry.close(WaiterCloseReason::Closed);

    assert_eq!(first_rx.try_recv(), Ok(Err(WaiterError::TransportFault)));
    assert_eq!(second_rx.try_recv(), Ok(Err(WaiterError::TransportFault)));
    assert!(matches!(
        registry.register(id(3), false),
        Err(WaiterError::TransportFault)
    ));
}

#[test]
fn completed_loss_deferred_results_release_on_caller_retirement_or_transport_fault() {
    for mode in 0..4 {
        let mut registry = WaiterRegistry::new();
        let mut result_rx = registry.register(id(1), true).unwrap();
        registry.defer_result(id(1), Ok(WaiterSuccess::Connected(connection(10))));
        assert_eq!(result_rx.try_recv(), Err(TryRecvError::Empty));
        if mode == 3 {
            drop(result_rx);
            let mut next = registry.register(id(2), false).unwrap();
            assert!(!registry.try_finish_deferred(id(1)));
            assert_eq!(next.try_recv(), Err(TryRecvError::Empty));
        } else {
            let error = match mode {
                0 => {
                    registry.timeout(id(1));
                    WaiterError::Timeout
                }
                1 => {
                    registry.cancel(id(1));
                    WaiterError::Cancelled
                }
                _ => {
                    registry.close(WaiterCloseReason::TransportFault);
                    WaiterError::TransportFault
                }
            };
            assert_eq!(result_rx.try_recv(), Ok(Err(error)));
            assert_eq!(result_rx.try_recv(), Err(TryRecvError::Closed));
        }
        registry.defer_result(id(1), Ok(WaiterSuccess::Connected(connection(10))));
        assert!(
            !registry.try_finish_deferred(id(1)),
            "retired results must not be reinserted"
        );
    }
}

#[test]
fn dropped_receivers_are_reclaimed_without_reusing_ids() {
    let mut registry = WaiterRegistry::new();
    let result_rx = registry.register(id(1), false).unwrap();
    drop(result_rx);

    let _result_rxs: Vec<_> = (2..=65)
        .map(|value| registry.register(id(value), false))
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(matches!(
        registry.register(id(66), false),
        Err(WaiterError::CapacityExceeded)
    ));
}

#[test]
fn teardown_waiters_bypass_ordinary_pending_cap_and_do_not_consume_ordinary_slots() {
    let mut registry = WaiterRegistry::new();
    let _ordinary: Vec<_> = (1..=64)
        .map(|value| registry.register(id(value), false))
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(matches!(
        registry.register(id(65), false),
        Err(WaiterError::CapacityExceeded)
    ));

    let (teardown_tx, mut teardown_rx) = WaiterSender::new();
    registry
        .register_teardown_sender(id(66), false, teardown_tx)
        .expect("teardown command must not be blocked by full ordinary waiter table");
    registry.finish(id(66), Ok(WaiterSuccess::Disconnected(connection(1))));
    assert_eq!(
        teardown_rx.try_recv(),
        Ok(Ok(WaiterSuccess::Disconnected(connection(1))))
    );
}
