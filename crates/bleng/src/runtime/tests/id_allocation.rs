use super::support::{
    Arc, BackendGate, ConnectCommand, ConnectionId, Duration, EventIngressStatus, EventScenario,
    RecordedCommand, RuntimeOwner, ScenarioBackend, command_completed, connect_scenario,
    connected_event,
};

#[test]
fn failed_waiter_registration_and_cancellation_consume_ids_without_reuse() {
    let owner = RuntimeOwner::new().unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let command_ids = Arc::clone(&owner.command_ids);
        owner
            .actor
            .ask_test(move |actor| {
                Box::pin(async move { actor.check_consumed_ids_for_test(&command_ids) })
            })
            .await
            .unwrap()
            .unwrap();
        owner.close().await.unwrap();
    });
}

#[test]
fn equal_valued_command_and_connection_ids_still_require_exact_correlation() {
    for terminal_first in [false, true] {
        let owner = RuntimeOwner::new_assuming_initialized().unwrap();
        let second_connect = RecordedCommand::Connect(ConnectCommand {
            auto_connect: false,
            command_id: 2.into(),
            connection_id: 2.into(),
            peripheral_id: 20.into(),
        });
        let (backend, handle) = ScenarioBackend::scripted([
            connect_scenario(1, 1, 10),
            EventScenario::accept(second_connect.clone()),
        ]);
        owner
            .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
            .unwrap();
        let host = tokio::runtime::Builder::new_multi_thread()
            .enable_time()
            .build()
            .unwrap();
        host.block_on(async {
            let deadline = Duration::from_secs(2);
            assert_eq!(owner.connect(10.into(), deadline).await, Ok(1.into()));
            for _ in 0..2 {
                owner.next_event(deadline).await.unwrap().unwrap();
            }
            let mut pending = Box::pin(owner.connect(20.into(), deadline));
            tokio::time::timeout(deadline, async {
                loop {
                    tokio::select! {
                        result = &mut pending => panic!("connect completed before callbacks: {result:?}"),
                        _ = tokio::task::yield_now() => {}
                    }
                    if handle.commands().last() == Some(&second_connect) {
                        break;
                    }
                }
            })
            .await
            .unwrap();
            for event in [connected_event(1, 2), connected_event(2, 1)] {
                assert_eq!(handle.emit(event), EventIngressStatus::Delivered);
            }
            // The next published event must skip both mismatched pairs, even though
            // every individual ID belongs to a real reservation.
            let marker = command_completed(1, None);
            assert_eq!(handle.emit(marker.clone()), EventIngressStatus::Delivered);
            assert_eq!(owner.next_event(deadline).await, Ok(Some(marker)));
            assert!(tokio::time::timeout(Duration::from_millis(20), &mut pending).await.is_err());

            let domain = connected_event(2, 2);
            let terminal = command_completed(2, None);
            let (first, second) = if terminal_first { (terminal, domain) } else { (domain, terminal) };
            assert_eq!(handle.emit(first.clone()), EventIngressStatus::Delivered);
            assert_eq!(owner.next_event(deadline).await, Ok(Some(first)));
            assert!(tokio::time::timeout(Duration::from_millis(20), &mut pending).await.is_err());
            assert_eq!(handle.emit(second), EventIngressStatus::Delivered);
            assert_eq!(pending.await, Ok(ConnectionId { value: 2 }));
            assert!(!owner.faulted_for_test());
            owner.close().await.unwrap();
        });
        assert_eq!(handle.commands().len(), 2);
        assert_eq!(handle.dispose_count(), 1);
    }
}
