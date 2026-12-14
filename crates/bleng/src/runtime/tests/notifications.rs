use super::support::{
    Arc, BackendGate, BleErrorCategory, BleEvent, BleEventError, BlockedDispatch,
    BlockingDispatchBackend, BluetoothUuid, CommandDispatchError, CommandId, ConnectionId,
    ConnectionState, ConnectionStateResult, DiscoverGattCommand, Duration, EventIngressStatus,
    EventReadError, EventScenario, GattCharacteristicId, GattSessionId, Mutex, NotificationAction,
    NotificationMode, NotificationModeRequest, NotificationState, Notify, PeripheralId,
    ReadCharacteristicCommand, RecordedCommand, RuntimeOwner, ScenarioBackend,
    SetNotificationsCommand, SubscriptionId, WaiterError, WriteType, connect_scenario,
    gatt_scenario, mpsc, notification_command, notification_discovery,
    notification_enabled_scenario, notification_state, notification_value, read_command,
    read_database, read_terminal, read_value, wait_for_dispatch, write_command, written,
};

#[test]
fn disable_active_subscription_parks_behind_other_characteristic_enable_dispatch() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let a = GattCharacteristicId { value: 31 };
    let mut database = read_database();
    let b_characteristic = &mut database.services[0].characteristics[0];
    b_characteristic.properties.notifiable = true;
    let mut a_characteristic = b_characteristic.clone();
    a_characteristic.id = a;
    a_characteristic.uuid = BluetoothUuid {
        value: "00002a38-0000-1000-8000-00805f9b34fb".to_owned(),
    };
    database.services[0].characteristics.push(a_characteristic);
    let enable_a = SetNotificationsCommand {
        command_id: CommandId { value: 4 },
        connection_id: ConnectionId { value: 1 },
        gatt_session_id: GattSessionId { value: 2 },
        subscription_id: SubscriptionId { value: 4 },
        characteristic_id: a,
        action: NotificationAction::Enable {
            mode: NotificationModeRequest::PlatformDefault,
        },
    };
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        EventScenario::emit_before_return(
            RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                command_id: CommandId { value: 2 },
                connection_id: ConnectionId { value: 1 },
                gatt_session_id: GattSessionId { value: 2 },
            }),
            vec![
                BleEvent::GattDiscovered {
                    command_id: CommandId { value: 2 },
                    database,
                },
                read_terminal(2, None),
            ],
        ),
        notification_enabled_scenario(3, 3),
        EventScenario::accept(RecordedCommand::SetNotifications(enable_a)),
        EventScenario::emit_before_return(
            notification_command(5, 3, NotificationAction::Disable),
            vec![
                notification_state(5, 3, NotificationState::Disabled),
                read_terminal(5, None),
            ],
        ),
    ]);
    let entered = Arc::new(Notify::new());
    let finished = Arc::new(Notify::new());
    let (release_tx, release_rx) = mpsc::channel();
    let backend = BlockingDispatchBackend {
        inner: backend,
        blocked: BlockedDispatch::NotificationEnable(a),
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
        let (b, _) = owner
            .enable_notifications(
                connection,
                session,
                GattCharacteristicId { value: 30 },
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            )
            .await
            .unwrap();
        assert_eq!(b, SubscriptionId { value: 3 });
        {
            let enabling_a = owner.enable_notifications(
                connection,
                session,
                a,
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            );
            tokio::pin!(enabling_a);
            tokio::select! {
                result = &mut enabling_a => panic!("enable A unexpectedly completed: {result:?}"),
                _ = entered.notified() => {}
            }
            // Disable B is ordered behind enable A's unanswered dispatch, not refused.
            let disabling_b =
                owner.disable_notifications(connection, session, b, Duration::from_secs(2));
            tokio::pin!(disabling_b);
            owner
                .assert_pending(disabling_b.as_mut(), "disable B settled while parked")
                .await;
            assert_eq!(
                handle.commands().len(),
                3,
                "parked disable B must not dispatch yet"
            );
            release_tx.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(2), finished.notified())
                .await
                .unwrap();
            assert_eq!(disabling_b.await, Ok(()));
            let mut enabled_a = notification_state(
                4,
                4,
                NotificationState::Enabled {
                    actual_mode: Some(NotificationMode::Notification),
                },
            );
            if let BleEvent::NotificationStateChanged {
                characteristic_id, ..
            } = &mut enabled_a
            {
                *characteristic_id = a;
            }
            assert_eq!(handle.emit(enabled_a), EventIngressStatus::Delivered);
            assert_eq!(
                handle.emit(read_terminal(4, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                enabling_a.await,
                Ok((
                    SubscriptionId { value: 4 },
                    Some(NotificationMode::Notification)
                ))
            );
        }
        assert_eq!(handle.commands().len(), 5);
        owner.close().await.unwrap();
    });
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn notification_enable_requires_state_and_terminal_and_value_does_not_complete_it() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        EventScenario::accept(notification_command(
            3,
            3,
            NotificationAction::Enable {
                mode: NotificationModeRequest::PlatformDefault,
            },
        )),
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
        {
            let pending = owner.enable_notifications(
                connection,
                session,
                GattCharacteristicId { value: 30 },
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            );
            tokio::pin!(pending);
            wait_for_dispatch(&handle, 3, &mut pending).await;
            assert_eq!(
                handle.emit(notification_value(3)),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(read_terminal(3, None)),
                EventIngressStatus::Delivered
            );
            owner.wait_for_event(read_terminal(3, None)).await;
            owner
                .assert_pending(
                    pending.as_mut(),
                    "a value and terminal do not complete enable without notification state",
                )
                .await;
            assert_eq!(
                handle.emit(notification_state(
                    3,
                    3,
                    NotificationState::Enabled {
                        actual_mode: Some(NotificationMode::Indication),
                    },
                )),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                pending.await,
                Ok((
                    SubscriptionId { value: 3 },
                    Some(NotificationMode::Indication),
                ))
            );
        }
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 3);
}

