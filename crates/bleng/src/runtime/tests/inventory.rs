use bleng_core::{AdoptPlatformCommand, DeviceQueryKind, QueryDevicesCommand};
use tokio::time::Instant;

use super::support::{
    Arc, BackendGate, BleErrorCategory, BleEvent, BleEventError, CancelOutcome,
    CommandDispatchError, Duration, EventIngressStatus, EventScenario, RecordedCommand,
    RuntimeOwner, ScenarioBackend, WaiterError, command_completed,
};
use crate::runtime::{BeginAdoptPlatform, BeginQueryDevices, OperationSubmission};

const BOUND: Duration = Duration::from_secs(2);

fn query(id: u64) -> RecordedCommand {
    RecordedCommand::QueryDevices(QueryDevicesCommand {
        command_id: id.into(),
        kind: DeviceQueryKind::Bonded,
        service_uuids: vec![],
    })
}

fn begin_query(submission: OperationSubmission) -> BeginQueryDevices {
    BeginQueryDevices {
        submission,
        kind: DeviceQueryKind::Bonded,
        service_uuids: vec![],
    }
}

fn listed(id: u64) -> BleEvent {
    BleEvent::DevicesListed {
        command_id: id.into(),
        devices: vec![],
    }
}

fn adopt(id: u64) -> RecordedCommand {
    RecordedCommand::AdoptPlatform(AdoptPlatformCommand {
        command_id: id.into(),
        platform_id: format!("peer-{id}"),
    })
}

fn begin_adopt(submission: OperationSubmission) -> BeginAdoptPlatform {
    BeginAdoptPlatform {
        platform_id: format!("peer-{}", submission.id.value),
        submission,
    }
}

fn adopted(id: u64, peripheral: u64) -> BleEvent {
    BleEvent::PlatformPeerAdopted {
        command_id: id.into(),
        peripheral_id: peripheral.into(),
    }
}

#[test]
fn active_limits_survive_waiter_timeout_and_drop_until_native_retirement() {
    const LIMIT: u64 = 32;
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let queries = (1..=LIMIT)
        .map(|id| EventScenario::emit_before_return(query(id), vec![command_completed(id, None)]));
    // The first over-limit query consumes a command ID without reaching the backend.
    let adoptions = (LIMIT + 2..=2 * LIMIT + 1)
        .map(|id| EventScenario::emit_before_return(adopt(id), vec![adopted(id, id)]));
    let retry = 2 * LIMIT + 3;
    let denied = BleEventError {
        category: BleErrorCategory::Permission,
        message: "inventory permission denied".into(),
        platform_details: None,
    };
    let failure = command_completed(retry, Some(denied.clone()));
    let (backend, handle) = ScenarioBackend::scripted(queries.chain(adoptions).chain([
        EventScenario::emit_before_return(query(retry), vec![failure.clone()]),
    ]));
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        for id in 1..=LIMIT {
            let pending = owner.begin_operation(begin_query).unwrap();
            assert_eq!(
                owner.next_event(BOUND).await,
                Ok(Some(command_completed(id, None)))
            );
            if id == 1 {
                let deadline = Instant::now() + Duration::from_millis(1);
                assert_eq!(
                    pending.result_slot().wait_until(deadline).await,
                    Err(WaiterError::Timeout)
                );
            }
        }
        assert_eq!(
            owner.run_operation(BOUND, begin_query).await,
            Err(WaiterError::OperationBusy)
        );
        for id in LIMIT + 2..=2 * LIMIT + 1 {
            drop(owner.begin_operation(begin_adopt).unwrap());
            assert_eq!(owner.next_event(BOUND).await, Ok(Some(adopted(id, id))));
        }
        assert_eq!(
            owner.run_operation(BOUND, begin_adopt).await,
            Err(WaiterError::OperationBusy)
        );
        assert_eq!(handle.commands().len(), 2 * LIMIT as usize);
        assert_eq!(
            owner.cancel_operation(1.into()).await,
            Ok(CancelOutcome::NotCancellable)
        );

        assert_eq!(handle.emit(listed(1)), EventIngressStatus::Delivered);
        assert_eq!(owner.next_event(BOUND).await, Ok(Some(listed(1))));
        assert_eq!(
            owner.run_operation(BOUND, begin_query).await,
            Err(WaiterError::Operation(denied))
        );
        assert_eq!(owner.next_event(BOUND).await, Ok(Some(failure)));
        assert_eq!(
            owner.cancel_operation(1.into()).await,
            Ok(CancelOutcome::NotInFlight)
        );

        for event in (2..=LIMIT)
            .map(listed)
            .chain((LIMIT + 2..=2 * LIMIT + 1).map(|id| command_completed(id, None)))
        {
            assert_eq!(handle.emit(event.clone()), EventIngressStatus::Delivered);
            assert_eq!(owner.next_event(BOUND).await, Ok(Some(event)));
        }
        assert_eq!(owner.live_commands_through(retry.into()).await, [0; 3]);
        owner.close().await.unwrap();
    });
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn rejected_adoption_discards_only_its_own_early_callbacks() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let rejection = CommandDispatchError::InvalidState {
        detail: "adoption rejected".into(),
    };
    let (backend, handle) = ScenarioBackend::scripted([
        EventScenario::emit_before_return(adopt(1), vec![adopted(1, 10)]),
        EventScenario::emit_before_reject(
            adopt(2),
            vec![adopted(2, 20), command_completed(2, None)],
            rejection.clone(),
        ),
        EventScenario::emit_before_return(query(3), vec![command_completed(3, None)]),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let first = owner.begin_operation(begin_adopt).unwrap();
        assert_eq!(owner.next_event(BOUND).await, Ok(Some(adopted(1, 10))));
        assert_eq!(
            owner.run_operation(BOUND, begin_adopt).await,
            Err(WaiterError::DispatchRejected(rejection))
        );
        assert_eq!(owner.live_commands_through(2.into()).await, [1; 3]);
        let inventory = owner.begin_operation(begin_query).unwrap();
        assert_eq!(
            owner.next_event(BOUND).await,
            Ok(Some(command_completed(3, None)))
        );

        // Foreign and duplicate callbacks stay observable without replacing either result.
        for event in [
            adopted(2, 99),
            adopted(3, 99),
            listed(1),
            adopted(1, 99),
            command_completed(99, None),
        ] {
            assert_eq!(handle.emit(event.clone()), EventIngressStatus::Delivered);
            assert_eq!(owner.next_event(BOUND).await, Ok(Some(event)));
        }
        assert_eq!(owner.live_commands_through(3.into()).await, [2; 3]);
        assert_eq!(handle.emit(listed(3)), EventIngressStatus::Delivered);
        assert_eq!(
            inventory
                .result_slot()
                .wait_until(Instant::now() + BOUND)
                .await,
            Ok(vec![])
        );
        assert_eq!(
            handle.emit(command_completed(1, None)),
            EventIngressStatus::Delivered
        );
        assert_eq!(
            first.result_slot().wait_until(Instant::now() + BOUND).await,
            Ok(10.into())
        );
        assert_eq!(owner.live_commands_through(3.into()).await, [0; 3]);
        owner.close().await.unwrap();
    });
    assert_eq!(handle.dispose_count(), 1);
}
