use super::support::{
    Arc, BackendGate, BleErrorCategory, BleEvent, BleEventError, BlockedDispatch,
    BlockingDispatchBackend, CommandDispatchError, CommandId, ConnectCommand, ConnectionId,
    ConnectionStateResult, DiscoverGattCommand, Duration, EventIngressStatus, EventScenario,
    GattCharacteristicId, GattSessionId, HoldActor, Mutex, Notify, PeripheralId, RecordedCommand,
    RuntimeOwner, ScenarioBackend, WaiterError, WaiterSuccess, WriteType, command_completed,
    connect_scenario, connected_event, disconnect_command, disconnected_event, mpsc,
    passive_disconnect_error_event, read_command, read_discovery, read_terminal, read_value,
    rssi_command, rssi_terminal, rssi_value, wait_for_dispatch, write_command,
};

#[test]
fn connection_container_preserves_owned_roots_and_isolates_late_terminals_after_reconnect() {
    use crate::runtime::reservations::ConnectionReservations;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let mut connections = ConnectionReservations::default();
    connections.reserve_connection(10.into(), 1.into(), 1.into());
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            connections.reserve_connection(10.into(), 2.into(), 2.into());
        }))
        .is_err()
    );
    assert_eq!(
        connections.require_peripheral_available(10.into()),
        Err(WaiterError::PeripheralBusy)
    );
    assert_eq!(connections.require_peripheral_available(20.into()), Ok(()));
    assert!(
        connections
            .resolve_dispatch_for_conn(2.into(), 2.into(), &Ok(()))
            .is_none()
    );
    assert_eq!(
        connections.validate_disconnect(2.into()),
        Err(WaiterError::ConnectionNotActive)
    );

    connections.reserve_connection(20.into(), 2.into(), 2.into());
    for id in [1, 2] {
        connections
            .resolve_dispatch_for_conn(id.into(), id.into(), &Ok(()))
            .unwrap();
        connections.record_event(&connected_event(id, id)).unwrap();
        assert_eq!(connections.validate_rssi(id.into()), Ok((id * 10).into()));
    }
    connections
        .progress_for_conn_mut(1.into(), 1.into())
        .unwrap()
        .record_terminal(&Ok(()));
    assert_eq!(
        connections.waiter_result_for_conn(1.into(), 1.into()),
        Some(Ok(WaiterSuccess::Connected(1.into())))
    );
    assert_eq!(connections.waiter_result_for_conn(2.into(), 2.into()), None);

    connections
        .record_event(&disconnected_event(None, 1))
        .unwrap();
    connections.retire_completed();
    assert_eq!(connections.require_peripheral_available(10.into()), Ok(()));
    assert_eq!(
        connections.require_peripheral_available(20.into()),
        Err(WaiterError::PeripheralBusy)
    );
    connections.reserve_connection(10.into(), 3.into(), 3.into());
    connections
        .resolve_dispatch_for_conn(3.into(), 3.into(), &Ok(()))
        .unwrap();
    connections.record_event(&connected_event(3, 3)).unwrap();
    assert_eq!(connections.validate_rssi(3.into()), Ok(10.into()));

    // Reusing a peripheral never reuses its old connection or command identity.
    assert!(
        connections
            .progress_for_conn_mut(1.into(), 1.into())
            .is_none()
    );
    assert_eq!(connections.waiter_result_for_conn(3.into(), 3.into()), None);
    assert_eq!(connections.waiter_result_for_conn(2.into(), 2.into()), None);
    connections
        .progress_for_conn_mut(3.into(), 3.into())
        .unwrap()
        .record_terminal(&Ok(()));
    assert_eq!(
        connections.waiter_result_for_conn(3.into(), 3.into()),
        Some(Ok(WaiterSuccess::Connected(3.into())))
    );
    assert_eq!(connections.waiter_result_for_conn(2.into(), 2.into()), None);
}

