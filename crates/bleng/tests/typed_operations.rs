use std::{fmt::Debug, future::Future, sync::Arc, time::Duration};

use bleng::{
    Bleng, BlengBusyReason, BlengContractFailure, BlengError, BlengNotReadyReason, BlengResource,
    BondOperation, CancelOutcome, ConnectOperation, DisableNotificationsOperation,
    DisconnectOperation, DiscoverGattOperation, EnableNotificationsOperation, InitializeOperation,
    MtuOperation, NotificationSubscription, PhyOperation, ReadOperation, ReadRssiOperation,
    SetConnectionPriorityOperation, StartScanOperation, StopScanOperation, WriteOperation,
};
use bleng_core::*;
use bleng_testkit::{
    CancellationPolicy, EventScenario, RecordedCommand, ScenarioBackend, ScenarioBackendHandle,
};

fn caller() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
}

fn snapshot() -> AdapterSnapshot {
    AdapterSnapshot {
        state: AdapterState::PoweredOn,
        scan_authorization: AuthorizationState::Authorized,
        connection_authorization: AuthorizationState::Authorized,
        name: Some("typed consumer".into()),
    }
}

fn terminal(command: u64) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: command.into(),
        error: None,
    }
}

fn initialized() -> BleEvent {
    BleEvent::AdapterSnapshotChanged {
        command_id: Some(1.into()),
        snapshot: snapshot(),
    }
}

fn initialize_command() -> RecordedCommand {
    RecordedCommand::Initialize(InitializeCommand {
        command_id: 1.into(),
    })
}

fn database() -> GattDatabase {
    GattDatabase {
        connection_id: 2.into(),
        gatt_session_id: 3.into(),
        services: vec![GattService {
            id: 20.into(),
            uuid: BluetoothUuid::canonicalize("180d").unwrap(),
            primary: true,
            characteristics: vec![GattCharacteristic {
                id: 30.into(),
                uuid: BluetoothUuid::canonicalize("2a37").unwrap(),
                properties: CharacteristicProperties {
                    readable: true,
                    writable_with_response: true,
                    writable_without_response: true,
                    notifiable: true,
                    indicatable: true,
                },
                descriptors: vec![],
            }],
        }],
    }
}

async fn accepted(handle: &ScenarioBackendHandle, count: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while handle.commands().len() < count {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("native dispatch did not arrive");
}

fn emit(handle: &ScenarioBackendHandle, event: BleEvent) {
    assert_eq!(handle.emit(event), EventIngressStatus::Delivered);
}

// Every typed result must await both pieces of evidence, not merely submission or
// synchronous native acceptance. Alternate event order across the full flow.
async fn complete<T: Debug>(
    handle: &ScenarioBackendHandle,
    count: usize,
    command_id: CommandId,
    wait: impl Future<Output = Result<T, BlengError>>,
    first: BleEvent,
    second: BleEvent,
) -> T {
    accepted(handle, count).await;
    assert_eq!(first.command_id(), Some(command_id));
    assert_eq!(second.command_id(), Some(command_id));
    tokio::pin!(wait);
    assert!(
        tokio::time::timeout(Duration::from_millis(5), &mut wait)
            .await
            .is_err()
    );
    emit(handle, first);
    assert!(
        tokio::time::timeout(Duration::from_millis(5), &mut wait)
            .await
            .is_err(),
        "partial evidence must not complete an operation"
    );
    emit(handle, second);
    tokio::time::timeout(Duration::from_secs(2), wait)
        .await
        .unwrap()
        .unwrap()
}

#[test]
fn stateful_admission_errors_are_typed_completed_results_with_unique_identity() {
    caller().block_on(async {
        let (backend, handle) = ScenarioBackend::scripted([
            EventScenario::emit_before_return(
                initialize_command(),
                vec![initialized(), terminal(1)],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::StartScan(StartScanCommand {
                    command_id: 2.into(),
                    scan_session_id: 1.into(),
                    options: ScanOptions::default(),
                }),
                vec![
                    BleEvent::ScanStarted {
                        command_id: 2.into(),
                        scan_id: 1.into(),
                    },
                    terminal(2),
                ],
            ),
        ]);
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        bleng
            .begin_start_scan(ScanOptions::default())
            .unwrap()
            .wait(2000)
            .await
            .unwrap();
        let busy = bleng.begin_start_scan(ScanOptions::default()).unwrap();

        assert!(matches!(
            busy.wait(0).await,
            Err(BlengError::InvalidTimeout)
        ));
        assert!(matches!(
            busy.wait(2000).await,
            Err(BlengError::Busy {
                reason: BlengBusyReason::Scan
            })
        ));
        assert_eq!(busy.cancel().await.unwrap(), CancelOutcome::AlreadyTerminal);
        assert!(matches!(
            busy.wait(2000).await,
            Err(BlengError::OperationResultConsumed)
        ));
        let stale = bleng
            .begin_read_characteristic(99.into(), 98.into(), 97.into())
            .unwrap();

        assert!(matches!(
            stale.wait(2000).await,
            Err(BlengError::NotReady {
                reason: BlengNotReadyReason::ConnectionNotActive
            })
        ));
        assert_eq!(
            stale.cancel().await.unwrap(),
            CancelOutcome::AlreadyTerminal
        );
        assert_eq!(handle.commands().len(), 2);
        bleng.shutdown().await.unwrap();
        assert!(matches!(bleng.begin_initialize(), Err(BlengError::Closed)));
    });
}

#[test]
fn external_consumer_names_and_executes_all_eleven_typed_operations() {
    caller().block_on(async {
        let commands = vec![
            initialize_command(),
            RecordedCommand::StartScan(StartScanCommand {
                command_id: 2.into(),
                scan_session_id: 1.into(),
                options: ScanOptions::default(),
            }),
            RecordedCommand::StopScan(StopScanCommand {
                command_id: 3.into(),
                scan_session_id: 1.into(),
            }),
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: 4.into(),
                connection_id: 2.into(),
                peripheral_id: 10.into(),
            }),
            RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                command_id: 5.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
            }),
            RecordedCommand::ReadCharacteristic(ReadCharacteristicCommand {
                command_id: 6.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                characteristic_id: 30.into(),
            }),
            RecordedCommand::WriteCharacteristic(WriteCharacteristicCommand {
                command_id: 7.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                characteristic_id: 30.into(),
                value: vec![7, 8],
                write_type: WriteType::WithResponse,
            }),
            RecordedCommand::SetNotifications(SetNotificationsCommand {
                command_id: 8.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                subscription_id: 4.into(),
                characteristic_id: 30.into(),
                action: NotificationAction::Enable {
                    mode: NotificationModeRequest::PlatformDefault,
                },
            }),
            RecordedCommand::SetNotifications(SetNotificationsCommand {
                command_id: 9.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                subscription_id: 4.into(),
                characteristic_id: 30.into(),
                action: NotificationAction::Disable,
            }),
            RecordedCommand::ReadRssi(ReadRssiCommand {
                command_id: 10.into(),
                connection_id: 2.into(),
            }),
            RecordedCommand::Disconnect(DisconnectCommand {
                command_id: 11.into(),
                connection_id: 2.into(),
            }),
        ];
        // The backend would accept control, so NotCancellable must be Bleng's local policy.
        let (backend, handle) = ScenarioBackend::scripted_with_cancellation(
            commands.clone().into_iter().map(EventScenario::accept),
            CancellationPolicy::Accept,
        );
        let bleng = Bleng::new().unwrap();
        assert!(matches!(
            bleng.begin_initialize(),
            Err(BlengError::NotReady {
                reason: BlengNotReadyReason::BackendNotAssembled
            })
        ));
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        accepted(&handle, 1).await;
        assert_eq!(init.cancel().await.unwrap(), CancelOutcome::NotCancellable);
        let value: AdapterSnapshot = complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            terminal(1),
            initialized(),
        )
        .await;
        assert_eq!(value, snapshot());
        assert!(matches!(
            init.wait(2000).await,
            Err(BlengError::OperationResultConsumed)
        ));
        assert_eq!(init.cancel().await.unwrap(), CancelOutcome::AlreadyTerminal);

        let start: Arc<StartScanOperation> =
            bleng.begin_start_scan(ScanOptions::default()).unwrap();
        let scan: ScanSessionId = complete(
            &handle,
            2,
            start.command_id(),
            start.wait(2000),
            BleEvent::ScanStarted {
                command_id: 2.into(),
                scan_id: 1.into(),
            },
            terminal(2),
        )
        .await;
        assert_eq!(scan, 1.into());
        let stop: Arc<StopScanOperation> = bleng.begin_stop_scan(scan).unwrap();
        accepted(&handle, 3).await;
        assert_eq!(stop.cancel().await.unwrap(), CancelOutcome::NotCancellable);
        let (): () = complete(
            &handle,
            3,
            stop.command_id(),
            stop.wait(2000),
            terminal(3),
            BleEvent::ScanStopped {
                scan_id: scan,
                result: ScanStopResult::Ok {
                    reason: ScanStopReason::Requested {
                        command_id: 3.into(),
                    },
                },
            },
        )
        .await;
        assert_eq!(stop.cancel().await.unwrap(), CancelOutcome::AlreadyTerminal);

        let connect: Arc<ConnectOperation> = bleng.begin_connect(10.into()).unwrap();
        let connection: ConnectionId = complete(
            &handle,
            4,
            connect.command_id(),
            connect.wait(2000),
            BleEvent::ConnectionStateChanged {
                command_id: Some(4.into()),
                connection_id: 2.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            },
            terminal(4),
        )
        .await;
        assert_eq!(connection, 2.into());
        let discover: Arc<DiscoverGattOperation> = bleng.begin_discover_gatt(connection).unwrap();
        let db: GattDatabase = complete(
            &handle,
            5,
            discover.command_id(),
            discover.wait(2000),
            terminal(5),
            BleEvent::GattDiscovered {
                command_id: 5.into(),
                database: database(),
            },
        )
        .await;
        assert_eq!(db, database());
        let session = db.gatt_session_id;
        let read: Arc<ReadOperation> = bleng
            .begin_read_characteristic(connection, session, 30.into())
            .unwrap();
        let bytes: Vec<u8> = complete(
            &handle,
            6,
            read.command_id(),
            read.wait(2000),
            BleEvent::CharacteristicRead {
                command_id: 6.into(),
                connection_id: connection,
                gatt_session_id: session,
                characteristic_id: 30.into(),
                value: vec![1, 2, 3],
            },
            terminal(6),
        )
        .await;
        assert_eq!(bytes, vec![1, 2, 3]);
        let write: Arc<WriteOperation> = bleng
            .begin_write_characteristic(
                connection,
                session,
                30.into(),
                vec![7, 8],
                WriteType::WithResponse,
            )
            .unwrap();
        let (): () = complete(
            &handle,
            7,
            write.command_id(),
            write.wait(2000),
            terminal(7),
            BleEvent::CharacteristicWritten {
                command_id: 7.into(),
                connection_id: connection,
                gatt_session_id: session,
                characteristic_id: 30.into(),
            },
        )
        .await;
        let enable: Arc<EnableNotificationsOperation> = bleng
            .begin_enable_notifications(
                connection,
                session,
                30.into(),
                NotificationModeRequest::PlatformDefault,
            )
            .unwrap();
        let actual = BleEvent::NotificationStateChanged {
            command_id: 8.into(),
            connection_id: connection,
            gatt_session_id: session,
            subscription_id: 4.into(),
            characteristic_id: 30.into(),
            state: NotificationState::Enabled {
                actual_mode: Some(NotificationMode::Indication),
            },
        };
        let receipt: NotificationSubscription = complete(
            &handle,
            8,
            enable.command_id(),
            enable.wait(2000),
            actual.clone(),
            terminal(8),
        )
        .await;
        assert_eq!(receipt.subscription, 4.into());
        // The actual mode is part of the enable receipt, not a second event lookup.
        assert_eq!(receipt.actual_mode, Some(NotificationMode::Indication));
        let subscription = receipt.subscription;
        let disable: Arc<DisableNotificationsOperation> = bleng
            .begin_disable_notifications(connection, session, subscription)
            .unwrap();
        let (): () = complete(
            &handle,
            9,
            disable.command_id(),
            disable.wait(2000),
            terminal(9),
            BleEvent::NotificationStateChanged {
                command_id: 9.into(),
                connection_id: connection,
                gatt_session_id: session,
                subscription_id: subscription,
                characteristic_id: 30.into(),
                state: NotificationState::Disabled,
            },
        )
        .await;
        let rssi: Arc<ReadRssiOperation> = bleng.begin_read_rssi(connection).unwrap();
        let value: i16 = complete(
            &handle,
            10,
            rssi.command_id(),
            rssi.wait(2000),
            BleEvent::RssiRead {
                command_id: 10.into(),
                connection_id: connection,
                rssi: -61,
            },
            terminal(10),
        )
        .await;
        assert_eq!(value, -61);
        let disconnect: Arc<DisconnectOperation> = bleng.begin_disconnect(connection).unwrap();
        accepted(&handle, 11).await;
        assert_eq!(
            disconnect.cancel().await.unwrap(),
            CancelOutcome::NotCancellable
        );
        let (): () = complete(
            &handle,
            11,
            disconnect.command_id(),
            disconnect.wait(2000),
            terminal(11),
            BleEvent::ConnectionStateChanged {
                command_id: Some(11.into()),
                connection_id: connection,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
            },
        )
        .await;
        assert_eq!(
            disconnect.cancel().await.unwrap(),
            CancelOutcome::AlreadyTerminal
        );
        assert_eq!(handle.commands(), commands);
        // Terminal-first is deliberately adversarial backend evidence. The
        // backend tracker flags it; Bleng must still correlate without inventing success.
        assert_eq!(
            handle.contract_violations(),
            [1, 3, 5, 7, 9, 11].map(|id| {
                bleng_testkit::BackendContractViolation::EventAfterTerminalAttempt {
                    command_id: id.into(),
                }
            })
        );
        bleng.shutdown().await.unwrap();
        // All results have been consumed; close must not invalidate correlation.
        assert_eq!(
            [
                init.command_id(),
                start.command_id(),
                stop.command_id(),
                connect.command_id(),
                discover.command_id(),
                read.command_id(),
                write.command_id(),
                enable.command_id(),
                disable.command_id(),
                rssi.command_id(),
                disconnect.command_id(),
            ],
            std::array::from_fn::<_, 11, _>(|index| CommandId::from(index as u64 + 1))
        );
        assert_eq!(handle.commands(), commands);
        assert_eq!(handle.dispose_count(), 1);
    });
}

