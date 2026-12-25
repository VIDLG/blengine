use bleng_core::{
    AdapterSnapshot, AdapterState, AuthorizationState, BleErrorCategory, ConnectCommand,
    ConnectionId, ConnectionState, ConnectionStateResult, DisconnectCommand, DiscoverGattCommand,
    GattCharacteristicId, GattSessionId, InitializeCommand, NotificationAction, NotificationMode,
    NotificationModeRequest, NotificationState, PeripheralId, ReadCharacteristicCommand,
    ReadRssiCommand, ScanOptions, ScanSessionId, SetNotificationsCommand, StartScanCommand,
    StopScanCommand, SubscriptionId, WriteCharacteristicCommand, WriteType,
};

use super::*;
use crate::duplicate_gatt_database_fixture;

fn assert_successful_completion(command: RecordedCommand, domain_event: BleEvent) {
    let command_id = command.command_id();
    let mut tracker = BackendConformanceTracker::default();
    tracker.begin_dispatch(command);
    tracker.finish_dispatch(command_id, true);
    tracker.record_event_attempt(&domain_event);
    tracker.record_event_attempt(&BleEvent::CommandCompleted {
        command_id,
        error: None,
    });
    tracker.finish_completion(command_id, CompletionExpectation::SucceededWithDomain);
    assert_eq!(tracker.violations(), &[]);
}

fn connection_commands() -> [RecordedCommand; 2] {
    let command_id = CommandId { value: 1 };
    let connection_id = ConnectionId { value: 2 };
    [
        RecordedCommand::Connect(ConnectCommand {
            auto_connect: false,
            command_id,
            connection_id,
            peripheral_id: PeripheralId { value: 3 },
        }),
        RecordedCommand::Disconnect(DisconnectCommand {
            command_id,
            connection_id,
        }),
    ]
}

fn connection_event(command: &RecordedCommand, state: ConnectionState) -> BleEvent {
    let connection_id = match command {
        RecordedCommand::Connect(command) => command.connection_id,
        RecordedCommand::Disconnect(command) => command.connection_id,
        _ => unreachable!(),
    };
    BleEvent::ConnectionStateChanged {
        command_id: Some(command.command_id()),
        connection_id,
        result: ConnectionStateResult::Ok { state },
    }
}

#[test]
fn connection_progress_before_success_preserves_one_final_domain() {
    for (command, progress, final_state) in [
        (
            connection_commands()[0].clone(),
            ConnectionState::Connecting,
            ConnectionState::Connected,
        ),
        (
            connection_commands()[1].clone(),
            ConnectionState::Disconnecting,
            ConnectionState::Disconnected,
        ),
    ] {
        let command_id = command.command_id();
        let mut tracker = BackendConformanceTracker::default();
        tracker.begin_dispatch(command.clone());
        tracker.record_event_attempt(&connection_event(&command, progress));
        tracker.finish_dispatch(command_id, true);
        tracker.record_event_attempt(&connection_event(&command, final_state));
        tracker.record_event_attempt(&BleEvent::CommandCompleted {
            command_id,
            error: None,
        });
        tracker.finish_completion(command_id, CompletionExpectation::SucceededWithDomain);
        assert_eq!(tracker.violations(), &[], "{command:?}");
    }
}

fn assert_connection_success_rejects_states(command: RecordedCommand, states: &[ConnectionState]) {
    for &state in states {
        let command_id = command.command_id();
        let mut tracker = BackendConformanceTracker::default();
        tracker.begin_dispatch(command.clone());
        tracker.finish_dispatch(command_id, true);
        tracker.record_event_attempt(&connection_event(&command, state));
        tracker.record_event_attempt(&BleEvent::CommandCompleted {
            command_id,
            error: None,
        });
        tracker.finish_completion(command_id, CompletionExpectation::SucceededWithDomain);
        assert!(
            tracker
                .violations()
                .contains(&BackendContractViolation::MissingDomainEventAttempt {
                    command_id,
                    operation: CommandKind::of(&command),
                }),
            "{command:?} must not complete successfully with only {state:?}: {:?}",
            tracker.violations()
        );
    }
}

#[test]
fn connect_success_requires_connected_final_state() {
    assert_connection_success_rejects_states(
        connection_commands()[0].clone(),
        &[
            ConnectionState::Connecting,
            ConnectionState::Disconnected,
            ConnectionState::Disconnecting,
        ],
    );
}

#[test]
fn disconnect_success_requires_disconnected_final_state() {
    assert_connection_success_rejects_states(
        connection_commands()[1].clone(),
        &[
            ConnectionState::Disconnecting,
            ConnectionState::Connected,
            ConnectionState::Connecting,
        ],
    );
}