#[test]
fn disconnect_requires_exact_domain_and_terminal_then_allows_reconnect() {
    for terminal_first in [false, true] {
        let owner = RuntimeOwner::new_assuming_initialized().unwrap();
        let mut events = vec![
            disconnected_event(Some(99), 1),
            disconnected_event(None, 99),
            command_completed(99, None),
        ];
        let matching_domain = disconnected_event(Some(2), 1);
        let matching_terminal = command_completed(2, None);
        if terminal_first {
            events.extend([matching_terminal, matching_domain]);
        } else {
            events.extend([matching_domain, matching_terminal]);
        }
        let (backend, handle) = ScenarioBackend::scripted([
            connect_scenario(1, 1, 10),
            EventScenario::emit_before_return(disconnect_command(2, 1), events),
            connect_scenario(3, 2, 10),
        ]);
        owner
            .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
            .unwrap();
        let host = tokio::runtime::Builder::new_multi_thread()
            .enable_time()
            .build()
            .unwrap();
        host.block_on(async {
            let connection = owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await
                .unwrap();
            assert_eq!(connection, ConnectionId { value: 1 });
            assert_eq!(
                owner.disconnect(connection, Duration::from_secs(2)).await,
                Ok(())
            );
            assert_eq!(
                owner
                    .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                    .await,
                Ok(ConnectionId { value: 2 })
            );
            owner.close().await.unwrap();
        });
        assert_eq!(handle.commands().len(), 3);
        assert_eq!(handle.dispose_count(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_or_failed_disconnect_preserves_active_connection_for_retry() {
    let error = BleEventError {
        category: BleErrorCategory::Connection,
        message: "disconnect failed".to_owned(),
        platform_details: None,
    };
    let rejection = CommandDispatchError::InvalidState {
        detail: "disconnect rejected without callbacks".to_owned(),
    };
    for (failure, expected) in [
        (
            EventScenario::emit_before_return(
                disconnect_command(2, 1),
                vec![command_completed(2, Some(error.clone()))],
            ),
            WaiterError::Operation(error),
        ),
        (
            EventScenario::reject(disconnect_command(2, 1), rejection.clone()),
            WaiterError::DispatchRejected(rejection),
        ),
    ] {
        let owner = RuntimeOwner::new_assuming_initialized().unwrap();
        let (backend, handle) = ScenarioBackend::scripted([
            connect_scenario(1, 1, 10),
            failure,
            EventScenario::emit_before_return(
                disconnect_command(3, 1),
                vec![disconnected_event(Some(3), 1), command_completed(3, None)],
            ),
            connect_scenario(4, 2, 10),
        ]);
        owner
            .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
            .unwrap();
        let bound = Duration::from_secs(2);
        let connection = owner.connect(10.into(), bound).await.unwrap();
        assert_eq!(owner.disconnect(connection, bound).await, Err(expected));
        assert_eq!(owner.disconnect(connection, bound).await, Ok(()));
        assert_eq!(owner.connect(10.into(), bound).await, Ok(2.into()));
        owner.close().await.unwrap();
        assert_eq!(handle.commands().len(), 4);
        assert_eq!(handle.dispose_count(), 1);
    }
}

#[test]
fn disconnect_pre_dispatch_callbacks_and_rejection_fail_closed() {
    let rejection = CommandDispatchError::InvalidState {
        detail: "disconnect rejected after callback".to_owned(),
    };
    for terminal_first in [false, true] {
        let owner = RuntimeOwner::new_assuming_initialized().unwrap();
        let domain = disconnected_event(Some(2), 1);
        let terminal = command_completed(2, None);
        let events = if terminal_first {
            vec![terminal, domain]
        } else {
            vec![domain, terminal]
        };
        let (backend, handle) = ScenarioBackend::scripted([
            connect_scenario(1, 1, 10),
            EventScenario::emit_before_reject(disconnect_command(2, 1), events, rejection.clone()),
        ]);
        owner
            .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
            .unwrap();
        let host = tokio::runtime::Builder::new_multi_thread()
            .enable_time()
            .build()
            .unwrap();
        host.block_on(async {
            let connection = owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await
                .unwrap();
            assert_eq!(
                owner.disconnect(connection, Duration::from_secs(2)).await,
                Err(WaiterError::TransportFault)
            );
            assert!(owner.faulted_for_test());
            owner.close().await.unwrap();
        });
        assert_eq!(handle.commands().len(), 2);
        assert_eq!(handle.dispose_count(), 1);
    }
}

#[test]
fn passive_disconnect_before_rejected_disconnect_retires_connection_for_reconnect() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let rejection = CommandDispatchError::InvalidState {
        detail: "disconnect rejected after passive loss".to_owned(),
    };
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        EventScenario::emit_before_reject(
            disconnect_command(2, 1),
            vec![disconnected_event(None, 1)],
            rejection.clone(),
        ),
        connect_scenario(3, 2, 10),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(
            owner.disconnect(connection, Duration::from_secs(2)).await,
            Err(WaiterError::DispatchRejected(rejection))
        );
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 2 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 3);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn disconnecting_pending_connect_retires_connect_waiter_and_allows_reconnect() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        EventScenario::accept(RecordedCommand::Connect(ConnectCommand {
            auto_connect: false,
            command_id: CommandId { value: 1 },
            connection_id: ConnectionId { value: 1 },
            peripheral_id: PeripheralId { value: 10 },
        })),
        EventScenario::accept(disconnect_command(2, 1)),
        connect_scenario(3, 2, 10),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        {
            let connect = owner.connect(PeripheralId { value: 10 }, Duration::from_secs(2));
            tokio::pin!(connect);
            wait_for_dispatch(&handle, 1, &mut connect).await;
            {
                let disconnect =
                    owner.disconnect(ConnectionId { value: 1 }, Duration::from_secs(2));
                tokio::pin!(disconnect);
                wait_for_dispatch(&handle, 2, &mut disconnect).await;
                assert_eq!(
                    handle.emit(disconnected_event(Some(2), 1)),
                    EventIngressStatus::Delivered
                );
                assert_eq!(
                    handle.emit(command_completed(2, None)),
                    EventIngressStatus::Delivered
                );
                assert_eq!(disconnect.as_mut().await, Ok(()));
            }
            // This retires the waiter only; the test makes no native cancellation claim.
            assert_eq!(connect.as_mut().await, Err(WaiterError::Disconnected));
        }
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 2 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 3);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn passive_disconnect_before_rejected_read_gatt_rssi_or_write_preserves_rejection() {
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    for kind in ["gatt", "read", "rssi", "write"] {
        let rejection = CommandDispatchError::InvalidState {
            detail: format!("{kind} rejected after passive disconnect"),
        };
        let (scenarios, expected_connection, expected_commands) = match kind {
            "gatt" => (
                vec![
                    connect_scenario(1, 1, 10),
                    EventScenario::emit_before_reject(
                        RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                            command_id: CommandId { value: 2 },
                            connection_id: ConnectionId { value: 1 },
                            gatt_session_id: GattSessionId { value: 2 },
                        }),
                        vec![disconnected_event(None, 1)],
                        rejection.clone(),
                    ),
                    connect_scenario(3, 3, 10),
                ],
                ConnectionId { value: 3 },
                3,
            ),
            "read" => (
                vec![
                    connect_scenario(1, 1, 10),
                    read_discovery(2),
                    EventScenario::emit_before_reject(
                        read_command(3),
                        vec![disconnected_event(None, 1)],
                        rejection.clone(),
                    ),
                    connect_scenario(4, 3, 10),
                ],
                ConnectionId { value: 3 },
                4,
            ),
            "rssi" => (
                vec![
                    connect_scenario(1, 1, 10),
                    EventScenario::emit_before_reject(
                        rssi_command(2, 1),
                        vec![disconnected_event(None, 1)],
                        rejection.clone(),
                    ),
                    connect_scenario(3, 2, 10),
                ],
                ConnectionId { value: 2 },
                3,
            ),
            "write" => (
                vec![
                    connect_scenario(1, 1, 10),
                    read_discovery(2),
                    EventScenario::emit_before_reject(
                        write_command(3, &[1], WriteType::WithResponse),
                        vec![disconnected_event(None, 1)],
                        rejection.clone(),
                    ),
                    connect_scenario(4, 3, 10),
                ],
                ConnectionId { value: 3 },
                4,
            ),
            _ => unreachable!(),
        };
        let owner = RuntimeOwner::new_assuming_initialized().unwrap();
        let (backend, handle) = ScenarioBackend::scripted(scenarios);
        owner
            .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
            .unwrap();
        host.block_on(async {
            let connection = owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await
                .unwrap();
            let result = match kind {
                "gatt" => owner
                    .discover_gatt_session(connection, Duration::from_secs(2))
                    .await
                    .map(|_| ()),
                "read" => {
                    let session = owner
                        .discover_gatt_session(connection, Duration::from_secs(2))
                        .await
                        .unwrap();
                    owner
                        .read_characteristic(
                            connection,
                            session,
                            GattCharacteristicId { value: 30 },
                            Duration::from_secs(2),
                        )
                        .await
                        .map(|_| ())
                }
                "rssi" => owner
                    .read_rssi(connection, Duration::from_secs(2))
                    .await
                    .map(|_| ()),
                "write" => {
                    let session = owner
                        .discover_gatt_session(connection, Duration::from_secs(2))
                        .await
                        .unwrap();
                    owner
                        .write_characteristic(
                            connection,
                            session,
                            GattCharacteristicId { value: 30 },
                            vec![1],
                            WriteType::WithResponse,
                            Duration::from_secs(2),
                        )
                        .await
                }
                _ => unreachable!(),
            };
            assert_eq!(
                result,
                Err(WaiterError::DispatchRejected(rejection.clone()))
            );
            assert!(!owner.faulted_for_test());
            assert_eq!(
                owner
                    .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                    .await,
                Ok(expected_connection)
            );
            owner.close().await.unwrap();
        });
        assert_eq!(handle.commands().len(), expected_commands);
        assert_eq!(handle.dispose_count(), 1);
    }
}