#[test]
fn notification_transition_excludes_reads_but_writes_can_queue_in_both_orders() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        EventScenario::accept(notification_command(
            3,
            3,
            NotificationAction::Enable {
                mode: NotificationModeRequest::RequireNotification,
            },
        )),
        EventScenario::accept(write_command(5, &[1], WriteType::WithResponse)),
        EventScenario::emit_before_return(
            notification_command(6, 3, NotificationAction::Disable),
            vec![
                notification_state(6, 3, NotificationState::Disabled),
                read_terminal(6, None),
            ],
        ),
        EventScenario::accept(read_command(7)),
        EventScenario::accept(write_command(9, &[2], WriteType::WithResponse)),
        EventScenario::accept(notification_command(
            10,
            4,
            NotificationAction::Enable {
                mode: NotificationModeRequest::PlatformDefault,
            },
        )),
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
        let characteristic = GattCharacteristicId { value: 30 };
        {
            let enabling = owner.enable_notifications(
                connection,
                session,
                characteristic,
                NotificationModeRequest::RequireNotification,
                Duration::from_secs(2),
            );
            tokio::pin!(enabling);
            wait_for_dispatch(&handle, 3, &mut enabling).await;
            assert_eq!(
                owner
                    .read_characteristic(
                        connection,
                        session,
                        characteristic,
                        Duration::from_secs(1)
                    )
                    .await,
                Err(WaiterError::OperationBusy)
            );
            let write = owner.write_characteristic(
                connection,
                session,
                characteristic,
                vec![1],
                WriteType::WithResponse,
                Duration::from_secs(2),
            );
            tokio::pin!(write);
            wait_for_dispatch(&handle, 4, &mut write).await;
            assert_eq!(
                handle.emit(notification_state(
                    3,
                    3,
                    NotificationState::Enabled {
                        actual_mode: Some(NotificationMode::Notification),
                    },
                )),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(read_terminal(3, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                enabling.await,
                Ok((
                    SubscriptionId { value: 3 },
                    Some(NotificationMode::Notification),
                ))
            );
            assert_eq!(handle.emit(written(5)), EventIngressStatus::Delivered);
            assert_eq!(
                handle.emit(read_terminal(5, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(write.await, Ok(()));
        }
        assert_eq!(
            owner
                .disable_notifications(
                    connection,
                    session,
                    SubscriptionId { value: 3 },
                    Duration::from_secs(2),
                )
                .await,
            Ok(())
        );

        {
            let reading = owner.read_characteristic(
                connection,
                session,
                characteristic,
                Duration::from_secs(2),
            );
            tokio::pin!(reading);
            wait_for_dispatch(&handle, 6, &mut reading).await;
            assert_eq!(
                owner
                    .enable_notifications(
                        connection,
                        session,
                        characteristic,
                        NotificationModeRequest::PlatformDefault,
                        Duration::from_secs(1),
                    )
                    .await,
                Err(WaiterError::OperationBusy)
            );
            assert_eq!(
                handle.emit(read_value(7, &[0x01])),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(read_terminal(7, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(reading.await, Ok(vec![0x01]));
        }

        {
            let writing = owner.write_characteristic(
                connection,
                session,
                characteristic,
                vec![2],
                WriteType::WithResponse,
                Duration::from_secs(2),
            );
            tokio::pin!(writing);
            wait_for_dispatch(&handle, 7, &mut writing).await;
            let enable = owner.enable_notifications(
                connection,
                session,
                characteristic,
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            );
            tokio::pin!(enable);
            wait_for_dispatch(&handle, 8, &mut enable).await;
            assert_eq!(handle.emit(written(9)), EventIngressStatus::Delivered);
            assert_eq!(
                handle.emit(read_terminal(9, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(writing.await, Ok(()));
            assert_eq!(
                handle.emit(notification_state(
                    10,
                    4,
                    NotificationState::Enabled {
                        actual_mode: Some(NotificationMode::Notification),
                    }
                )),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(read_terminal(10, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(enable.await.unwrap().0.value, 4);
        }
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 8);
}

#[test]
fn notification_disable_failure_releases_transition_for_retry() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let error = BleEventError {
        category: BleErrorCategory::Gatt,
        message: "disable failed".to_owned(),
        platform_details: None,
    };
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        notification_enabled_scenario(3, 3),
        EventScenario::emit_before_return(
            notification_command(4, 3, NotificationAction::Disable),
            vec![read_terminal(4, Some(error.clone()))],
        ),
        EventScenario::emit_before_return(
            notification_command(6, 3, NotificationAction::Disable),
            vec![
                notification_state(6, 3, NotificationState::Disabled),
                read_terminal(6, None),
            ],
        ),
        gatt_scenario(7, 1, 4),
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
                .enable_notifications(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    NotificationModeRequest::PlatformDefault,
                    Duration::from_secs(2),
                )
                .await,
            Ok((
                SubscriptionId { value: 3 },
                Some(NotificationMode::Notification),
            ))
        );
        assert_eq!(
            owner
                .disable_notifications(
                    connection,
                    session,
                    SubscriptionId { value: 3 },
                    Duration::from_secs(2),
                )
                .await,
            Err(WaiterError::Operation(error))
        );
        assert_eq!(
            owner
                .discover_gatt_session(connection, Duration::from_secs(1))
                .await,
            Err(WaiterError::GattBusy),
            "failed disable leaves the active subscription blocking rediscovery"
        );
        assert_eq!(
            handle.commands().len(),
            4,
            "busy rediscovery must not dispatch"
        );
        assert_eq!(
            owner
                .disable_notifications(
                    connection,
                    session,
                    SubscriptionId { value: 3 },
                    Duration::from_secs(2),
                )
                .await,
            Ok(())
        );
        assert_eq!(
            owner
                .discover_gatt_session(connection, Duration::from_secs(2))
                .await,
            Ok(GattSessionId { value: 4 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 6);
}

#[test]
fn notification_enable_timeout_keeps_native_slot_until_late_failure_then_retries() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let error = BleEventError {
        category: BleErrorCategory::Gatt,
        message: "late enable failed".to_owned(),
        platform_details: None,
    };
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        EventScenario::accept(notification_command(
            3,
            3,
            NotificationAction::Enable {
                mode: NotificationModeRequest::PlatformDefault,
            },
        )),
        notification_enabled_scenario(5, 4),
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
                .enable_notifications(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    NotificationModeRequest::PlatformDefault,
                    Duration::from_millis(20),
                )
                .await,
            Err(WaiterError::Timeout)
        );
        assert_eq!(
            owner
                .enable_notifications(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    NotificationModeRequest::PlatformDefault,
                    Duration::from_secs(1),
                )
                .await,
            Err(WaiterError::OperationBusy)
        );
        assert_eq!(
            handle.emit(read_terminal(3, Some(error))),
            EventIngressStatus::Delivered
        );
        assert_eq!(
            owner
                .enable_notifications(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    NotificationModeRequest::PlatformDefault,
                    Duration::from_secs(2),
                )
                .await,
            Ok((
                SubscriptionId { value: 4 },
                Some(NotificationMode::Notification),
            ))
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 4);
}

#[test]
fn notification_enable_is_completed_as_disconnected_and_connection_is_retired() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        EventScenario::accept(notification_command(
            3,
            3,
            NotificationAction::Enable {
                mode: NotificationModeRequest::PlatformDefault,
            },
        )),
        connect_scenario(5, 4, 10),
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
        {
            let enabling = owner.enable_notifications(
                connection,
                session,
                GattCharacteristicId { value: 30 },
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            );
            tokio::pin!(enabling);
            wait_for_dispatch(&handle, 3, &mut enabling).await;
            assert_eq!(
                handle.emit(BleEvent::ConnectionStateChanged {
                    command_id: None,
                    connection_id: connection,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                }),
                EventIngressStatus::Delivered
            );
            assert_eq!(enabling.await, Err(WaiterError::Disconnected));
        }
        assert_eq!(
            owner
                .enable_notifications(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    NotificationModeRequest::PlatformDefault,
                    Duration::from_secs(1),
                )
                .await,
            Err(WaiterError::ConnectionNotActive)
        );
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 4 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 4);
}

#[test]
fn notification_callbacks_before_rejected_enable_or_disable_fail_closed() {
    for disabling in [false, true] {
        let owner = RuntimeOwner::new_assuming_initialized().unwrap();
        let mut scenarios = vec![connect_scenario(1, 1, 10), notification_discovery(2)];
        if disabling {
            scenarios.push(notification_enabled_scenario(3, 3));
        }
        let command = if disabling { 4 } else { 3 };
        let action = if disabling {
            NotificationAction::Disable
        } else {
            NotificationAction::Enable {
                mode: NotificationModeRequest::PlatformDefault,
            }
        };
        let state = if disabling {
            NotificationState::Disabled
        } else {
            NotificationState::Enabled {
                actual_mode: Some(NotificationMode::Notification),
            }
        };
        scenarios.push(EventScenario::emit_before_reject(
            notification_command(command, 3, action),
            vec![notification_state(command, 3, state)],
            CommandDispatchError::InvalidState {
                detail: "notification transition rejected after callback".to_owned(),
            },
        ));
        let (backend, handle) = ScenarioBackend::scripted(scenarios);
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
            let result = if disabling {
                assert_eq!(
                    owner
                        .enable_notifications(
                            connection,
                            session,
                            GattCharacteristicId { value: 30 },
                            NotificationModeRequest::PlatformDefault,
                            Duration::from_secs(2),
                        )
                        .await,
                    Ok((
                        SubscriptionId { value: 3 },
                        Some(NotificationMode::Notification)
                    ))
                );
                owner
                    .disable_notifications(
                        connection,
                        session,
                        SubscriptionId { value: 3 },
                        Duration::from_secs(2),
                    )
                    .await
            } else {
                owner
                    .enable_notifications(
                        connection,
                        session,
                        GattCharacteristicId { value: 30 },
                        NotificationModeRequest::PlatformDefault,
                        Duration::from_secs(2),
                    )
                    .await
                    .map(|_| ())
            };
            assert_eq!(result, Err(WaiterError::TransportFault));
            assert!(owner.faulted_for_test());
            assert_eq!(
                owner.next_event(Duration::from_secs(2)).await,
                Err(EventReadError::Fault)
            );
            assert_eq!(
                owner
                    .discover_gatt_session(connection, Duration::from_secs(1))
                    .await,
                Err(WaiterError::TransportFault)
            );
            owner.close().await.unwrap();
        });
        assert_eq!(handle.commands().len(), if disabling { 4 } else { 3 });
        assert_eq!(handle.dispose_count(), 1);
    }
}

#[test]
fn notification_disconnect_before_rejected_enable_preserves_rejection_and_allows_reconnect() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let rejection = CommandDispatchError::InvalidState {
        detail: "enable rejected after passive disconnect".to_owned(),
    };
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        EventScenario::emit_before_reject(
            notification_command(
                3,
                3,
                NotificationAction::Enable {
                    mode: NotificationModeRequest::PlatformDefault,
                },
            ),
            vec![BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id: ConnectionId { value: 1 },
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
            }],
            rejection.clone(),
        ),
        connect_scenario(4, 4, 10),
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
                .enable_notifications(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    NotificationModeRequest::PlatformDefault,
                    Duration::from_secs(2),
                )
                .await,
            Err(WaiterError::DispatchRejected(rejection))
        );
        assert_eq!(
            owner
                .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
                .await,
            Ok(ConnectionId { value: 4 })
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 4);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn notification_require_indication_mismatch_faults_instead_of_succeeding() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        EventScenario::emit_before_return(
            notification_command(
                3,
                3,
                NotificationAction::Enable {
                    mode: NotificationModeRequest::RequireIndication,
                },
            ),
            vec![notification_state(
                3,
                3,
                NotificationState::Enabled {
                    actual_mode: Some(NotificationMode::Notification),
                },
            )],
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
                .enable_notifications(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    NotificationModeRequest::RequireIndication,
                    Duration::from_secs(2),
                )
                .await,
            Err(WaiterError::TransportFault)
        );
        assert!(owner.faulted_for_test());
        assert_eq!(
            owner.next_event(Duration::from_secs(2)).await,
            Err(EventReadError::Fault)
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 3);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn stale_notification_after_disable_cannot_revive_route_or_complete_read() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        notification_enabled_scenario(3, 3),
        EventScenario::emit_before_return(
            notification_command(4, 3, NotificationAction::Disable),
            vec![
                notification_state(4, 3, NotificationState::Disabled),
                read_terminal(4, None),
            ],
        ),
        EventScenario::accept(read_command(5)),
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
        let characteristic = GattCharacteristicId { value: 30 };
        let (subscription, _) = owner
            .enable_notifications(
                connection,
                session,
                characteristic,
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            )
            .await
            .unwrap();
        assert_eq!(
            owner
                .disable_notifications(connection, session, subscription, Duration::from_secs(2))
                .await,
            Ok(())
        );
        {
            let reading = owner.read_characteristic(
                connection,
                session,
                characteristic,
                Duration::from_secs(2),
            );
            tokio::pin!(reading);
            wait_for_dispatch(&handle, 5, &mut reading).await;
            assert_eq!(
                handle.emit(notification_value(3)),
                EventIngressStatus::Delivered
            );
            owner
                .assert_pending(
                    reading.as_mut(),
                    "stale notification must not complete a characteristic read",
                )
                .await;
            assert_eq!(
                handle.emit(read_value(5, &[0x44, 0x55])),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(read_terminal(5, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(reading.await, Ok(vec![0x44, 0x55]));
        }
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 5);
    assert_eq!(handle.dispose_count(), 1);
}

#[test]
fn notification_rediscovery_invalidates_old_subscription_and_gatt_session() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let mut database = read_database();
    database.gatt_session_id = GattSessionId { value: 4 };
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        notification_enabled_scenario(3, 3),
        EventScenario::emit_before_return(
            notification_command(5, 3, NotificationAction::Disable),
            vec![
                notification_state(5, 3, NotificationState::Disabled),
                read_terminal(5, None),
            ],
        ),
        EventScenario::emit_before_return(
            RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                command_id: CommandId { value: 6 },
                connection_id: ConnectionId { value: 1 },
                gatt_session_id: GattSessionId { value: 4 },
            }),
            vec![
                BleEvent::GattDiscovered {
                    command_id: CommandId { value: 6 },
                    database,
                },
                read_terminal(6, None),
            ],
        ),
        EventScenario::accept(RecordedCommand::ReadCharacteristic(
            ReadCharacteristicCommand {
                command_id: CommandId { value: 10 },
                connection_id: ConnectionId { value: 1 },
                gatt_session_id: GattSessionId { value: 4 },
                characteristic_id: GattCharacteristicId { value: 30 },
            },
        )),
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
        let (subscription, _) = owner
            .enable_notifications(
                connection,
                session,
                GattCharacteristicId { value: 30 },
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            )
            .await
            .unwrap();
        assert_eq!(
            owner
                .discover_gatt_session(connection, Duration::from_secs(1))
                .await,
            Err(WaiterError::GattBusy)
        );
        assert_eq!(
            handle.commands().len(),
            3,
            "active rediscovery must not dispatch"
        );
        owner
            .disable_notifications(connection, session, subscription, Duration::from_secs(2))
            .await
            .unwrap();
        let new_session = owner
            .discover_gatt_session(connection, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(new_session, GattSessionId { value: 4 });
        for invalid_session in [session, new_session] {
            assert_eq!(
                owner
                    .disable_notifications(
                        connection,
                        invalid_session,
                        subscription,
                        Duration::from_secs(1)
                    )
                    .await,
                Err(WaiterError::SubscriptionNotActive)
            );
        }
        assert_eq!(
            owner
                .read_characteristic(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    Duration::from_secs(1)
                )
                .await,
            Err(WaiterError::GattNotReady)
        );
        {
            let reading = owner.read_characteristic(
                connection,
                new_session,
                GattCharacteristicId { value: 30 },
                Duration::from_secs(2),
            );
            tokio::pin!(reading);
            wait_for_dispatch(&handle, 6, &mut reading).await;
            assert_eq!(
                handle.emit(notification_state(
                    3,
                    3,
                    NotificationState::Enabled {
                        actual_mode: Some(NotificationMode::Notification)
                    }
                )),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(notification_value(3)),
                EventIngressStatus::Delivered
            );
            owner
                .assert_pending(
                    reading.as_mut(),
                    "old-session notification state/value must not revive the route or complete a read",
                )
                .await;
            assert_eq!(
                handle.emit(BleEvent::CharacteristicRead {
                    command_id: CommandId { value: 10 },
                    connection_id: connection,
                    gatt_session_id: new_session,
                    characteristic_id: GattCharacteristicId { value: 30 },
                    value: vec![0x80, 0xff],
                }),
                EventIngressStatus::Delivered
            );
            assert_eq!(
                handle.emit(read_terminal(10, None)),
                EventIngressStatus::Delivered
            );
            assert_eq!(reading.await, Ok(vec![0x80, 0xff]));
        }
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 6);
}

#[test]
fn gatt_invalidation_retires_the_session_and_its_routes_so_rediscovery_can_proceed() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let mut database = read_database();
    database.gatt_session_id = GattSessionId { value: 4 };
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        notification_enabled_scenario(3, 3),
        EventScenario::emit_before_return(
            RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                command_id: CommandId { value: 7 },
                connection_id: ConnectionId { value: 1 },
                gatt_session_id: GattSessionId { value: 4 },
            }),
            vec![
                BleEvent::GattDiscovered {
                    command_id: CommandId { value: 7 },
                    database,
                },
                read_terminal(7, None),
            ],
        ),
    ]);
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let host = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    // Command ids are allocated per submission, refused ones included: discover 4, disable 5 and
    // read 6 are refused locally, so the rediscovery that reaches the backend is 7.
    host.block_on(async {
        let connection = owner
            .connect(PeripheralId { value: 10 }, Duration::from_secs(2))
            .await
            .unwrap();
        let session = owner
            .discover_gatt_session(connection, Duration::from_secs(2))
            .await
            .unwrap();
        let (subscription, _) = owner
            .enable_notifications(
                connection,
                session,
                GattCharacteristicId { value: 30 },
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            )
            .await
            .unwrap();
        // While the route is active, rediscovery is refused without dispatching.
        assert_eq!(
            owner
                .discover_gatt_session(connection, Duration::from_secs(1))
                .await,
            Err(WaiterError::GattBusy)
        );

        assert_eq!(
            handle.emit(BleEvent::GattInvalidated {
                connection_id: connection,
                gatt_session_id: session,
            }),
            EventIngressStatus::Delivered
        );

        // The dead session addresses nothing: no disable, no read, and no revived route.
        assert_eq!(
            owner
                .disable_notifications(connection, session, subscription, Duration::from_secs(1))
                .await,
            Err(WaiterError::SubscriptionNotActive)
        );
        assert_eq!(
            owner
                .read_characteristic(
                    connection,
                    session,
                    GattCharacteristicId { value: 30 },
                    Duration::from_secs(1)
                )
                .await,
            Err(WaiterError::GattNotReady)
        );
        // Without the invalidation the stale route would block rediscovery forever (the backend
        // has no subscription left to disable). Now a fresh discovery commits a new session.
        let new_session = owner
            .discover_gatt_session(connection, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(new_session, GattSessionId { value: 4 });
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 4);
}

#[test]
fn notification_rediscovery_waits_for_late_disable_without_blocking_other_devices() {
    for cancelled in [false, true] {
        for state_first in [false, true] {
            let owner = RuntimeOwner::new_assuming_initialized().unwrap();
            let (backend, handle) = ScenarioBackend::scripted([
                connect_scenario(1, 1, 10),
                notification_discovery(2),
                notification_enabled_scenario(3, 3),
                connect_scenario(4, 4, 20),
                gatt_scenario(5, 4, 5),
                EventScenario::accept(notification_command(6, 3, NotificationAction::Disable)),
                gatt_scenario(8, 4, 6),
                gatt_scenario(10, 1, 7),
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
                let (subscription, _) = owner
                    .enable_notifications(
                        connection,
                        session,
                        GattCharacteristicId { value: 30 },
                        NotificationModeRequest::PlatformDefault,
                        Duration::from_secs(2),
                    )
                    .await
                    .unwrap();
                let other_connection = owner
                    .connect(PeripheralId { value: 20 }, Duration::from_secs(2))
                    .await
                    .unwrap();
                assert_eq!(
                    owner
                        .discover_gatt_session(other_connection, Duration::from_secs(2))
                        .await,
                    Ok(GattSessionId { value: 5 }),
                    "an active subscription on another device must not block discovery"
                );
                if cancelled {
                    let mut disabling = Box::pin(owner.disable_notifications(
                        connection,
                        session,
                        subscription,
                        Duration::from_secs(2),
                    ));
                    wait_for_dispatch(&handle, 6, &mut disabling).await;
                    drop(disabling);
                } else {
                    assert_eq!(
                        owner
                            .disable_notifications(
                                connection,
                                session,
                                subscription,
                                Duration::from_millis(100),
                            )
                            .await,
                        Err(WaiterError::Timeout)
                    );
                }
                assert_eq!(
                    owner
                        .discover_gatt_session(connection, Duration::from_secs(1))
                        .await,
                    Err(WaiterError::GattBusy),
                    "abandoning a disable waiter must not release the native transition"
                );
                assert_eq!(
                    handle.commands().len(),
                    6,
                    "busy rediscovery must not dispatch"
                );
                assert_eq!(
                    owner
                        .discover_gatt_session(other_connection, Duration::from_secs(2))
                        .await,
                    Ok(GattSessionId { value: 6 }),
                    "a pending disable on another device must not block rediscovery"
                );
                let state = notification_state(6, 3, NotificationState::Disabled);
                let terminal = read_terminal(6, None);
                let (first, second) = if state_first {
                    (state, terminal)
                } else {
                    (terminal, state)
                };
                assert_eq!(handle.emit(first.clone()), EventIngressStatus::Delivered);
                owner.wait_for_event(first).await;
                assert_eq!(
                    owner
                        .discover_gatt_session(connection, Duration::from_secs(1))
                        .await,
                    Err(WaiterError::GattBusy),
                    "both late disable state and terminal are required before rediscovery"
                );
                assert_eq!(
                    handle.commands().len(),
                    7,
                    "partial disable must not dispatch discovery"
                );
                assert_eq!(handle.emit(second.clone()), EventIngressStatus::Delivered);
                owner.wait_for_event(second).await;
                assert_eq!(
                    owner
                        .discover_gatt_session(connection, Duration::from_secs(2))
                        .await,
                    Ok(GattSessionId { value: 7 }),
                    "late completed disable must permit rediscovery even without its waiter"
                );
                owner.close().await.unwrap();
            });
            assert_eq!(handle.commands().len(), 8);
            assert_eq!(handle.dispose_count(), 1);
        }
    }
}

#[tokio::test]
async fn independent_snapshot_read_does_not_consume_an_interleaved_notification() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted_with_capabilities(
        bleng_core::BackendCapabilities {
            value_callbacks: bleng_core::ValueCallbackMode::IndependentSnapshots,
            ..bleng_core::BackendCapabilities::new(bleng_core::Platform::Test)
        },
        [
            connect_scenario(1, 1, 10),
            notification_discovery(2),
            notification_enabled_scenario(3, 3),
            EventScenario::emit_before_return(
                read_command(4),
                vec![
                    notification_value(3),
                    read_value(4, &[0x12]),
                    read_terminal(4, None),
                ],
            ),
        ],
    );
    owner
        .attach_gate(BackendGate::new(Arc::new(backend), owner.event_sink()).unwrap())
        .unwrap();
    let timeout = Duration::from_secs(2);
    let connection = owner.connect(10.into(), timeout).await.unwrap();
    let session = owner
        .discover_gatt_session(connection, timeout)
        .await
        .unwrap();
    owner
        .enable_notifications(
            connection,
            session,
            30.into(),
            NotificationModeRequest::PlatformDefault,
            timeout,
        )
        .await
        .unwrap();
    let value = owner
        .read_characteristic(connection, session, 30.into(), timeout)
        .await
        .unwrap();
    assert_eq!(value, [0x12]);
    owner.wait_for_event(notification_value(3)).await;
    assert_eq!(handle.commands().len(), 4);
    owner.close().await.unwrap();
}