#[test]
fn typed_paths_deliver_all_eleven_commands_results_and_events() {
    caller().block_on(async {
        let commands = vec![
            initialize_command(),
            RecordedCommand::StartScan(StartScanCommand {
                command_id: 2.into(),
                scan_session_id: 1.into(),
                options: ScanOptions::default(),
            }),
            RecordedCommand::StopScan(StopScanCommand {
                command_id: 3.into(),
                scan_session_id: 1.into(),
            }),
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: 4.into(),
                connection_id: 2.into(),
                peripheral_id: 10.into(),
            }),
            RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                command_id: 5.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
            }),
            RecordedCommand::ReadCharacteristic(ReadCharacteristicCommand {
                command_id: 6.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                characteristic_id: 30.into(),
            }),
            RecordedCommand::WriteCharacteristic(WriteCharacteristicCommand {
                command_id: 7.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                characteristic_id: 30.into(),
                value: vec![7, 8],
                write_type: WriteType::WithResponse,
            }),
            RecordedCommand::SetNotifications(SetNotificationsCommand {
                command_id: 8.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                subscription_id: 4.into(),
                characteristic_id: 30.into(),
                action: NotificationAction::Enable {
                    mode: NotificationModeRequest::PlatformDefault,
                },
            }),
            RecordedCommand::SetNotifications(SetNotificationsCommand {
                command_id: 9.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                subscription_id: 4.into(),
                characteristic_id: 30.into(),
                action: NotificationAction::Disable,
            }),
            RecordedCommand::ReadRssi(ReadRssiCommand {
                command_id: 10.into(),
                connection_id: 2.into(),
            }),
            RecordedCommand::Disconnect(DisconnectCommand {
                command_id: 11.into(),
                connection_id: 2.into(),
            }),
        ];
        let domain_events = vec![
            initialized(),
            BleEvent::ScanStarted {
                command_id: 2.into(),
                scan_id: 1.into(),
            },
            BleEvent::ScanStopped {
                scan_id: 1.into(),
                result: ScanStopResult::Ok {
                    reason: ScanStopReason::Requested {
                        command_id: 3.into(),
                    },
                },
            },
            BleEvent::ConnectionStateChanged {
                command_id: Some(4.into()),
                connection_id: 2.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            },
            BleEvent::GattDiscovered {
                command_id: 5.into(),
                database: database(),
            },
            BleEvent::CharacteristicRead {
                command_id: 6.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                characteristic_id: 30.into(),
                value: vec![1, 2, 3],
            },
            BleEvent::CharacteristicWritten {
                command_id: 7.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                characteristic_id: 30.into(),
            },
            BleEvent::NotificationStateChanged {
                command_id: 8.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                subscription_id: 4.into(),
                characteristic_id: 30.into(),
                state: NotificationState::Enabled {
                    actual_mode: Some(NotificationMode::Indication),
                },
            },
            BleEvent::NotificationStateChanged {
                command_id: 9.into(),
                connection_id: 2.into(),
                gatt_session_id: 3.into(),
                subscription_id: 4.into(),
                characteristic_id: 30.into(),
                state: NotificationState::Disabled,
            },
            BleEvent::RssiRead {
                command_id: 10.into(),
                connection_id: 2.into(),
                rssi: -61,
            },
            BleEvent::ConnectionStateChanged {
                command_id: Some(11.into()),
                connection_id: 2.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
            },
        ];
        let events: Vec<_> = domain_events
            .into_iter()
            .enumerate()
            .flat_map(|(index, event)| [event, terminal(index as u64 + 1)])
            .collect();
        let (backend, handle) =
            ScenarioBackend::scripted(commands.iter().cloned().enumerate().map(
                |(index, command)| {
                    EventScenario::emit_before_return(
                        command,
                        events[index * 2..index * 2 + 2].to_vec(),
                    )
                },
            ));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let mut operation_ids = Vec::new();
        macro_rules! result {
            ($begin:ident $(, $argument:expr)*) => {{
                let operation = bleng.$begin($($argument),*).unwrap();
                operation_ids.push(operation.command_id());
                let value = operation.wait(2000).await.unwrap();
                assert_eq!(operation.command_id(), *operation_ids.last().unwrap());
                value
            }};
        }
        assert_eq!(result!(begin_initialize), snapshot());
        assert_eq!(
            result!(begin_start_scan, ScanOptions::default()),
            ScanSessionId::from(1)
        );
        result!(begin_stop_scan, 1.into());
        assert_eq!(result!(begin_connect, 10.into()), ConnectionId::from(2));
        assert_eq!(result!(begin_discover_gatt, 2.into()), database());
        assert_eq!(
            result!(begin_read_characteristic, 2.into(), 3.into(), 30.into()),
            vec![1, 2, 3]
        );
        result!(
            begin_write_characteristic,
            2.into(),
            3.into(),
            30.into(),
            vec![7, 8],
            WriteType::WithResponse
        );
        assert_eq!(
            result!(
                begin_enable_notifications,
                2.into(),
                3.into(),
                30.into(),
                NotificationModeRequest::PlatformDefault
            )
            .subscription,
            SubscriptionId::from(4)
        );
        result!(begin_disable_notifications, 2.into(), 3.into(), 4.into());
        assert_eq!(result!(begin_read_rssi, 2.into()), -61);
        result!(begin_disconnect, 2.into());
        assert_eq!(handle.commands(), commands);
        assert!(handle.contract_violations().is_empty());
        bleng.shutdown().await.unwrap();
        assert_eq!(handle.dispose_count(), 1);
    });
}