#[test]
fn cancelled_parked_reads_release_capacity_for_another_connection_before_dispatch_returns() {
    use crate::runtime::BeginRssi;
    use bleng_core::CancelOutcome;

    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        connect_scenario(2, 2, 20),
        EventScenario::emit_before_return(
            rssi_command(3, 1),
            vec![rssi_value(3, 1, -60), rssi_terminal(3)],
        ),
    ]);
    let entered = Arc::new(Notify::new());
    let (release_tx, release_rx) = mpsc::channel();
    let backend = BlockingDispatchBackend {
        inner: backend,
        blocked: BlockedDispatch::Rssi,
        entered: Arc::clone(&entered),
        release_rx: Arc::new(Mutex::new(release_rx)),
        finished: Arc::new(Notify::new()),
    };
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let bound = Duration::from_secs(2);
        let a = owner.connect(10.into(), bound).await.unwrap();
        let b = owner.connect(20.into(), bound).await.unwrap();
        let read = |connection| {
            owner.begin_operation(|submission| BeginRssi {
                submission,
                connection,
            })
        };
        let (_, _, first) = read(a).unwrap().into_parts();
        tokio::time::timeout(bound, entered.notified())
            .await
            .unwrap();
        let parked: Vec<_> = (0..64).map(|_| read(a).unwrap().into_parts()).collect();
        // This FIFO barrier ensures every sibling is parked before local cancellation.
        let resume = owner.hold_actor_for_test().await;
        assert!(matches!(read(b), Err(WaiterError::SubmissionQueueFull)));
        for (id, control, slot) in parked {
            assert_eq!(control.cancel(id).await, Ok(CancelOutcome::Requested));
            assert_eq!(slot.wait(bound).await, Err(WaiterError::Cancelled));
        }
        resume.notify_one();
        let resume = owner.hold_actor_for_test().await;
        // B can use every recovered permit. Its own cancelled entries are still queued.
        for _ in 0..64 {
            let peer = read(b).unwrap();
            let (id, control, _) = peer.into_parts();
            assert_eq!(control.cancel(id).await, Ok(CancelOutcome::Requested));
        }
        assert!(matches!(read(b), Err(WaiterError::SubmissionQueueFull)));
        resume.notify_one();
        release_tx.send(()).unwrap();
        assert_eq!(first.wait(bound).await, Ok(-60));
        owner.close().await.unwrap();
        assert_eq!(handle.commands().len(), 3);
    });
}