#[test]
fn connection_progress_before_failure_preserves_failure_state_and_error_checks() {
    for (command, progress) in [
        (
            connection_commands()[0].clone(),
            ConnectionState::Connecting,
        ),
        (
            connection_commands()[1].clone(),
            ConnectionState::Disconnecting,
        ),
    ] {
        for mismatch in [false, true] {
            let command_id = command.command_id();
            let error = BleEventError {
                category: BleErrorCategory::Connection,
                message: "connection failed".to_owned(),
                platform_details: None,
            };
            let mut tracker = BackendConformanceTracker::default();
            tracker.begin_dispatch(command.clone());
            tracker.finish_dispatch(command_id, true);
            tracker.record_event_attempt(&connection_event(&command, progress));
            let mut failure = connection_event(&command, progress);
            let BleEvent::ConnectionStateChanged { result, .. } = &mut failure else {
                unreachable!();
            };
            *result = ConnectionStateResult::Err {
                error: error.clone(),
            };
            tracker.record_event_attempt(&failure);
            tracker.record_event_attempt(&BleEvent::CommandCompleted {
                command_id,
                error: Some(if mismatch {
                    BleEventError {
                        message: "different error".to_owned(),
                        ..error
                    }
                } else {
                    error
                }),
            });
            tracker.finish_completion(command_id, CompletionExpectation::Failed);
            let expected = if mismatch {
                vec![BackendContractViolation::FailureEventErrorMismatch { command_id }]
            } else {
                Vec::new()
            };
            assert_eq!(tracker.violations(), expected, "{command:?}");
        }
    }
}

#[test]
fn connection_progress_still_violates_dispatch_rejection_and_terminal_order() {
    for (command, progress) in [
        (
            connection_commands()[0].clone(),
            ConnectionState::Connecting,
        ),
        (
            connection_commands()[1].clone(),
            ConnectionState::Disconnecting,
        ),
    ] {
        let command_id = command.command_id();
        let event = connection_event(&command, progress);
        let mut rejected = BackendConformanceTracker::default();
        rejected.begin_dispatch(command.clone());
        rejected.record_event_attempt(&event);
        rejected.finish_dispatch(command_id, false);
        rejected.record_event_attempt(&event);
        assert_eq!(
            rejected.violations(),
            &[
                BackendContractViolation::EventEmissionBeforeDispatchRejection {
                    operation: CommandKind::of(&command),
                    emitted_event_count: 1,
                },
                BackendContractViolation::EventAfterDispatchRejection { command_id },
            ]
        );

        let mut completed = BackendConformanceTracker::default();
        completed.begin_dispatch(command);
        completed.finish_dispatch(command_id, true);
        completed.record_event_attempt(&BleEvent::CommandCompleted {
            command_id,
            error: None,
        });
        completed.record_event_attempt(&event);
        assert_eq!(
            completed.violations(),
            &[BackendContractViolation::EventAfterTerminalAttempt { command_id }]
        );
    }
}