#[test]
fn typed_connect_cancel_receipt_does_not_consume_result_or_promise_support() {
    caller().block_on(async {
        for policy in [CancellationPolicy::Accept, CancellationPolicy::Reject] {
            let (backend, handle) = ScenarioBackend::scripted_with_cancellation(
                [
                    EventScenario::emit_before_return(
                        initialize_command(),
                        vec![initialized(), terminal(1)],
                    ),
                    EventScenario::accept(RecordedCommand::Connect(ConnectCommand {
                        auto_connect: false,
                        command_id: 2.into(),
                        connection_id: 1.into(),
                        peripheral_id: 10.into(),
                    })),
                ],
                policy,
            );
            let bleng = Bleng::new().unwrap();
            bleng.assemble_backend(Arc::new(backend)).await.unwrap();
            bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
            let connect: Arc<ConnectOperation> = bleng.begin_connect(10.into()).unwrap();
            let id = connect.command_id();
            assert_eq!(id, 2.into());
            accepted(&handle, 2).await;
            let waiting = Arc::clone(&connect);
            let wait = tokio::spawn(async move { waiting.wait(2000).await });
            if policy == CancellationPolicy::Accept {
                assert_eq!(connect.cancel().await.unwrap(), CancelOutcome::Requested);
                assert!(matches!(wait.await.unwrap(), Err(BlengError::Cancelled)));
            } else {
                assert_eq!(
                    connect.cancel().await.unwrap(),
                    CancelOutcome::NotCancellable
                );
                emit(
                    &handle,
                    BleEvent::ConnectionStateChanged {
                        command_id: Some(2.into()),
                        connection_id: 1.into(),
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Connected,
                        },
                    },
                );
                emit(&handle, terminal(2));
                assert_eq!(wait.await.unwrap().unwrap(), ConnectionId::from(1));
            }
            assert!(matches!(
                connect.wait(2000).await,
                Err(BlengError::OperationResultConsumed)
            ));
            assert_eq!(connect.command_id(), id);
            bleng.shutdown().await.unwrap();
            assert_eq!(connect.command_id(), id);
            assert_eq!(handle.commands().len(), 2);
        }
    });
}

#[test]
fn cancel_by_id_for_an_unknown_operation_is_not_in_flight_not_a_fault() {
    caller().block_on(async {
        let (backend, handle) = ScenarioBackend::scripted([EventScenario::emit_before_return(
            initialize_command(),
            vec![initialized(), terminal(1)],
        )]);
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();

        assert!(matches!(
            bleng.cancel_operation(999.into()).await,
            Ok(CancelOutcome::NotInFlight)
        ));
        assert_eq!(handle.commands().len(), 1);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn scoped_scan_lane_and_waiter_agree_across_owner_replacement() {
    use bleng::{ResourceScope, lanes::ScanEvent};

    caller().block_on(async {
        let scope = ResourceScope::default();
        let mut previous = None;
        for generation in 1..=2 {
            let scan_id = ScanSessionId::from(generation);
            let stop = if previous.is_some() { 4 } else { 3 };
            let result = ScanStopResult::Ok {
                reason: ScanStopReason::Requested {
                    command_id: stop.into(),
                },
            };
            let (backend, handle) = ScenarioBackend::scripted([
                EventScenario::emit_before_return(
                    initialize_command(),
                    vec![initialized(), terminal(1)],
                ),
                EventScenario::emit_before_return(
                    RecordedCommand::StartScan(StartScanCommand {
                        command_id: 2.into(),
                        scan_session_id: scan_id,
                        options: ScanOptions::default(),
                    }),
                    vec![
                        terminal(2),
                        BleEvent::ScanStarted {
                            command_id: 2.into(),
                            scan_id,
                        },
                    ],
                ),
                EventScenario::emit_before_return(
                    RecordedCommand::StopScan(StopScanCommand {
                        command_id: stop.into(),
                        scan_session_id: scan_id,
                    }),
                    vec![
                        BleEvent::ScanStopped {
                            scan_id,
                            result: result.clone(),
                        },
                        terminal(stop),
                    ],
                ),
            ]);
            let (bleng, _) = scope
                .open(Arc::new(backend), Duration::from_secs(2))
                .await
                .unwrap();
            let scan = bleng.begin_scan_lane(ScanOptions::default()).unwrap();
            assert_eq!(scan.operation.wait(2000).await.unwrap(), scan_id);
            assert_eq!(scan.delivery.observed_scan_id(), Some(scan_id));
            if let Some(stale) = previous {
                assert!(matches!(
                    bleng.begin_stop_scan(stale).unwrap().wait(2000).await,
                    Err(BlengError::NotReady {
                        reason: BlengNotReadyReason::ScanNotActive
                    })
                ));
                assert!(scan.delivery.is_scanning());
            }
            bleng
                .begin_stop_scan(scan_id)
                .unwrap()
                .wait(2000)
                .await
                .unwrap();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), scan.delivery.next_event())
                    .await
                    .unwrap()
                    .unwrap(),
                ScanEvent::Stopped { scan_id, result }
            );
            assert!(scan.delivery.is_native_ended());
            assert_eq!(handle.commands().len(), 3);
            bleng.shutdown().await.unwrap();
            assert_eq!(handle.dispose_count(), 1);
            previous = Some(scan_id);
        }
    });
}

#[test]
fn typed_initialize_allows_wait_retry_after_timeout_and_reports_pending_close() {
    caller().block_on(async {
        for close in [false, true] {
            let (backend, handle) =
                ScenarioBackend::scripted([EventScenario::accept(initialize_command())]);
            let bleng = Bleng::new().unwrap();
            bleng.assemble_backend(Arc::new(backend)).await.unwrap();
            let init = bleng.begin_initialize().unwrap();
            let id = init.command_id();
            assert_eq!(id, 1.into());
            accepted(&handle, 1).await;
            if close {
                bleng.shutdown().await.unwrap();
                assert!(matches!(init.wait(2000).await, Err(BlengError::Closed)));
                assert_eq!(
                    init.cancel().await.unwrap(),
                    CancelOutcome::OwnerUnavailable
                );
            } else {
                assert!(matches!(init.wait(1).await, Err(BlengError::Timeout)));
                let value = complete(
                    &handle,
                    1,
                    init.command_id(),
                    init.wait(2000),
                    initialized(),
                    terminal(1),
                )
                .await;
                assert_eq!(value, snapshot());
                bleng.shutdown().await.unwrap();
            }
            assert!(matches!(
                init.wait(2000).await,
                Err(BlengError::OperationResultConsumed)
            ));
            assert_eq!(init.command_id(), id);
            assert_eq!(handle.commands(), vec![initialize_command()]);
        }
    });
}

#[test]
fn typed_dispatch_rejection_is_a_wait_result_not_begin_acceptance() {
    caller().block_on(async {
        let error = CommandDispatchError::InvalidState { detail: "consumer rejection".into() };
        let (backend, handle) = ScenarioBackend::scripted([EventScenario::reject(initialize_command(), error.clone())]);
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init = bleng.begin_initialize().unwrap();
        assert!(matches!(init.wait(2000).await, Err(BlengError::DispatchRejected { error: actual }) if actual == error));
        assert_eq!(handle.commands(), vec![initialize_command()]);
        bleng.shutdown().await.unwrap();
    });
}

fn connected() -> BleEvent {
    BleEvent::ConnectionStateChanged {
        command_id: Some(2.into()),
        connection_id: 1.into(),
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        },
    }
}

async fn rssi_fixture() -> (Arc<Bleng>, ScenarioBackendHandle) {
    let (backend, handle) = ScenarioBackend::scripted([
        EventScenario::emit_before_return(initialize_command(), vec![initialized(), terminal(1)]),
        EventScenario::emit_before_return(
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: 2.into(),
                connection_id: 1.into(),
                peripheral_id: 10.into(),
            }),
            vec![connected(), terminal(2)],
        ),
        EventScenario::accept(RecordedCommand::ReadRssi(ReadRssiCommand {
            command_id: 3.into(),
            connection_id: 1.into(),
        })),
    ]);
    let bleng = Bleng::new().unwrap();
    bleng.assemble_backend(Arc::new(backend)).await.unwrap();
    bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
    bleng
        .begin_connect(10.into())
        .unwrap()
        .wait(2000)
        .await
        .unwrap();
    (bleng, handle)
}