#[test]
fn disconnect_parks_behind_sibling_rssi_dispatch_then_dispatches_in_order() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        EventScenario::accept(rssi_command(2, 1)),
        EventScenario::emit_before_return(
            disconnect_command(3, 1),
            vec![disconnected_event(Some(3), 1), command_completed(3, None)],
        ),
    ]);
    let entered = Arc::new(Notify::new());
    let finished = Arc::new(Notify::new());
    let (release_tx, release_rx) = mpsc::channel();
    let backend = BlockingDispatchBackend {
        inner: backend,
        blocked: BlockedDispatch::Rssi,
        entered: Arc::clone(&entered),
        release_rx: Arc::new(Mutex::new(release_rx)),
        finished: Arc::clone(&finished),
    };
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        let pending = owner.read_rssi(connection, Duration::from_secs(2));
        tokio::pin!(pending);
        tokio::select! {
            result = &mut pending => panic!("RSSI unexpectedly completed: {result:?}"),
            _ = entered.notified() => {}
        }
        // The disconnect is not refused: it waits for the RSSI dispatch to answer.
        let disconnect = owner.disconnect(connection, Duration::from_secs(2));
        tokio::pin!(disconnect);
        owner
            .assert_pending(disconnect.as_mut(), "disconnect settled while parked")
            .await;
        assert!(
            !handle
                .commands()
                .iter()
                .any(|command| matches!(command, RecordedCommand::Disconnect(_))),
            "a parked submission must not reach the backend before its sibling's dispatch answers"
        );
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), finished.notified())
            .await
            .unwrap();
        assert_eq!(disconnect.await, Ok(()));
        // The link ended, so the accepted RSSI fails with the disconnect.
        assert_eq!(pending.await, Err(WaiterError::Disconnected));
        let commands = handle.commands();
        assert!(matches!(commands[1], RecordedCommand::ReadRssi(_)));
        assert!(matches!(commands[2], RecordedCommand::Disconnect(_)));
        owner.close().await.unwrap();
    });
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn discover_gatt_parks_behind_sibling_rssi_dispatch_then_dispatches_in_order() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        EventScenario::emit_before_return(
            rssi_command(2, 1),
            vec![rssi_value(2, 1, -40), rssi_terminal(2)],
        ),
        read_discovery(3),
    ]);
    let entered = Arc::new(Notify::new());
    let finished = Arc::new(Notify::new());
    let (release_tx, release_rx) = mpsc::channel();
    let backend = BlockingDispatchBackend {
        inner: backend,
        blocked: BlockedDispatch::Rssi,
        entered: Arc::clone(&entered),
        release_rx: Arc::new(Mutex::new(release_rx)),
        finished: Arc::clone(&finished),
    };
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        let pending = owner.read_rssi(connection, Duration::from_secs(2));
        tokio::pin!(pending);
        tokio::select! {
            result = &mut pending => panic!("RSSI unexpectedly completed: {result:?}"),
            _ = entered.notified() => {}
        }
        // GATT discovery must park behind the unanswered RSSI dispatch rather than jumping ahead.
        let discovery = owner.discover_gatt_session(connection, Duration::from_secs(2));
        tokio::pin!(discovery);
        owner
            .assert_pending(discovery.as_mut(), "discover_gatt settled while parked")
            .await;
        assert!(
            !handle
                .commands()
                .iter()
                .any(|command| matches!(command, RecordedCommand::DiscoverGatt(_))),
            "a parked GATT discovery must not reach the backend before its sibling's dispatch answers"
        );
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), finished.notified())
            .await
            .unwrap();
        assert_eq!(pending.await, Ok(-40));
        assert_eq!(discovery.await, Ok(GattSessionId { value: 2 }));
        let commands = handle.commands();
        assert!(matches!(commands[1], RecordedCommand::ReadRssi(_)));
        assert!(matches!(commands[2], RecordedCommand::DiscoverGatt(_)));
        owner.close().await.unwrap();
    });
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn read_characteristic_parks_behind_sibling_rssi_dispatch_then_dispatches_in_order() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        read_discovery(2),
        EventScenario::emit_before_return(
            rssi_command(3, 1),
            vec![rssi_value(3, 1, -40), rssi_terminal(3)],
        ),
        EventScenario::emit_before_return(
            read_command(4),
            vec![read_value(4, &[0x01]), read_terminal(4, None)],
        ),
    ]);
    let entered = Arc::new(Notify::new());
    let finished = Arc::new(Notify::new());
    let (release_tx, release_rx) = mpsc::channel();
    let backend = BlockingDispatchBackend {
        inner: backend,
        blocked: BlockedDispatch::Rssi,
        entered: Arc::clone(&entered),
        release_rx: Arc::new(Mutex::new(release_rx)),
        finished: Arc::clone(&finished),
    };
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        let session = owner
            .discover_gatt_session(connection, Duration::from_secs(2))
            .await
            .unwrap();
        let pending = owner.read_rssi(connection, Duration::from_secs(2));
        tokio::pin!(pending);
        tokio::select! {
            result = &mut pending => panic!("RSSI unexpectedly completed: {result:?}"),
            _ = entered.notified() => {}
        }
        // A pipelined read is ordered behind the RSSI dispatch instead of being refused.
        let read = owner.read_characteristic(
            connection,
            session,
            GattCharacteristicId { value: 30 },
            Duration::from_secs(2),
        );
        tokio::pin!(read);
        owner
            .assert_pending(read.as_mut(), "read settled while parked")
            .await;
        assert!(
            !handle
                .commands()
                .iter()
                .any(|command| matches!(command, RecordedCommand::ReadCharacteristic(_)))
        );
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), finished.notified())
            .await
            .unwrap();
        assert_eq!(pending.await, Ok(-40));
        assert_eq!(read.await, Ok(vec![0x01]));
        assert_eq!(handle.commands().len(), 4);
        owner.close().await.unwrap();
    });
    assert_eq!(handle.dispose_count(), 1);
}
#[test]
fn wrong_command_passive_disconnect_before_rejected_read_keeps_connection_active() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let rejection = CommandDispatchError::InvalidState {
        detail: "read rejected after wrong disconnect callback".to_owned(),
    };
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        read_discovery(2),
        EventScenario::emit_before_reject(
            read_command(3),
            vec![disconnected_event(Some(99), 1)],
            rejection.clone(),
        ),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        let session = owner
            .discover_gatt_session(connection, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(
            owner
                .read_characteristic(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    Duration::from_secs(2),
                )
                .await,
            Err(WaiterError::DispatchRejected(rejection))
        );
        assert!(!owner.faulted_for_test());
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_millis(20))
                .await,
            Err(WaiterError::PeripheralBusy)
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 3);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn disconnect_timeout_holds_connection_until_late_domain_and_terminal() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        EventScenario::accept(disconnect_command(2, 1)),
        connect_scenario(5, 2, 10),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(
            owner
                .disconnect(connection, Duration::from_millis(20))
                .await,
            Err(WaiterError::Timeout)
        );
        assert_eq!(
            owner.connect(10.into(), Duration::from_secs(2)).await,
            Err(WaiterError::PeripheralBusy)
        );
        assert_eq!(
            handle.emit(command_completed(2, None)),
            EventIngressStatus::Delivered
        );
        owner.wait_for_event(command_completed(2, None)).await;
        assert_eq!(
            owner.connect(10.into(), Duration::from_secs(2)).await,
            Err(WaiterError::PeripheralBusy)
        );
        assert_eq!(
            handle.emit(disconnected_event(Some(2), 1)),
            EventIngressStatus::Delivered
        );
        owner.wait_for_event(disconnected_event(Some(2), 1)).await;
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 2 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 3);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn passive_disconnect_racing_accepted_disconnect_waits_for_terminal_and_retires_other_waiters() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        EventScenario::accept(rssi_command(2, 1)),
        EventScenario::accept(disconnect_command(3, 1)),
        connect_scenario(4, 2, 10),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        {
            let read = owner.read_rssi(connection, Duration::from_secs(2));
            tokio::pin!(read);
            wait_for_dispatch(&handle, 2, &mut read).await;
            let disconnect = owner.disconnect(connection, Duration::from_secs(2));
            tokio::pin!(disconnect);
            wait_for_dispatch(&handle, 3, &mut disconnect).await;
            assert_eq!(
                handle.emit(disconnected_event(None, 1)),
                EventIngressStatus::Delivered
            );
            assert_eq!(read.await, Err(WaiterError::Disconnected));
            owner
                .assert_pending(
                    disconnect.as_mut(),
                    "disconnect completed without its terminal",
                )
                .await;
            assert_eq!(
                handle.emit(command_completed(3, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(disconnect.await, Ok(()));
        }
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 2 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 4);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn disconnect_wrong_command_or_connection_cannot_finish_waiter() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        EventScenario::accept(disconnect_command(2, 1)),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        {
            let disconnect = owner.disconnect(connection, Duration::from_secs(2));
            tokio::pin!(disconnect);
            wait_for_dispatch(&handle, 2, &mut disconnect).await;
            for foreign in [
                command_completed(99, None),
                disconnected_event(Some(99), 1),
                disconnected_event(None, 99),
            ] {
                assert_eq!(handle.emit(foreign), EventIngressStatus::Delivered);
            }
            owner
                .assert_pending(disconnect.as_mut(), "wrong callbacks completed disconnect")
                .await;
            assert_eq!(
                handle.emit(disconnected_event(Some(2), 1)),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(command_completed(2, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(disconnect.await, Ok(()));
        }
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 2);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn connect_keeps_peripheral_lifecycles_independent_and_retires_passive_disconnect() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        connect_scenario(3, 2, 20),
        connect_scenario(4, 3, 10),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 1 })
        );
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Err(WaiterError::PeripheralBusy)
        );
        assert_eq!(
            owner
                .connect(PeripheralId { value: 20 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 2 })
        );
        assert_eq!(
            handle.emit(disconnected_event(None, 1)),
            EventIngressStatus::Delivered
        );
        owner.wait_for_event(disconnected_event(None, 1)).await;
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 3 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 3);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn connect_failure_releases_peripheral_and_timeout_keeps_native_reservation() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let error = BleEventError {
        category: BleErrorCategory::Connection,
        message: "connection failed".to_owned(),
        platform_details: None,
    };
    let (backend, handle) = ScenarioBackend::scripted([
        EventScenario::emit_before_return(
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: CommandId { value: 1 },
                connection_id: ConnectionId { value: 1 },
                peripheral_id: PeripheralId { value: 10 },
            }),
            vec![
                BleEvent::ConnectionStateChanged {
                    command_id: Some(CommandId { value: 1 }),
                    connection_id: ConnectionId { value: 1 },
                    result: ConnectionStateResult::Err {
                        error: error.clone(),
                    },
                },
                BleEvent::CommandCompleted {
                    command_id: CommandId { value: 1 },
                    error: Some(error.clone()),
                },
            ],
        ),
        connect_scenario(2, 2, 10),
        EventScenario::accept(RecordedCommand::Connect(ConnectCommand {
            auto_connect: false,
            command_id: CommandId { value: 3 },
            connection_id: ConnectionId { value: 3 },
            peripheral_id: PeripheralId { value: 20 },
        })),
        connect_scenario(5, 4, 20),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Err(WaiterError::Operation(error))
        );
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 2 })
        );
        assert_eq!(
            owner
                .connect(PeripheralId { value: 20 }, Duration::from_millis(20))
                .await,
            Err(WaiterError::Timeout)
        );
        assert_eq!(
            owner
                .connect(PeripheralId { value: 20 }, Duration::from_secs(2))
                .await,
            Err(WaiterError::PeripheralBusy)
        );
        assert_eq!(
            handle.emit(disconnected_event(None, 3)),
            EventIngressStatus::Delivered
        );
        owner.wait_for_event(disconnected_event(None, 3)).await;
        assert_eq!(
            owner
                .connect(PeripheralId { value: 20 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 4 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 4);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn connect_dispatch_rejection_with_callback_fails_closed() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let rejection = CommandDispatchError::InvalidState {
        detail: "connect rejected".to_owned(),
    };
    let (backend, handle) = ScenarioBackend::scripted([
        EventScenario::emit_before_reject(
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: CommandId { value: 1 },
                connection_id: ConnectionId { value: 1 },
                peripheral_id: PeripheralId { value: 10 },
            }),
            vec![connected_event(1, 1)],
            rejection.clone(),
        ),
        connect_scenario(2, 2, 10),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Err(WaiterError::TransportFault)
        );
        assert!(owner.faulted_for_test());
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 1);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn cancelling_begin_connect_before_actor_handles_it_never_dispatches() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        HoldActor {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
        }
        .send_to(&owner.actor);
        entered.notified().await;
        let pending = owner
            .begin_operation(|submission| crate::runtime::BeginConnect {
                submission,
                peripheral_id: PeripheralId { value: 10 },
                auto_connect: false,
            })
            .unwrap();
        let (id, control, slot) = pending.into_parts();
        assert_eq!(
            control.cancel(id).await,
            Ok(bleng_core::CancelOutcome::Requested)
        );
        assert_eq!(
            slot.wait(Duration::from_secs(1)).await,
            Err(WaiterError::Cancelled)
        );
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), owner.close())
            .await
            .unwrap()
            .unwrap();
    });
    assert_eq!(handle.commands().len(), 0);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn explicit_disconnect_completes_after_passive_error_and_allows_reconnect() {
    for terminal_first in [false, true] {
        let owner = RuntimeOwner::new_assuming_initialized().unwrap();
        let passive_error = BleEventError {
            category: BleErrorCategory::Connection,
            message: "peer disappeared during explicit disconnect".to_owned(),
            platform_details: None,
        };
        let domain = passive_disconnect_error_event(1, passive_error);
        let terminal = command_completed(2, None);
        let events = if terminal_first {
            vec![terminal, domain]
        } else {
            vec![domain, terminal]
        };
        let (backend, handle) = ScenarioBackend::scripted([
            connect_scenario(1, 1, 10),
            EventScenario::emit_before_return(disconnect_command(2, 1), events),
            connect_scenario(3, 2, 10),
        ]);
        owner
            .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
            .unwrap();
        let host = tokio::runtime::Builder::new_multi_thread()
            .enable_time()
            .build()
            .unwrap();
        host.block_on(async {
            let connection = owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await
                .unwrap();
            assert_eq!(
                owner.disconnect(connection, Duration::from_secs(2)).await,
                Ok(())
            );
            assert_eq!(
                owner
                    .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                    .await,
                Ok(ConnectionId { value: 2 })
            );
            owner.close().await.unwrap();
        });
        assert_eq!(handle.commands().len(), 3);
        assert_eq!(handle.dispose_count(), 1);
    }
}