#[test]
fn every_command_kind_has_a_typed_success_domain_event_mapping() {
    let connection_id = ConnectionId { value: 20 };
    let gatt_session_id = GattSessionId { value: 30 };
    let characteristic_id = GattCharacteristicId { value: 40 };
    let subscription_id = SubscriptionId { value: 50 };

    assert_successful_completion(
        RecordedCommand::Initialize(InitializeCommand {
            command_id: CommandId { value: 1 },
        }),
        BleEvent::AdapterSnapshotChanged {
            command_id: Some(CommandId { value: 1 }),
            snapshot: AdapterSnapshot {
                state: AdapterState::PoweredOn,
                scan_authorization: AuthorizationState::Authorized,
                connection_authorization: AuthorizationState::Authorized,
                name: None,
            },
        },
    );
    assert_successful_completion(
        RecordedCommand::StartScan(StartScanCommand {
            command_id: CommandId { value: 2 },
            scan_session_id: ScanSessionId { value: 10 },
            options: ScanOptions::default(),
        }),
        BleEvent::ScanStarted {
            command_id: CommandId { value: 2 },
            scan_id: ScanSessionId { value: 10 },
        },
    );
    assert_successful_completion(
        RecordedCommand::StopScan(StopScanCommand {
            command_id: CommandId { value: 3 },
            scan_session_id: ScanSessionId { value: 10 },
        }),
        BleEvent::ScanStopped {
            scan_id: ScanSessionId { value: 10 },
            result: ScanStopResult::Ok {
                reason: ScanStopReason::Requested {
                    command_id: CommandId { value: 3 },
                },
            },
        },
    );
    assert_successful_completion(
        RecordedCommand::Connect(ConnectCommand {
            auto_connect: false,
            command_id: CommandId { value: 4 },
            connection_id,
            peripheral_id: PeripheralId { value: 21 },
        }),
        BleEvent::ConnectionStateChanged {
            command_id: Some(CommandId { value: 4 }),
            connection_id,
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Connected,
            },
        },
    );
    assert_successful_completion(
        RecordedCommand::Disconnect(DisconnectCommand {
            command_id: CommandId { value: 5 },
            connection_id,
        }),
        BleEvent::ConnectionStateChanged {
            command_id: Some(CommandId { value: 5 }),
            connection_id,
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        },
    );

    let mut database = duplicate_gatt_database_fixture();
    database.connection_id = connection_id;
    database.gatt_session_id = gatt_session_id;
    assert_successful_completion(
        RecordedCommand::DiscoverGatt(DiscoverGattCommand {
            command_id: CommandId { value: 6 },
            connection_id,
            gatt_session_id,
        }),
        BleEvent::GattDiscovered {
            command_id: CommandId { value: 6 },
            database,
        },
    );
    assert_successful_completion(
        RecordedCommand::ReadCharacteristic(ReadCharacteristicCommand {
            command_id: CommandId { value: 7 },
            connection_id,
            gatt_session_id,
            characteristic_id,
        }),
        BleEvent::CharacteristicRead {
            command_id: CommandId { value: 7 },
            connection_id,
            gatt_session_id,
            characteristic_id,
            value: vec![1],
        },
    );
    assert_successful_completion(
        RecordedCommand::WriteCharacteristic(WriteCharacteristicCommand {
            command_id: CommandId { value: 8 },
            connection_id,
            gatt_session_id,
            characteristic_id,
            value: vec![2],
            write_type: WriteType::WithoutResponse,
        }),
        BleEvent::CharacteristicWritten {
            command_id: CommandId { value: 8 },
            connection_id,
            gatt_session_id,
            characteristic_id,
        },
    );
    assert_successful_completion(
        RecordedCommand::SetNotifications(SetNotificationsCommand {
            command_id: CommandId { value: 9 },
            connection_id,
            gatt_session_id,
            subscription_id,
            characteristic_id,
            action: NotificationAction::Enable {
                mode: NotificationModeRequest::RequireNotification,
            },
        }),
        BleEvent::NotificationStateChanged {
            command_id: CommandId { value: 9 },
            connection_id,
            gatt_session_id,
            subscription_id,
            characteristic_id,
            state: NotificationState::Enabled {
                actual_mode: Some(NotificationMode::Notification),
            },
        },
    );
    assert_successful_completion(
        RecordedCommand::ReadRssi(ReadRssiCommand {
            command_id: CommandId { value: 10 },
            connection_id,
        }),
        BleEvent::RssiRead {
            command_id: CommandId { value: 10 },
            connection_id,
            rssi: -42,
        },
    );
}

#[test]
fn duplicate_domain_attempt_is_rejected_even_with_one_terminal() {
    let command_id = CommandId { value: 1 };
    let scan_id = ScanSessionId { value: 2 };
    let command = RecordedCommand::StartScan(StartScanCommand {
        command_id,
        scan_session_id: scan_id,
        options: ScanOptions::default(),
    });
    let domain = BleEvent::ScanStarted {
        command_id,
        scan_id,
    };
    let mut tracker = BackendConformanceTracker::default();
    tracker.begin_dispatch(command);
    tracker.finish_dispatch(command_id, true);
    tracker.record_event_attempt(&domain);
    tracker.record_event_attempt(&domain);
    tracker.record_event_attempt(&BleEvent::CommandCompleted {
        command_id,
        error: None,
    });

    tracker.finish_completion(command_id, CompletionExpectation::SucceededWithDomain);

    assert_eq!(
        tracker.violations(),
        &[BackendContractViolation::DuplicateDomainEventAttempt {
            command_id,
            operation: CommandKind::StartScan,
            attempt_count: 2,
        }]
    );
}

#[test]
fn successful_domain_data_cannot_precede_a_failed_terminal() {
    let command_id = CommandId { value: 1 };
    let connection_id = ConnectionId { value: 2 };
    let gatt_session_id = GattSessionId { value: 3 };
    let characteristic_id = GattCharacteristicId { value: 4 };
    let command = RecordedCommand::ReadCharacteristic(ReadCharacteristicCommand {
        command_id,
        connection_id,
        gatt_session_id,
        characteristic_id,
    });
    let mut tracker = BackendConformanceTracker::default();
    tracker.begin_dispatch(command);
    tracker.finish_dispatch(command_id, true);
    tracker.record_event_attempt(&BleEvent::CharacteristicRead {
        command_id,
        connection_id,
        gatt_session_id,
        characteristic_id,
        value: vec![1],
    });
    tracker.record_event_attempt(&BleEvent::CommandCompleted {
        command_id,
        error: Some(BleEventError {
            category: BleErrorCategory::Gatt,
            message: "late failure".to_owned(),
            platform_details: None,
        }),
    });

    tracker.finish_completion(command_id, CompletionExpectation::Failed);

    assert_eq!(
        tracker.violations(),
        &[
            BackendContractViolation::UnexpectedDomainEventBeforeFailure {
                command_id,
                operation: CommandKind::ReadCharacteristic,
            }
        ]
    );
}