#[test]
fn non_read_completed_success_and_error_survive_close_without_cancel_consuming_them() {
    caller().block_on(async {
        for failed in [false, true] {
            let (bleng, handle) = rssi_fixture().await;
            let rssi = bleng.begin_read_rssi(1.into()).unwrap();
            let id = rssi.command_id();
            assert_eq!(id, 3.into());
            accepted(&handle, 3).await;
            let error = BleEventError { category: BleErrorCategory::Internal, message: "RSSI failure".into(), platform_details: None };
            emit(&handle, BleEvent::RssiRead { command_id: 3.into(), connection_id: 1.into(), rssi: -48 });
            emit(&handle, BleEvent::CommandCompleted { command_id: 3.into(), error: failed.then(|| error.clone()) });
            // Poll control cancellation until dispatch reconciliation and settlement finish.
            tokio::time::timeout(Duration::from_secs(2), async {
                while rssi.cancel().await.unwrap() != CancelOutcome::AlreadyTerminal {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("RSSI did not settle after its terminal");
            // Actor-linearized cancel observes completion without taking the result.
            assert_eq!(rssi.cancel().await.unwrap(), CancelOutcome::AlreadyTerminal);
            bleng.shutdown().await.unwrap();
            let result = rssi.wait(2000).await;
            if failed {
                assert!(matches!(result, Err(BlengError::Operation { error: actual }) if actual == error));
            } else {
                assert_eq!(result.unwrap(), -48);
            }
            assert!(matches!(rssi.wait(2000).await, Err(BlengError::OperationResultConsumed)));
            drop(bleng);
            assert_eq!(rssi.command_id(), id);
            assert_eq!(handle.commands().len(), 3);
        }
    });
}

struct DisposeGate {
    entered: std::sync::mpsc::SyncSender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

struct InitializeGate {
    entered: std::sync::mpsc::SyncSender<std::thread::ThreadId>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

struct CountCancellation {
    inner: ScenarioBackend,
    count: Arc<std::sync::atomic::AtomicUsize>,
    dispose_gate: Option<DisposeGate>,
    initialize_gate: Option<InitializeGate>,
}

impl BleBackend for CountCancellation {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        self.inner.capabilities()
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.inner.bind_event_ingress(ingress)
    }

    fn dispatch(&self, command: bleng_core::BleCommand) -> Result<(), CommandDispatchError> {
        if matches!(command, bleng_core::BleCommand::Initialize(_))
            && let Some(gate) = &self.initialize_gate
        {
            gate.entered.send(std::thread::current().id()).unwrap();
            gate.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .expect("release native initialize gate");
        }
        self.inner.dispatch(command)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        if let Some(gate) = &self.dispose_gate {
            gate.entered.send(()).unwrap();
            gate.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .expect("test must release native cleanup");
        }
        self.inner.dispose()
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.cancel_operation(request)
    }
}

#[test]
fn non_read_drop_retires_delivery_only_and_explicit_cancel_still_reaches_backend() {
    caller().block_on(async {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (backend, handle) = ScenarioBackend::scripted_with_cancellation(
            [
                EventScenario::emit_before_return(
                    initialize_command(),
                    vec![initialized(), terminal(1)],
                ),
                EventScenario::accept(RecordedCommand::Connect(ConnectCommand {
                    auto_connect: false,
                    command_id: 2.into(),
                    connection_id: 1.into(),
                    peripheral_id: 10.into(),
                })),
            ],
            CancellationPolicy::Accept,
        );
        let count = Arc::new(AtomicUsize::new(0));
        let bleng = Bleng::new().unwrap();
        bleng
            .assemble_backend(Arc::new(CountCancellation {
                inner: backend,
                count: Arc::clone(&count),
                dispose_gate: None,
                initialize_gate: None,
            }))
            .await
            .unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        let connect = bleng.begin_connect(10.into()).unwrap();
        accepted(&handle, 2).await;
        let waiting = Arc::clone(&connect);
        let wait = tokio::spawn(async move { waiting.wait(2000).await });
        // Invalid timeouts must not claim delivery, including from another clone.
        assert!(matches!(
            connect.wait(0).await,
            Err(BlengError::InvalidTimeout)
        ));
        wait.abort();
        assert!(wait.await.unwrap_err().is_cancelled());
        drop(connect);
        assert_eq!(count.load(Ordering::SeqCst), 0);
        bleng.cancel_operation(2.into()).await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        emit(&handle, connected());
        emit(&handle, terminal(2));
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn typed_boundary_facade_drop_returns_while_native_cleanup_is_blocked() {
    caller().block_on(async {
        let (backend, handle) =
            ScenarioBackend::scripted([EventScenario::accept(initialize_command())]);
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let release = scopeguard::guard(release_tx, |tx| {
            let _ = tx.send(());
        });
        let bleng = Bleng::new().unwrap();
        bleng
            .assemble_backend(Arc::new(CountCancellation {
                inner: backend,
                count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                initialize_gate: None,
                dispose_gate: Some(DisposeGate {
                    entered: entered_tx,
                    release: std::sync::Mutex::new(release_rx),
                }),
            }))
            .await
            .unwrap();
        let init = bleng.begin_initialize().unwrap();
        accepted(&handle, 1).await;
        let (dropped_tx, dropped_rx) = std::sync::mpsc::sync_channel(1);
        let dropping = std::thread::spawn(move || {
            drop(bleng);
            dropped_tx.send(()).unwrap();
        });
        dropped_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("facade Drop must not wait for native cleanup");
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("existing cleanup worker must start even with a retained handle");
        assert_eq!(
            handle.dispose_count(),
            0,
            "the native cleanup gate is still closed"
        );
        assert!(matches!(init.wait(2000).await, Err(BlengError::Closed)));
        assert_eq!(
            init.cancel().await.unwrap(),
            CancelOutcome::OwnerUnavailable
        );
        drop(release);
        dropping.join().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while handle.dispose_count() != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    });
}

// These reasons must be nameable downstream as well as inside the private API module.
fn _name_error_payloads(error: BlengError) -> Option<(BlengResource, BlengContractFailure)> {
    match error {
        BlengError::ResourceExhausted { resource } => {
            Some((resource, BlengContractFailure::InvalidCommandId))
        }
        _ => None,
    }
}

#[test]
fn synchronous_begin_without_caller_runtime_is_eager_and_never_calls_native_on_caller() {
    let (backend, handle) = ScenarioBackend::scripted([EventScenario::emit_before_return(
        initialize_command(),
        vec![initialized(), terminal(1)],
    )]);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (entered, entered_rx) = std::sync::mpsc::sync_channel(1);
    let (release_tx, release) = std::sync::mpsc::channel();
    let bleng = Bleng::new().unwrap();
    caller()
        .block_on(bleng.assemble_backend(Arc::new(CountCancellation {
            inner: backend,
            count: Arc::clone(&count),
            dispose_gate: None,
            initialize_gate: Some(InitializeGate {
                entered,
                release: std::sync::Mutex::new(release),
            }),
        })))
        .unwrap();
    // No caller executor is running, and native initialize is held until after begin returns.
    let operation: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
    let id = operation.command_id();
    assert_eq!(id, 1.into());
    let native_thread = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_ne!(native_thread, std::thread::current().id());
    // A synchronous correlation read needs no caller executor or native progress.
    assert_eq!(operation.command_id(), id);
    assert!(handle.commands().is_empty());
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
    drop(operation);
    release_tx.send(()).unwrap();
    caller().block_on(async {
        let mut watch = bleng.watch_adapter();
        tokio::time::timeout(
            Duration::from_secs(2),
            watch.wait_for(|snap| snap == &snapshot()),
        )
        .await
        .unwrap()
        .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while bleng.cancel_operation(id).await.unwrap() != CancelOutcome::NotInFlight {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("initialize command was not retired");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(handle.commands(), vec![initialize_command()]);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn mtu_snapshots_and_priority_receipts_overlap_discovery_in_both_orders() {
    caller().block_on(async {
        let connection = ConnectionId::from(1);
        let mtu = |id: u64, request| {
            RecordedCommand::Mtu(MtuCommand {
                command_id: id.into(),
                connection_id: connection,
                request,
            })
        };
        let priority = |id: u64| {
            RecordedCommand::SetConnectionPriority(SetConnectionPriorityCommand {
                command_id: id.into(),
                connection_id: connection,
                priority: ConnectionPriority::High,
            })
        };
        let (backend, handle) = ScenarioBackend::scripted_with_capabilities(
            BackendCapabilities::new(Platform::Android),
            [
                EventScenario::emit_before_return(
                    initialize_command(),
                    vec![initialized(), terminal(1)],
                ),
                EventScenario::emit_before_return(
                    RecordedCommand::Connect(ConnectCommand {
                        auto_connect: false,
                        command_id: 2.into(),
                        connection_id: connection,
                        peripheral_id: 10.into(),
                    }),
                    vec![connected(), terminal(2)],
                ),
                EventScenario::accept(mtu(3, None)),
                EventScenario::accept(priority(4)),
                EventScenario::accept(RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                    command_id: 5.into(),
                    connection_id: connection,
                    gatt_session_id: 2.into(),
                })),
                EventScenario::accept(mtu(6, None)),
                EventScenario::accept(priority(7)),
                EventScenario::accept(mtu(8, Some(247))),
            ],
        );
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        let link = bleng
            .begin_connect(10.into())
            .unwrap()
            .wait(2000)
            .await
            .unwrap();
        let set_priority = || {
            bleng
                .begin_set_connection_priority(link, ConnectionPriority::High)
                .unwrap()
        };
        let first = bleng.begin_query_mtu(link).unwrap();
        let first_priority = set_priority();
        let discovery = bleng.begin_discover_gatt(link).unwrap();
        let second = bleng.begin_query_mtu(link).unwrap();
        let second_priority = set_priority();
        accepted(&handle, 7).await;

        let report = |id: u64, value: u16| {
            let info = MtuInfo {
                mtu: Some(value),
                maximum_write_with_response: Some(value - 3),
                maximum_write_without_response: Some(value - 3),
            };
            emit(
                &handle,
                BleEvent::MtuRead {
                    command_id: id.into(),
                    connection_id: link,
                    info,
                },
            );
            emit(&handle, terminal(id));
            info
        };
        emit(&handle, terminal(7));
        second_priority.wait(2000).await.unwrap();
        let latest = report(6, 185);
        assert_eq!(second.wait(2000).await.unwrap(), latest);
        let discovered = GattDatabase {
            connection_id: link,
            gatt_session_id: 2.into(),
            services: vec![],
        };
        emit(
            &handle,
            BleEvent::GattDiscovered {
                command_id: discovery.command_id(),
                database: discovered.clone(),
            },
        );
        emit(&handle, terminal(5));
        assert_eq!(discovery.wait(2000).await.unwrap(), discovered);
        emit(&handle, terminal(4));
        first_priority.wait(2000).await.unwrap();
        let earlier = report(3, 23);
        assert_eq!(first.wait(2000).await.unwrap(), earlier);

        let negotiation = bleng.begin_request_mtu(link, 247).unwrap();
        let blocked = bleng.begin_discover_gatt(link).unwrap();
        assert!(matches!(
            blocked.wait(2000).await,
            Err(BlengError::Busy {
                reason: BlengBusyReason::Gatt
            })
        ));
        let negotiated = report(8, 200);
        assert_eq!(negotiation.wait(2000).await.unwrap(), negotiated);
        assert_eq!(handle.commands().len(), 8);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn mtu_query_and_request_are_distinct_bounded_platform_snapshots() {
    caller().block_on(async {
        let commands = vec![
            initialize_command(),
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: 2.into(),
                connection_id: 1.into(),
                peripheral_id: 10.into(),
            }),
            RecordedCommand::Mtu(MtuCommand {
                command_id: 3.into(),
                connection_id: 1.into(),
                request: None,
            }),
            RecordedCommand::Mtu(MtuCommand {
                command_id: 4.into(),
                connection_id: 1.into(),
                request: Some(247),
            }),
        ];
        let (backend, handle) =
            ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            initialized(),
            terminal(1),
        )
        .await;

        let connect: Arc<ConnectOperation> = bleng.begin_connect(10.into()).unwrap();
        let connection: ConnectionId = complete(
            &handle,
            2,
            connect.command_id(),
            connect.wait(2000),
            BleEvent::ConnectionStateChanged {
                command_id: Some(2.into()),
                connection_id: 1.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            },
            terminal(2),
        )
        .await;

        // A query never negotiates: the platform may not even expose the link MTU.
        let query: Arc<MtuOperation> = bleng.begin_query_mtu(connection).unwrap();
        assert_eq!(query.command_id(), 3.into());
        let queried = MtuInfo {
            mtu: None,
            maximum_write_with_response: Some(182),
            maximum_write_without_response: Some(185),
        };
        let info: MtuInfo = complete(
            &handle,
            3,
            query.command_id(),
            query.wait(2000),
            BleEvent::MtuRead {
                command_id: 3.into(),
                connection_id: connection,
                info: queried,
            },
            terminal(3),
        )
        .await;
        assert_eq!(info, queried);
        assert_eq!(info.mtu, None);

        // A successful request is still not an echo: the receipt is the platform's own report.
        let request: Arc<MtuOperation> = bleng.begin_request_mtu(connection, 247).unwrap();
        let reported = MtuInfo {
            mtu: Some(185),
            maximum_write_with_response: Some(182),
            maximum_write_without_response: Some(185),
        };
        let info: MtuInfo = complete(
            &handle,
            4,
            request.command_id(),
            request.wait(2000),
            BleEvent::MtuRead {
                command_id: 4.into(),
                connection_id: connection,
                info: reported,
            },
            terminal(4),
        )
        .await;
        assert_eq!(info.mtu, Some(185));
        assert_eq!(handle.commands(), commands);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn an_unsupported_mtu_request_is_a_typed_dispatch_rejection_not_a_timeout() {
    caller().block_on(async {
        let (backend, handle) = ScenarioBackend::scripted([
            EventScenario::emit_before_return(
                initialize_command(),
                vec![initialized(), terminal(1)],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::Connect(ConnectCommand {
                    auto_connect: false,
                    command_id: 2.into(),
                    connection_id: 1.into(),
                    peripheral_id: 10.into(),
                }),
                vec![
                    BleEvent::ConnectionStateChanged {
                        command_id: Some(2.into()),
                        connection_id: 1.into(),
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Connected,
                        },
                    },
                    terminal(2),
                ],
            ),
            EventScenario::reject(
                RecordedCommand::Mtu(MtuCommand {
                    command_id: 3.into(),
                    connection_id: 1.into(),
                    request: Some(247),
                }),
                CommandDispatchError::NotSupported {
                    detail: "this platform reports MTU without negotiating".to_owned(),
                },
            ),
        ]);
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        let connection = bleng
            .begin_connect(10.into())
            .unwrap()
            .wait(2000)
            .await
            .unwrap();

        let request: Arc<MtuOperation> = bleng.begin_request_mtu(connection, 247).unwrap();
        assert!(matches!(
            request.wait(2000).await,
            Err(BlengError::DispatchRejected {
                error: CommandDispatchError::NotSupported { .. }
            })
        ));
        // The rejection is terminal for that submission only; the runtime stays usable.
        assert_eq!(handle.commands().len(), 3);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn phy_query_and_request_are_bounded_link_io_and_report_platform_phy() {
    caller().block_on(async {
        let preference = PhyPreference::le_2m();
        let commands = vec![
            initialize_command(),
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: 2.into(),
                connection_id: 1.into(),
                peripheral_id: 10.into(),
            }),
            RecordedCommand::Phy(PhyCommand {
                command_id: 3.into(),
                connection_id: 1.into(),
                request: None,
            }),
            RecordedCommand::Phy(PhyCommand {
                command_id: 5.into(),
                connection_id: 1.into(),
                request: Some(preference),
            }),
        ];
        let (backend, handle) =
            ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            initialized(),
            terminal(1),
        )
        .await;

        let connect: Arc<ConnectOperation> = bleng.begin_connect(10.into()).unwrap();
        let connection: ConnectionId = complete(
            &handle,
            2,
            connect.command_id(),
            connect.wait(2000),
            BleEvent::ConnectionStateChanged {
                command_id: Some(2.into()),
                connection_id: 1.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            },
            terminal(2),
        )
        .await;

        let query: Arc<PhyOperation> = bleng.begin_query_phy(connection).unwrap();
        assert_eq!(query.command_id(), 3.into());
        // PHY operations enter the serialized link I/O lane and therefore block discovery.
        let blocked = bleng.begin_discover_gatt(connection).unwrap();
        assert!(matches!(
            blocked.wait(2000).await,
            Err(BlengError::Busy {
                reason: BlengBusyReason::Gatt
            })
        ));
        let queried = PhyInfo {
            tx_phy: BlePhy::Le1m,
            rx_phy: BlePhy::Le1m,
        };
        let info: PhyInfo = complete(
            &handle,
            3,
            query.command_id(),
            query.wait(2000),
            BleEvent::PhyRead {
                command_id: 3.into(),
                connection_id: connection,
                info: queried,
            },
            terminal(3),
        )
        .await;
        assert_eq!(info, queried);

        let request: Arc<PhyOperation> = bleng.begin_request_phy(connection, preference).unwrap();
        let reported = PhyInfo {
            tx_phy: BlePhy::Le2m,
            rx_phy: BlePhy::Le2m,
        };
        let info: PhyInfo = complete(
            &handle,
            4,
            request.command_id(),
            request.wait(2000),
            BleEvent::PhyRead {
                command_id: 5.into(),
                connection_id: connection,
                info: reported,
            },
            terminal(5),
        )
        .await;
        assert_eq!(info, reported);
        assert_eq!(handle.commands(), commands);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn auto_connect_is_a_connect_option_not_a_separate_command() {
    caller().block_on(async {
        let commands = vec![
            initialize_command(),
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: true,
                command_id: 2.into(),
                connection_id: 1.into(),
                peripheral_id: 10.into(),
            }),
        ];
        let (backend, handle) =
            ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            initialized(),
            terminal(1),
        )
        .await;
        let connect: Arc<ConnectOperation> =
            bleng.begin_connect_with_options(10.into(), true).unwrap();
        let _: ConnectionId = complete(
            &handle,
            2,
            connect.command_id(),
            connect.wait(2000),
            BleEvent::ConnectionStateChanged {
                command_id: Some(2.into()),
                connection_id: 1.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            },
            terminal(2),
        )
        .await;
        assert_eq!(handle.commands(), commands);
        bleng.shutdown().await.unwrap();
    });
}

// The scripted backend records dispatch before it takes the next scenario. Wait until it has
// queued the first reply so the two blocking dispatch tasks cannot race for the same scenario.
async fn inventory_reply_queued(handle: &ScenarioBackendHandle) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while handle.pending_event_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("first inventory reply was never queued");
}

#[test]
fn overlapping_inventory_queries_return_their_own_results_in_reverse_order() {
    caller().block_on(async {
        let query = |id: u64, service: &str| {
            RecordedCommand::QueryDevices(QueryDevicesCommand {
                command_id: id.into(),
                kind: DeviceQueryKind::Connected,
                service_uuids: vec![BluetoothUuid::canonicalize(service).unwrap()],
            })
        };
        let device = DeviceRecord {
            key: "7".into(),
            platform_id: Some("AA:BB:CC:DD:EE:FF".into()),
            local_name: None,
            connected: true,
            bonded: false,
        };
        let (backend, handle) = ScenarioBackend::scripted([
            EventScenario::emit_before_return(
                initialize_command(),
                vec![initialized(), terminal(1)],
            ),
            EventScenario::complete(
                query(2, "180d"),
                vec![
                    terminal(2),
                    BleEvent::DevicesListed {
                        command_id: 2.into(),
                        devices: vec![],
                    },
                ],
            ),
            EventScenario::emit_before_return(
                query(3, "180f"),
                vec![
                    BleEvent::DevicesListed {
                        command_id: 3.into(),
                        devices: vec![device.clone()],
                    },
                    terminal(3),
                ],
            ),
        ]);
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        let begin = |service: &str| {
            bleng
                .begin_query_devices(
                    DeviceQueryKind::Connected,
                    vec![BluetoothUuid::canonicalize(service).unwrap()],
                )
                .unwrap()
        };
        let first = begin("180d");
        inventory_reply_queued(&handle).await;
        assert_eq!(handle.advance(), Some(EventIngressStatus::Delivered));
        let second = begin("180f");
        assert_eq!(second.wait(2000).await.unwrap(), vec![device]);
        assert_eq!(first.cancel().await.unwrap(), CancelOutcome::NotCancellable);
        assert!(matches!(first.wait(1).await, Err(BlengError::Timeout)));
        assert_eq!(handle.advance(), Some(EventIngressStatus::Delivered));
        assert!(first.wait(2000).await.unwrap().is_empty());
        assert_eq!(
            first.cancel().await.unwrap(),
            CancelOutcome::AlreadyTerminal
        );
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn overlapping_platform_adoptions_resolve_in_reverse_order() {
    caller().block_on(async {
        let adopt = |id: u64, platform: &str| {
            RecordedCommand::AdoptPlatform(AdoptPlatformCommand {
                command_id: id.into(),
                platform_id: platform.into(),
            })
        };
        let a = "AA:BB:CC:DD:EE:01";
        let b = "AA:BB:CC:DD:EE:02";
        let (backend, handle) = ScenarioBackend::scripted_with_cancellation(
            [
                EventScenario::emit_before_return(
                    initialize_command(),
                    vec![initialized(), terminal(1)],
                ),
                EventScenario::complete(
                    adopt(2, a),
                    vec![
                        BleEvent::PlatformPeerAdopted {
                            command_id: 2.into(),
                            peripheral_id: 10.into(),
                        },
                        terminal(2),
                    ],
                ),
                EventScenario::emit_before_return(
                    adopt(3, b),
                    vec![
                        terminal(3),
                        BleEvent::PlatformPeerAdopted {
                            command_id: 3.into(),
                            peripheral_id: 20.into(),
                        },
                    ],
                ),
            ],
            CancellationPolicy::Accept,
        );
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        let first = bleng.begin_adopt_platform(a.into()).unwrap();
        inventory_reply_queued(&handle).await;
        let second = bleng.begin_adopt_platform(b.into()).unwrap();
        assert_eq!(second.wait(2000).await.unwrap(), PeripheralId::from(20));
        assert_eq!(
            second.cancel().await.unwrap(),
            CancelOutcome::AlreadyTerminal
        );
        assert_eq!(first.cancel().await.unwrap(), CancelOutcome::NotCancellable);
        assert_eq!(handle.advance_all(), vec![EventIngressStatus::Delivered; 2]);
        assert_eq!(first.wait(2000).await.unwrap(), PeripheralId::from(10));
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn every_device_query_kind_reaches_the_backend_unchanged() {
    caller().block_on(async {
        for kind in [
            DeviceQueryKind::Connected,
            DeviceQueryKind::Bonded,
            DeviceQueryKind::Companion,
        ] {
            let commands = vec![
                initialize_command(),
                RecordedCommand::QueryDevices(QueryDevicesCommand {
                    command_id: 2.into(),
                    kind,
                    service_uuids: vec![],
                }),
            ];
            let (backend, handle) =
                ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
            let bleng = Bleng::new().unwrap();
            bleng.assemble_backend(Arc::new(backend)).await.unwrap();
            let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
            complete(
                &handle,
                1,
                init.command_id(),
                init.wait(2000),
                initialized(),
                terminal(1),
            )
            .await;

            let query = bleng.begin_query_devices(kind, vec![]).unwrap();
            accepted(&handle, 2).await;
            emit(
                &handle,
                BleEvent::DevicesListed {
                    command_id: 2.into(),
                    devices: vec![],
                },
            );
            emit(&handle, terminal(2));
            let devices = query.wait(2000).await.unwrap();
            assert!(devices.is_empty());
            // The engine forwards the requested kind verbatim: platform meaning, including a
            // companion association list, is owned by the backend.
            assert_eq!(handle.commands(), commands);
            bleng.shutdown().await.unwrap();
        }
    });
}

#[test]
fn adopt_platform_resolves_a_platform_identity_to_a_peripheral_id() {
    caller().block_on(async {
        let commands = vec![
            initialize_command(),
            RecordedCommand::AdoptPlatform(AdoptPlatformCommand {
                command_id: 2.into(),
                platform_id: "AA:BB:CC:DD:EE:FF".into(),
            }),
        ];
        let (backend, handle) =
            ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            initialized(),
            terminal(1),
        )
        .await;

        let adoption = bleng
            .begin_adopt_platform("AA:BB:CC:DD:EE:FF".into())
            .unwrap();
        accepted(&handle, 2).await;
        emit(
            &handle,
            BleEvent::PlatformPeerAdopted {
                command_id: 2.into(),
                peripheral_id: PeripheralId::from(9),
            },
        );
        emit(&handle, terminal(2));
        let peripheral = adoption.wait(2000).await.unwrap();
        assert_eq!(peripheral, PeripheralId::from(9));
        // The identity is forwarded verbatim: resolving it is the backend's job.
        assert_eq!(handle.commands(), commands);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn device_query_returns_the_platform_inventory_payload() {
    caller().block_on(async {
        let device = DeviceRecord {
            key: "7".into(),
            platform_id: Some("AA:BB:CC:DD:EE:FF".into()),
            local_name: Some("Kit".into()),
            connected: true,
            bonded: false,
        };
        let commands = vec![
            initialize_command(),
            RecordedCommand::QueryDevices(QueryDevicesCommand {
                command_id: 2.into(),
                kind: DeviceQueryKind::Connected,
                service_uuids: vec![],
            }),
        ];
        let (backend, handle) =
            ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            initialized(),
            terminal(1),
        )
        .await;

        let query = bleng
            .begin_query_devices(DeviceQueryKind::Connected, vec![])
            .unwrap();
        accepted(&handle, 2).await;
        emit(
            &handle,
            BleEvent::DevicesListed {
                command_id: 2.into(),
                devices: vec![device.clone()],
            },
        );
        emit(&handle, terminal(2));
        let devices = query.wait(2000).await.unwrap();
        assert_eq!(devices, vec![device]);
        assert_eq!(handle.commands(), commands);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn gatt_cache_refresh_is_a_terminal_receipt_on_a_live_connection() {
    caller().block_on(async {
        let commands = vec![
            initialize_command(),
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: 2.into(),
                connection_id: 1.into(),
                peripheral_id: 10.into(),
            }),
            RecordedCommand::RefreshGattCache(RefreshGattCacheCommand {
                command_id: 3.into(),
                connection_id: 1.into(),
            }),
        ];
        let (backend, handle) =
            ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            initialized(),
            terminal(1),
        )
        .await;
        let connect: Arc<ConnectOperation> = bleng.begin_connect(10.into()).unwrap();
        let connection: ConnectionId = complete(
            &handle,
            2,
            connect.command_id(),
            connect.wait(2000),
            BleEvent::ConnectionStateChanged {
                command_id: Some(2.into()),
                connection_id: 1.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            },
            terminal(2),
        )
        .await;

        let refresh = bleng.begin_refresh_gatt_cache(connection).unwrap();
        assert_eq!(refresh.command_id(), 3.into());
        accepted(&handle, 3).await;
        emit(&handle, terminal(3));
        refresh.wait(2000).await.unwrap();
        assert_eq!(handle.commands(), commands);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn connection_priority_is_a_terminal_receipt_not_a_measured_link_mode() {
    caller().block_on(async {
        let commands = vec![
            initialize_command(),
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: 2.into(),
                connection_id: 1.into(),
                peripheral_id: 10.into(),
            }),
            RecordedCommand::SetConnectionPriority(SetConnectionPriorityCommand {
                command_id: 3.into(),
                connection_id: 1.into(),
                priority: ConnectionPriority::High,
            }),
        ];
        let (backend, handle) =
            ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            initialized(),
            terminal(1),
        )
        .await;
        let connect: Arc<ConnectOperation> = bleng.begin_connect(10.into()).unwrap();
        let connection: ConnectionId = complete(
            &handle,
            2,
            connect.command_id(),
            connect.wait(2000),
            BleEvent::ConnectionStateChanged {
                command_id: Some(2.into()),
                connection_id: 1.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            },
            terminal(2),
        )
        .await;

        let priority: Arc<SetConnectionPriorityOperation> = bleng
            .begin_set_connection_priority(connection, ConnectionPriority::High)
            .unwrap();
        assert_eq!(priority.command_id(), 3.into());
        accepted(&handle, 3).await;
        let mut wait = Box::pin(priority.wait(2000));
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut wait)
                .await
                .is_err(),
            "the receipt must wait for the platform terminal"
        );
        // The receipt carries no value: a terminal success is the whole result.
        emit(&handle, terminal(3));
        tokio::time::timeout(Duration::from_secs(2), wait)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(handle.commands(), commands);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn remove_bond_lane_and_waiter_survive_link_loss_until_the_same_terminal() {
    use bleng::lanes::{BondProgressEnd, BondProgressStep};

    caller().block_on(async {
        for terminal_first in [false, true] {
            let connect = |command: u64, link: u64| {
                EventScenario::emit_before_return(
                    RecordedCommand::Connect(ConnectCommand {
                        auto_connect: false,
                        command_id: command.into(),
                        connection_id: link.into(),
                        peripheral_id: 10.into(),
                    }),
                    vec![
                        BleEvent::ConnectionStateChanged {
                            command_id: Some(command.into()),
                            connection_id: link.into(),
                            result: ConnectionStateResult::Ok {
                                state: ConnectionState::Connected,
                            },
                        },
                        terminal(command),
                    ],
                )
            };
            let mut evidence = vec![
                BleEvent::BondStateChanged {
                    command_id: Some(3.into()),
                    connection_id: 1.into(),
                    state: BondState::None,
                },
                terminal(3),
            ];
            if terminal_first {
                evidence.reverse();
            }
            evidence.insert(
                0,
                BleEvent::ConnectionStateChanged {
                    command_id: None,
                    connection_id: 1.into(),
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                },
            );
            let (backend, handle) = ScenarioBackend::scripted([
                EventScenario::emit_before_return(
                    initialize_command(),
                    vec![initialized(), terminal(1)],
                ),
                connect(2, 1),
                EventScenario::emit_before_return(
                    RecordedCommand::RemoveBond(RemoveBondCommand {
                        command_id: 3.into(),
                        connection_id: 1.into(),
                    }),
                    evidence,
                ),
                connect(4, 2),
            ]);
            let (bleng, _) = Bleng::open(Arc::new(backend), Duration::from_secs(2))
                .await
                .unwrap();
            let link = bleng.begin_connect_lane(10.into(), false).unwrap();
            let connection = link.operation.wait(2000).await.unwrap();
            let removal = bleng.begin_remove_bond_lane(connection).unwrap();
            let state = removal.operation.wait(2000).await.unwrap();
            assert_eq!(state, BondState::None);
            tokio::time::timeout(Duration::from_secs(2), async {
                assert_eq!(
                    link.lane.next_end().await.unwrap().reason,
                    ConnectionEndReason::Unrequested
                );
                assert_eq!(
                    removal.lane.next_state().await.unwrap(),
                    BondProgressStep::State { state, ended: true }
                );
                assert_eq!(
                    removal.lane.next_state().await.unwrap(),
                    BondProgressStep::End(BondProgressEnd::Terminal)
                );
            })
            .await
            .unwrap();
            // Reconnecting the same peripheral proves its old reservation retired.
            assert_eq!(
                bleng
                    .begin_connect(10.into())
                    .unwrap()
                    .wait(2000)
                    .await
                    .unwrap(),
                2.into()
            );
            bleng.shutdown().await.unwrap();
            assert_eq!(handle.dispose_count(), 1);
        }
    });
}

#[test]
fn bonding_waits_for_the_platform_terminal_state() {
    caller().block_on(async {
        let commands = vec![
            initialize_command(),
            RecordedCommand::Connect(ConnectCommand {
                auto_connect: false,
                command_id: 2.into(),
                connection_id: 1.into(),
                peripheral_id: 10.into(),
            }),
            RecordedCommand::CreateBond(CreateBondCommand {
                command_id: 3.into(),
                connection_id: 1.into(),
                pin: None,
            }),
        ];
        let (backend, handle) =
            ScenarioBackend::scripted(commands.clone().into_iter().map(EventScenario::accept));
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        let init: Arc<InitializeOperation> = bleng.begin_initialize().unwrap();
        complete(
            &handle,
            1,
            init.command_id(),
            init.wait(2000),
            initialized(),
            terminal(1),
        )
        .await;
        let connect: Arc<ConnectOperation> = bleng.begin_connect(10.into()).unwrap();
        let connection: ConnectionId = complete(
            &handle,
            2,
            connect.command_id(),
            connect.wait(2000),
            BleEvent::ConnectionStateChanged {
                command_id: Some(2.into()),
                connection_id: 1.into(),
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            },
            terminal(2),
        )
        .await;

        let bond: Arc<BondOperation> = bleng.begin_create_bond(connection, None).unwrap();
        assert_eq!(bond.command_id(), 3.into());
        accepted(&handle, 3).await;
        let mut wait = Box::pin(bond.wait(2000));
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut wait)
                .await
                .is_err(),
            "the receipt must wait for the platform terminal"
        );
        // `bonding` is progress, not a terminal: an interim report must not settle the waiter.
        emit(
            &handle,
            BleEvent::BondStateChanged {
                command_id: Some(3.into()),
                connection_id: 1.into(),
                state: BondState::Bonding,
            },
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut wait)
                .await
                .is_err(),
            "bonding is progress, not success evidence"
        );
        emit(
            &handle,
            BleEvent::BondStateChanged {
                command_id: Some(3.into()),
                connection_id: 1.into(),
                state: BondState::Bonded,
            },
        );
        emit(&handle, terminal(3));
        let state = tokio::time::timeout(Duration::from_secs(2), wait)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state, BondState::Bonded);
        assert_eq!(handle.commands(), commands);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn an_unsupported_connection_priority_is_a_typed_dispatch_rejection() {
    caller().block_on(async {
        let (backend, handle) = ScenarioBackend::scripted([
            EventScenario::emit_before_return(
                initialize_command(),
                vec![initialized(), terminal(1)],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::Connect(ConnectCommand {
                    auto_connect: false,
                    command_id: 2.into(),
                    connection_id: 1.into(),
                    peripheral_id: 10.into(),
                }),
                vec![
                    BleEvent::ConnectionStateChanged {
                        command_id: Some(2.into()),
                        connection_id: 1.into(),
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Connected,
                        },
                    },
                    terminal(2),
                ],
            ),
            EventScenario::reject(
                RecordedCommand::SetConnectionPriority(SetConnectionPriorityCommand {
                    command_id: 3.into(),
                    connection_id: 1.into(),
                    priority: ConnectionPriority::LowPower,
                }),
                CommandDispatchError::NotSupported {
                    detail: "CoreBluetooth does not expose connection priority".to_owned(),
                },
            ),
        ]);
        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        let connection = bleng
            .begin_connect(10.into())
            .unwrap()
            .wait(2000)
            .await
            .unwrap();

        let priority: Arc<SetConnectionPriorityOperation> = bleng
            .begin_set_connection_priority(connection, ConnectionPriority::LowPower)
            .unwrap();
        assert!(matches!(
            priority.wait(2000).await,
            Err(BlengError::DispatchRejected {
                error: CommandDispatchError::NotSupported { .. }
            })
        ));
        assert_eq!(handle.commands().len(), 3);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn foreign_error_preserves_subscription_and_refresh_excludes_it_until_disable() {
    caller().block_on(async {
        let mut discovered = database();
        discovered.connection_id = 1.into();
        discovered.gatt_session_id = 2.into();

        let (backend, handle) = ScenarioBackend::scripted([
            EventScenario::emit_before_return(
                initialize_command(),
                vec![initialized(), terminal(1)],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::Connect(ConnectCommand {
                    auto_connect: false,
                    command_id: 2.into(),
                    connection_id: 1.into(),
                    peripheral_id: 10.into(),
                }),
                vec![
                    BleEvent::ConnectionStateChanged {
                        command_id: Some(2.into()),
                        connection_id: 1.into(),
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Connected,
                        },
                    },
                    terminal(2),
                ],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                    command_id: 3.into(),
                    connection_id: 1.into(),
                    gatt_session_id: 2.into(),
                }),
                vec![
                    BleEvent::GattDiscovered {
                        command_id: 3.into(),
                        database: discovered,
                    },
                    terminal(3),
                ],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::SetNotifications(SetNotificationsCommand {
                    command_id: 4.into(),
                    connection_id: 1.into(),
                    gatt_session_id: 2.into(),
                    subscription_id: 3.into(),
                    characteristic_id: 30.into(),
                    action: NotificationAction::Enable {
                        mode: NotificationModeRequest::PlatformDefault,
                    },
                }),
                vec![
                    BleEvent::NotificationStateChanged {
                        command_id: 4.into(),
                        connection_id: 1.into(),
                        gatt_session_id: 2.into(),
                        subscription_id: 3.into(),
                        characteristic_id: 30.into(),
                        state: NotificationState::Enabled {
                            actual_mode: Some(NotificationMode::Notification),
                        },
                    },
                    terminal(4),
                ],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::SetNotifications(SetNotificationsCommand {
                    command_id: 6.into(),
                    connection_id: 1.into(),
                    gatt_session_id: 2.into(),
                    subscription_id: 3.into(),
                    characteristic_id: 30.into(),
                    action: NotificationAction::Disable,
                }),
                vec![
                    BleEvent::NotificationStateChanged {
                        command_id: 6.into(),
                        connection_id: 1.into(),
                        gatt_session_id: 2.into(),
                        subscription_id: 3.into(),
                        characteristic_id: 30.into(),
                        state: NotificationState::Disabled,
                    },
                    terminal(6),
                ],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::RefreshGattCache(RefreshGattCacheCommand {
                    command_id: 7.into(),
                    connection_id: 1.into(),
                }),
                vec![terminal(7)],
            ),
        ]);

        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        let connection = bleng
            .begin_connect(10.into())
            .unwrap()
            .wait(2000)
            .await
            .unwrap();
        let db = bleng
            .begin_discover_gatt(connection)
            .unwrap()
            .wait(2000)
            .await
            .unwrap();
        let session = db.gatt_session_id;

        let notifications = bleng
            .begin_enable_notifications_lane(
                connection,
                session,
                30.into(),
                NotificationModeRequest::PlatformDefault,
            )
            .unwrap();
        let sub = notifications.operation.wait(2000).await.unwrap();

        emit(
            &handle,
            BleEvent::ConnectionStateChanged {
                command_id: Some(99.into()),
                connection_id: connection,
                result: ConnectionStateResult::Err {
                    error: BleEventError {
                        category: BleErrorCategory::Connection,
                        message: "foreign connection error".into(),
                        platform_details: None,
                    },
                },
            },
        );
        emit(
            &handle,
            BleEvent::NotificationReceived {
                connection_id: connection,
                gatt_session_id: session,
                subscription_id: sub.subscription,
                characteristic_id: 30.into(),
                value: vec![42],
            },
        );

        // While a subscription is active, cache refresh is refused with GattBusy (cmd 5).
        let busy_refresh = bleng.begin_refresh_gatt_cache(connection).unwrap();
        assert!(matches!(
            busy_refresh.wait(2000).await,
            Err(BlengError::Busy {
                reason: BlengBusyReason::Gatt
            })
        ));

        assert!(!notifications.delivery.is_native_ended());
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), notifications.delivery.next_event())
                .await
                .unwrap(),
            Ok(bleng::lanes::NotificationEvent::Value { value: vec![42] })
        );

        bleng
            .begin_disable_notifications(connection, session, sub.subscription)
            .unwrap()
            .wait(2000)
            .await
            .unwrap();

        bleng
            .begin_refresh_gatt_cache(connection)
            .unwrap()
            .wait(2000)
            .await
            .unwrap();

        // Without rediscovering, the old session must immediately fail with GattNotReady (cmd 8).
        let stale_read = bleng
            .begin_read_characteristic(connection, session, 30.into())
            .unwrap();
        assert!(matches!(
            stale_read.wait(2000).await,
            Err(BlengError::NotReady {
                reason: BlengNotReadyReason::GattNotReady
            })
        ));

        assert_eq!(handle.commands().len(), 6);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn foreign_disconnect_cannot_end_a_live_lane_before_its_own_disconnect() {
    caller().block_on(async {
        let disconnected = |command: u64| BleEvent::ConnectionStateChanged {
            command_id: Some(command.into()),
            connection_id: 1.into(),
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        };
        let (backend, handle) = ScenarioBackend::scripted([
            EventScenario::emit_before_return(
                initialize_command(),
                vec![initialized(), terminal(1)],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::Connect(ConnectCommand {
                    auto_connect: false,
                    command_id: 2.into(),
                    connection_id: 1.into(),
                    peripheral_id: 10.into(),
                }),
                vec![connected(), terminal(2)],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::Disconnect(DisconnectCommand {
                    command_id: 3.into(),
                    connection_id: 1.into(),
                }),
                vec![disconnected(3), terminal(3)],
            ),
        ]);
        let (bleng, _) = Bleng::open(Arc::new(backend), Duration::from_secs(2))
            .await
            .unwrap();
        let handoff = bleng.begin_connect_lane(10.into(), false).unwrap();
        let connection = handoff.operation.wait(2000).await.unwrap();
        emit(&handle, disconnected(99));
        // The actor processes the foreign callback before admitting our disconnect.
        bleng
            .begin_disconnect(connection)
            .unwrap()
            .wait(2000)
            .await
            .unwrap();
        let end = tokio::time::timeout(Duration::from_secs(2), handoff.lane.next_end())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(end.reason, ConnectionEndReason::Requested);
        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn rejected_or_failed_disconnect_does_not_attribute_later_passive_loss_as_requested() {
    caller().block_on(async {
        let (backend, handle) = ScenarioBackend::scripted([
            EventScenario::emit_before_return(
                initialize_command(),
                vec![initialized(), terminal(1)],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::Connect(ConnectCommand {
                    auto_connect: false,
                    command_id: 2.into(),
                    connection_id: 1.into(),
                    peripheral_id: 10.into(),
                }),
                vec![
                    BleEvent::ConnectionStateChanged {
                        command_id: Some(2.into()),
                        connection_id: 1.into(),
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Connected,
                        },
                    },
                    terminal(2),
                ],
            ),
            EventScenario::reject(
                RecordedCommand::Disconnect(DisconnectCommand {
                    command_id: 3.into(),
                    connection_id: 1.into(),
                }),
                CommandDispatchError::InvalidState {
                    detail: "transient disconnect rejection".into(),
                },
            ),
            EventScenario::emit_before_return(
                RecordedCommand::Disconnect(DisconnectCommand {
                    command_id: 4.into(),
                    connection_id: 1.into(),
                }),
                vec![BleEvent::CommandCompleted {
                    command_id: 4.into(),
                    error: Some(BleEventError {
                        category: BleErrorCategory::Connection,
                        message: "disconnect command failed while link stayed up".into(),
                        platform_details: None,
                    }),
                }],
            ),
        ]);

        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();

        let connect_handoff = bleng.begin_connect_lane(10.into(), false).unwrap();
        let connection = connect_handoff.operation.wait(2000).await.unwrap();

        assert!(matches!(
            bleng.begin_disconnect(connection).unwrap().wait(2000).await,
            Err(BlengError::DispatchRejected { .. })
        ));
        assert!(matches!(
            bleng.begin_disconnect(connection).unwrap().wait(2000).await,
            Err(BlengError::Operation { .. })
        ));

        // Unsolicited link drop must still report Unrequested, not Requested.
        emit(
            &handle,
            BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id: connection,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
            },
        );

        let end = tokio::time::timeout(Duration::from_secs(2), connect_handoff.lane.next_end())
            .await
            .expect("connection lane must observe passive disconnect")
            .unwrap();
        assert_eq!(end.reason, ConnectionEndReason::Unrequested);

        bleng.shutdown().await.unwrap();
    });
}

#[test]
fn bond_and_notification_lanes_wake_immediately_on_start_failure_without_hanging() {
    use bleng::lanes::{BondProgressEnd, BondProgressStep, NotificationDeliveryError};

    caller().block_on(async {
        let mut discovered = database();
        discovered.connection_id = 1.into();
        discovered.gatt_session_id = 2.into();

        let (backend, _handle) = ScenarioBackend::scripted([
            EventScenario::emit_before_return(
                initialize_command(),
                vec![initialized(), terminal(1)],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::Connect(ConnectCommand {
                    auto_connect: false,
                    command_id: 2.into(),
                    connection_id: 1.into(),
                    peripheral_id: 10.into(),
                }),
                vec![
                    BleEvent::ConnectionStateChanged {
                        command_id: Some(2.into()),
                        connection_id: 1.into(),
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Connected,
                        },
                    },
                    terminal(2),
                ],
            ),
            EventScenario::emit_before_return(
                RecordedCommand::DiscoverGatt(DiscoverGattCommand {
                    command_id: 3.into(),
                    connection_id: 1.into(),
                    gatt_session_id: 2.into(),
                }),
                vec![
                    BleEvent::GattDiscovered {
                        command_id: 3.into(),
                        database: discovered,
                    },
                    terminal(3),
                ],
            ),
            EventScenario::reject(
                RecordedCommand::CreateBond(CreateBondCommand {
                    command_id: 4.into(),
                    connection_id: 1.into(),
                    pin: None,
                }),
                CommandDispatchError::NotSupported {
                    detail: "CoreBluetooth does not expose programmatic bonding".into(),
                },
            ),
            EventScenario::emit_before_return(
                RecordedCommand::SetNotifications(SetNotificationsCommand {
                    command_id: 6.into(),
                    connection_id: 1.into(),
                    gatt_session_id: 2.into(),
                    subscription_id: 3.into(),
                    characteristic_id: 30.into(),
                    action: NotificationAction::Enable {
                        mode: NotificationModeRequest::PlatformDefault,
                    },
                }),
                vec![BleEvent::CommandCompleted {
                    command_id: 6.into(),
                    error: Some(BleEventError {
                        category: BleErrorCategory::Gatt,
                        message: "CCCD write rejected".into(),
                        platform_details: None,
                    }),
                }],
            ),
        ]);

        let bleng = Bleng::new().unwrap();
        bleng.assemble_backend(Arc::new(backend)).await.unwrap();
        bleng.begin_initialize().unwrap().wait(2000).await.unwrap();
        let connection = bleng
            .begin_connect(10.into())
            .unwrap()
            .wait(2000)
            .await
            .unwrap();
        let db = bleng
            .begin_discover_gatt(connection)
            .unwrap()
            .wait(2000)
            .await
            .unwrap();

        // 1. Dispatch-rejected bond wakes `next_state` immediately with `StartFailed`.
        let bond = bleng.begin_create_bond_lane(connection, None).unwrap();
        let step = tokio::time::timeout(Duration::from_millis(500), bond.lane.next_state())
            .await
            .expect("bond progress lane must wake on dispatch rejection")
            .unwrap();
        assert_eq!(step, BondProgressStep::End(BondProgressEnd::StartFailed));
        assert!(matches!(
            bond.operation.wait(2000).await,
            Err(BlengError::DispatchRejected { .. })
        ));

        // 2. Admission-rejected notification enable (cmd 5, stale session) wakes `next_event`.
        let bad_notif = bleng
            .begin_enable_notifications_lane(
                connection,
                999.into(),
                30.into(),
                NotificationModeRequest::PlatformDefault,
            )
            .unwrap();
        let err = tokio::time::timeout(Duration::from_millis(500), bad_notif.delivery.next_event())
            .await
            .expect("notification lane must wake on admission failure");
        assert_eq!(err, Err(NotificationDeliveryError::StartFailed));

        // 3. Native terminal-failed notification enable (cmd 6) wakes `next_event`.
        let failed_notif = bleng
            .begin_enable_notifications_lane(
                connection,
                db.gatt_session_id,
                30.into(),
                NotificationModeRequest::PlatformDefault,
            )
            .unwrap();
        let err = tokio::time::timeout(
            Duration::from_millis(500),
            failed_notif.delivery.next_event(),
        )
        .await
        .expect("notification lane must wake on CCCD terminal failure");
        assert_eq!(err, Err(NotificationDeliveryError::StartFailed));

        bleng.shutdown().await.unwrap();
    });
}