#[test]
fn remove_bond_survives_disconnect_and_retires_connection_on_bond_none() {
    use crate::runtime::{BeginBond, BondAction};
    use bleng_core::{BondState, RemoveBondCommand};

    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        EventScenario::accept(RecordedCommand::RemoveBond(RemoveBondCommand {
            command_id: CommandId { value: 2 },
            connection_id: ConnectionId { value: 1 },
        })),
        connect_scenario(3, 2, 10),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        {
            let remove = owner.run_operation(Duration::from_secs(2), |submission| BeginBond {
                submission,
                connection,
                action: BondAction::Remove,
            });
            tokio::pin!(remove);
            wait_for_dispatch(&handle, 2, &mut remove).await;
            // Android's removeBond() disconnects the ACL link (HCI status 22) *before*
            // broadcasting BOND_NONE; the bond-removal waiter must stay pending.
            assert_eq!(
                handle.emit(disconnected_event(None, 1)),
                EventIngressStatus::Delivered
            );
            owner.wait_for_event(disconnected_event(None, 1)).await;
            owner
                .assert_pending(
                    remove.as_mut(),
                    "remove_bond failed on expected ACL disconnect",
                )
                .await;
            assert_eq!(
                handle.emit(BleEvent::BondStateChanged {
                    command_id: Some(CommandId { value: 2 }),
                    connection_id: connection,
                    state: BondState::None,
                }),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(command_completed(2, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(remove.as_mut().await, Ok(BondState::None));
        }
        // After RemoveBond settles, the disconnected reservation must be retired cleanly
        // so the same peripheral can connect again immediately.
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 2 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 3);
    assert_eq!(handle.dispose_count(), 1);
}