#[test]
fn failure_state_and_terminal_must_reuse_the_same_error() {
    let command_id = CommandId { value: 1 };
    let connection_id = ConnectionId { value: 2 };
    let state_error = BleEventError {
        category: BleErrorCategory::Connection,
        message: "state failure".to_owned(),
        platform_details: None,
    };
    let terminal_error = BleEventError {
        message: "terminal failure".to_owned(),
        ..state_error.clone()
    };
    let command = RecordedCommand::Connect(ConnectCommand {
        auto_connect: false,
        command_id,
        connection_id,
        peripheral_id: PeripheralId { value: 3 },
    });
    let mut tracker = BackendConformanceTracker::default();
    tracker.begin_dispatch(command);
    tracker.finish_dispatch(command_id, true);
    tracker.record_event_attempt(&BleEvent::ConnectionStateChanged {
        command_id: Some(command_id),
        connection_id,
        result: ConnectionStateResult::Err { error: state_error },
    });
    tracker.record_event_attempt(&BleEvent::CommandCompleted {
        command_id,
        error: Some(terminal_error),
    });

    tracker.finish_completion(command_id, CompletionExpectation::Failed);

    assert_eq!(
        tracker.violations(),
        &[BackendContractViolation::FailureEventErrorMismatch { command_id }]
    );
}

#[test]
fn strict_notification_request_rejects_a_different_actual_mode() {
    let command_id = CommandId { value: 1 };
    let connection_id = ConnectionId { value: 2 };
    let gatt_session_id = GattSessionId { value: 3 };
    let subscription_id = SubscriptionId { value: 4 };
    let characteristic_id = GattCharacteristicId { value: 5 };
    let command = RecordedCommand::SetNotifications(SetNotificationsCommand {
        command_id,
        connection_id,
        gatt_session_id,
        subscription_id,
        characteristic_id,
        action: NotificationAction::Enable {
            mode: NotificationModeRequest::RequireIndication,
        },
    });
    let mut tracker = BackendConformanceTracker::default();
    tracker.begin_dispatch(command);
    tracker.finish_dispatch(command_id, true);
    tracker.record_event_attempt(&BleEvent::NotificationStateChanged {
        command_id,
        connection_id,
        gatt_session_id,
        subscription_id,
        characteristic_id,
        state: NotificationState::Enabled {
            actual_mode: Some(NotificationMode::Notification),
        },
    });

    assert_eq!(
        tracker.violations(),
        &[BackendContractViolation::CommandEventMismatch {
            command_id,
            operation: CommandKind::SetNotifications,
            event: CommandEventKind::NotificationStateChanged,
        }]
    );
}

#[test]
fn query_devices_and_adopt_platform_match_their_domain_events() {
    use bleng_core::{AdoptPlatformCommand, DeviceQueryKind, QueryDevicesCommand};

    let mut tracker = BackendConformanceTracker::default();
    let query_id = CommandId { value: 1 };
    tracker.begin_dispatch(RecordedCommand::QueryDevices(QueryDevicesCommand {
        command_id: query_id,
        kind: DeviceQueryKind::Connected,
        service_uuids: Vec::new(),
    }));
    tracker.finish_dispatch(query_id, true);
    tracker.record_event_attempt(&BleEvent::DevicesListed {
        command_id: query_id,
        devices: Vec::new(),
    });
    tracker.record_event_attempt(&BleEvent::CommandCompleted {
        command_id: query_id,
        error: None,
    });

    let adopt_id = CommandId { value: 2 };
    tracker.begin_dispatch(RecordedCommand::AdoptPlatform(AdoptPlatformCommand {
        command_id: adopt_id,
        platform_id: "AA:BB:CC:DD:EE:FF".to_owned(),
    }));
    tracker.finish_dispatch(adopt_id, true);
    tracker.record_event_attempt(&BleEvent::PlatformPeerAdopted {
        command_id: adopt_id,
        peripheral_id: PeripheralId { value: 9 },
    });
    tracker.record_event_attempt(&BleEvent::CommandCompleted {
        command_id: adopt_id,
        error: None,
    });

    assert!(
        tracker.violations().is_empty(),
        "QueryDevices and AdoptPlatform domain events must not raise CommandEventMismatch: {:?}",
        tracker.violations()
    );
}