#[test]
fn notification_active_route_blocks_read_but_allows_both_write_modes() {
    let owner = RuntimeOwner::new_assuming_initialized().unwrap();
    let (backend, handle) = ScenarioBackend::scripted([
        connect_scenario(1, 1, 10),
        notification_discovery(2),
        notification_enabled_scenario(3, 3),
        EventScenario::emit_before_return(
            write_command(5, &[0x10], WriteType::WithResponse),
            vec![written(5), read_terminal(5, None)],
        ),
        EventScenario::emit_before_return(
            write_command(7, &[0x20], WriteType::WithoutResponse),
            vec![read_terminal(7, None), written(7)],
        ),
        EventScenario::emit_before_return(
            notification_command(9, 3, NotificationAction::Disable),
            vec![
                notification_state(9, 3, NotificationState::Disabled),
                read_terminal(9, None),
            ],
        ),
        EventScenario::emit_before_return(
            read_command(10),
            vec![read_value(10, &[0x30]), read_terminal(10, None)],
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
        let characteristic = GattCharacteristicId { value: 30 };
        let (subscription, _) = owner
            .enable_notifications(
                connection,
                session,
                characteristic,
                NotificationModeRequest::PlatformDefault,
                Duration::from_secs(2),
            )
            .await
            .unwrap();
        for (write_type, value) in [
            (WriteType::WithResponse, 0x10),
            (WriteType::WithoutResponse, 0x20),
        ] {
            assert_eq!(
                owner
                    .read_characteristic(
                        connection,
                        session,
                        characteristic,
                        Duration::from_secs(1)
                    )
                    .await,
                Err(WaiterError::OperationBusy)
            );
            assert_eq!(
                owner
                    .write_characteristic(
                        connection,
                        session,
                        characteristic,
                        vec![value],
                        write_type,
                        Duration::from_secs(2)
                    )
                    .await,
                Ok(())
            );
        }
        assert_eq!(
            owner
                .read_characteristic(connection, session, characteristic, Duration::from_secs(1))
                .await,
            Err(WaiterError::OperationBusy)
        );
        assert_eq!(
            owner
                .disable_notifications(connection, session, subscription, Duration::from_secs(2))
                .await,
            Ok(())
        );
        assert_eq!(
            owner
                .read_characteristic(connection, session, characteristic, Duration::from_secs(2))
                .await,
            Ok(vec![0x30])
        );
        owner.close().await.unwrap();
    });
    assert_eq!(handle.commands().len(), 7);
}

#[test]
fn notification_disable_timeout_retains_transition_until_late_state_and_terminal() {
    for state_first in [false, true] {
        let owner = RuntimeOwner::new_assuming_initialized().unwrap();
        let (backend, handle) = ScenarioBackend::scripted([
            connect_scenario(1, 1, 10),
            notification_discovery(2),
            notification_enabled_scenario(3, 3),
            EventScenario::accept(notification_command(4, 3, NotificationAction::Disable)),
            notification_enabled_scenario(9, 4),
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
            let characteristic = GattCharacteristicId { value: 30 };
            let (subscription, _) = owner
                .enable_notifications(
                    connection,
                    session,
                    characteristic,
                    NotificationModeRequest::PlatformDefault,
                    Duration::from_secs(2),
                )
                .await
                .unwrap();
            assert_eq!(
                owner
                    .disable_notifications(
                        connection,
                        session,
                        subscription,
                        Duration::from_millis(100)
                    )
                    .await,
                Err(WaiterError::Timeout)
            );
            assert_eq!(
                owner
                    .disable_notifications(
                        connection,
                        session,
                        subscription,
                        Duration::from_secs(1)
                    )
                    .await,
                Err(WaiterError::OperationBusy)
            );
            let state = notification_state(4, 3, NotificationState::Disabled);
            let terminal = read_terminal(4, None);
            let (first, second) = if state_first {
                (state, terminal)
            } else {
                (terminal, state)
            };
            assert_eq!(handle.emit(first.clone()), EventIngressStatus::Delivered);
            owner.wait_for_event(first).await;
            assert_eq!(
                owner
                    .disable_notifications(
                        connection,
                        session,
                        subscription,
                        Duration::from_secs(1)
                    )
                    .await,
                Err(WaiterError::OperationBusy),
                "one late event cannot release the timed-out native transition"
            );
            assert_eq!(
                owner
                    .read_characteristic(
                        connection,
                        session,
                        characteristic,
                        Duration::from_secs(1)
                    )
                    .await,
                Err(WaiterError::OperationBusy),
                "a partial disable still owns the value callback"
            );
            assert_eq!(handle.emit(second.clone()), EventIngressStatus::Delivered);
            owner.wait_for_event(second).await;
            assert_eq!(
                owner
                    .disable_notifications(
                        connection,
                        session,
                        subscription,
                        Duration::from_secs(1)
                    )
                    .await,
                Err(WaiterError::SubscriptionNotActive)
            );
            assert_eq!(
                owner
                    .enable_notifications(
                        connection,
                        session,
                        characteristic,
                        NotificationModeRequest::PlatformDefault,
                        Duration::from_secs(2)
                    )
                    .await,
                Ok((
                    SubscriptionId { value: 4 },
                    Some(NotificationMode::Notification)
                ))
            );
            owner.close().await.unwrap();
        });
        assert_eq!(handle.commands().len(), 5);
        assert_eq!(handle.dispose_count(), 1);
    }
}
