use std::collections::HashMap;
use std::sync::{Mutex, mpsc};

use bleng_core::{
    BackendGate, BleEventSink, CommandId, ConnectionId, EventSinkError, GattCharacteristicId,
    GattDescriptorId, GattSessionId, WriteType,
};

use super::*;

struct Collector(Mutex<mpsc::Sender<BleEvent>>);

impl BleEventSink for Collector {
    fn on_event(&self, event: BleEvent) -> Result<(), EventSinkError> {
        let _ = self.0.lock().unwrap().send(event);
        Ok(())
    }
}

#[test]
fn concurrent_links_keep_isolated_gatt_values_and_inventory_state() {
    let (tx, rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let gate = BackendGate::new(backend, Arc::new(Collector(Mutex::new(tx)))).unwrap();

    let connect_1 = CommandId { value: 1 };
    let conn_1 = ConnectionId { value: 10 };
    gate.dispatch(ConnectCommand {
        command_id: connect_1,
        connection_id: conn_1,
        peripheral_id: PeripheralId {
            value: FAKE_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();

    let connect_2 = CommandId { value: 2 };
    let conn_2 = ConnectionId { value: 20 };
    gate.dispatch(ConnectCommand {
        command_id: connect_2,
        connection_id: conn_2,
        peripheral_id: PeripheralId {
            value: SECOND_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();

    gate.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 21 },
        connection_id: conn_1,
        gatt_session_id: GattSessionId { value: 1 },
    })
    .unwrap();

    gate.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 22 },
        connection_id: conn_2,
        gatt_session_id: GattSessionId { value: 2 },
    })
    .unwrap();

    gate.dispatch(WriteCharacteristicCommand {
        command_id: CommandId { value: 3 },
        connection_id: conn_1,
        gatt_session_id: GattSessionId { value: 1 },
        characteristic_id: GattCharacteristicId {
            value: FAKE_CHARACTERISTIC_ID,
        },
        value: b"link-one".to_vec(),
        write_type: WriteType::WithResponse,
    })
    .unwrap();

    gate.dispatch(ReadCharacteristicCommand {
        command_id: CommandId { value: 4 },
        connection_id: conn_2,
        gatt_session_id: GattSessionId { value: 2 },
        characteristic_id: GattCharacteristicId {
            value: FAKE_CHARACTERISTIC_ID,
        },
    })
    .unwrap();

    gate.dispatch(DisconnectCommand {
        command_id: CommandId { value: 5 },
        connection_id: conn_2,
    })
    .unwrap();

    gate.dispatch(QueryDevicesCommand {
        command_id: CommandId { value: 6 },
        kind: DeviceQueryKind::Connected,
        service_uuids: Vec::new(),
    })
    .unwrap();

    drop(gate);
    let events: Vec<_> = rx.try_iter().collect();

    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CharacteristicRead {
            command_id: CommandId { value: 4 },
            value,
            ..
        } if value == FAKE_INITIAL_VALUE
    )));

    let connected = events.iter().find_map(|event| match event {
        BleEvent::DevicesListed {
            command_id: CommandId { value: 6 },
            devices,
        } => Some(devices),
        _ => None,
    });
    let connected = connected.expect("connected query event");
    assert_eq!(connected.len(), 1);
    assert_eq!(connected[0].key, FAKE_PERIPHERAL_ID.to_string());
}

#[test]
fn cancel_blocked_connect_emits_connection_error_and_resource_counts_zero_on_dispose() {
    let (tx, rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let gate = BackendGate::new(backend.clone(), Arc::new(Collector(Mutex::new(tx)))).unwrap();

    let inert: HashMap<_, _> = backend.active_resource_counts().into_iter().collect();
    assert_eq!(inert.get("callbacks"), Some(&0));

    gate.dispatch(InitializeCommand {
        command_id: CommandId { value: 76 },
    })
    .unwrap();

    let connect_cmd = CommandId { value: 77 };
    let conn_id = ConnectionId { value: 88 };
    gate.dispatch(ConnectCommand {
        command_id: connect_cmd,
        connection_id: conn_id,
        peripheral_id: PeripheralId {
            value: BLOCKED_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();

    let before: HashMap<_, _> = backend.active_resource_counts().into_iter().collect();
    assert_eq!(before.get("callbacks"), Some(&1));
    assert_eq!(before.get("pending_io"), Some(&1));

    let outcome = gate.cancel_operation(connect_cmd).unwrap();
    assert_eq!(outcome, CancelOutcome::Requested);

    drop(gate);
    let after: HashMap<_, _> = backend.active_resource_counts().into_iter().collect();
    assert_eq!(after.get("callbacks"), Some(&0));
    assert_eq!(after.get("connections"), Some(&0));
    assert_eq!(after.get("pending_io"), Some(&0));

    let events: Vec<_> = rx.try_iter().collect();
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::ConnectionStateChanged {
            command_id: Some(cmd),
            connection_id,
            result: ConnectionStateResult::Err { error },
        } if *cmd == connect_cmd && *connection_id == conn_id && error.category == BleErrorCategory::Cancelled
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BleEvent::CommandCompleted {
            command_id,
            error: Some(error),
        } if *command_id == connect_cmd && error.category == BleErrorCategory::Cancelled
    )));
}

#[test]
fn direct_admission_keeps_held_reads_and_subscription_ownership_exclusive() {
    check_subscription_admission(bleng_core::ValueCallbackMode::Exclusive);
    check_subscription_admission(bleng_core::ValueCallbackMode::IndependentSnapshots);
}

fn check_subscription_admission(mode: bleng_core::ValueCallbackMode) {
    let (tx, rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::with_value_callbacks(mode));
    let gate = BackendGate::new(backend.clone(), Arc::new(Collector(Mutex::new(tx)))).unwrap();
    let connection_id = ConnectionId { value: 10 };
    let gatt_session_id = GattSessionId { value: 5 };
    let characteristic_id = GattCharacteristicId {
        value: FAKE_CHARACTERISTIC_ID,
    };
    let subscription_id = bleng_core::SubscriptionId { value: 3 };
    gate.dispatch(ConnectCommand {
        command_id: CommandId { value: 1 },
        connection_id,
        peripheral_id: PeripheralId {
            value: FAKE_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();
    gate.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 2 },
        connection_id,
        gatt_session_id,
    })
    .unwrap();
    let read = |value| ReadCharacteristicCommand {
        command_id: CommandId { value },
        connection_id,
        gatt_session_id,
        characteristic_id,
    };
    let enable = |value| SetNotificationsCommand {
        command_id: CommandId { value },
        connection_id,
        gatt_session_id,
        characteristic_id,
        subscription_id,
        action: NotificationAction::Enable {
            mode: NotificationModeRequest::PlatformDefault,
        },
    };
    let disable = |value| SetNotificationsCommand {
        action: NotificationAction::Disable,
        ..enable(value)
    };
    let reject = |command: BleCommand| {
        assert!(matches!(
            gate.dispatch(command),
            Err(CommandDispatchError::InvalidState { .. })
        ));
        assert!(rx.try_recv().is_err());
    };
    rx.try_iter().for_each(drop);
    backend.hold_next_read();
    gate.dispatch(read(3)).unwrap();
    reject(enable(4).into());
    assert_eq!(
        gate.cancel_operation(read(3).command_id).unwrap(),
        CancelOutcome::Requested
    );
    rx.try_iter().for_each(drop);
    reject(disable(5).into());
    gate.dispatch(enable(6)).unwrap();
    assert_eq!(rx.try_iter().count(), 3);
    reject(enable(7).into());
    reject(
        SetNotificationsCommand {
            subscription_id: bleng_core::SubscriptionId { value: 4 },
            ..disable(8)
        }
        .into(),
    );
    backend.hold_next_read();
    match mode {
        bleng_core::ValueCallbackMode::Exclusive => reject(read(9).into()),
        bleng_core::ValueCallbackMode::IndependentSnapshots => {
            gate.dispatch(read(9)).unwrap();
            reject(disable(14).into());
            assert_eq!(
                gate.cancel_operation(read(9).command_id).unwrap(),
                CancelOutcome::Requested
            );
            rx.try_iter().for_each(drop);
            backend.hold_next_read();
        }
    }
    gate.dispatch(WriteCharacteristicCommand {
        command_id: CommandId { value: 10 },
        connection_id,
        gatt_session_id,
        characteristic_id,
        value: vec![42],
        write_type: WriteType::WithResponse,
    })
    .unwrap();
    gate.dispatch(disable(11)).unwrap();
    assert_eq!(rx.try_iter().count(), 4);
    reject(disable(12).into());
    gate.dispatch(read(13)).unwrap();
    assert!(
        rx.try_recv().is_err(),
        "rejection must preserve hold_next_read"
    );
    assert_eq!(
        gate.cancel_operation(read(13).command_id).unwrap(),
        CancelOutcome::Requested
    );
}

#[test]
fn cancel_recently_completed_command_reports_already_terminal() {
    let (tx, _rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let gate = BackendGate::new(backend, Arc::new(Collector(Mutex::new(tx)))).unwrap();

    let init_cmd = CommandId { value: 1 };
    gate.dispatch(InitializeCommand {
        command_id: init_cmd,
    })
    .unwrap();

    assert_eq!(
        gate.cancel_operation(init_cmd).unwrap(),
        CancelOutcome::AlreadyTerminal
    );
    assert_eq!(
        gate.cancel_operation(CommandId { value: 999 }).unwrap(),
        CancelOutcome::NotInFlight
    );
}

#[test]
fn refresh_gatt_cache_invalidates_session_and_rejects_stale_gatt_operations() {
    let (tx, _rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let gate = BackendGate::new(backend, Arc::new(Collector(Mutex::new(tx)))).unwrap();

    let conn = ConnectionId { value: 10 };
    let session = GattSessionId { value: 1 };
    gate.dispatch(ConnectCommand {
        command_id: CommandId { value: 1 },
        connection_id: conn,
        peripheral_id: PeripheralId {
            value: FAKE_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();
    gate.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 2 },
        connection_id: conn,
        gatt_session_id: session,
    })
    .unwrap();
    gate.dispatch(RefreshGattCacheCommand {
        command_id: CommandId { value: 3 },
        connection_id: conn,
    })
    .unwrap();

    assert!(matches!(
        gate.dispatch(ReadCharacteristicCommand {
            command_id: CommandId { value: 4 },
            connection_id: conn,
            gatt_session_id: session,
            characteristic_id: GattCharacteristicId {
                value: FAKE_CHARACTERISTIC_ID,
            },
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(matches!(
        gate.dispatch(WriteCharacteristicCommand {
            command_id: CommandId { value: 5 },
            connection_id: conn,
            gatt_session_id: session,
            characteristic_id: GattCharacteristicId {
                value: FAKE_CHARACTERISTIC_ID,
            },
            value: vec![1],
            write_type: WriteType::WithResponse,
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(matches!(
        gate.dispatch(ReadDescriptorCommand {
            command_id: CommandId { value: 6 },
            connection_id: conn,
            gatt_session_id: session,
            characteristic_id: GattCharacteristicId {
                value: FAKE_CHARACTERISTIC_ID,
            },
            descriptor_id: GattDescriptorId {
                value: FAKE_DESCRIPTOR_ID,
            },
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(matches!(
        gate.dispatch(WriteDescriptorCommand {
            command_id: CommandId { value: 7 },
            connection_id: conn,
            gatt_session_id: session,
            characteristic_id: GattCharacteristicId {
                value: FAKE_CHARACTERISTIC_ID,
            },
            descriptor_id: GattDescriptorId {
                value: FAKE_DESCRIPTOR_ID,
            },
            value: vec![1, 0],
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(matches!(
        gate.dispatch(SetNotificationsCommand {
            command_id: CommandId { value: 8 },
            connection_id: conn,
            gatt_session_id: session,
            characteristic_id: GattCharacteristicId {
                value: FAKE_CHARACTERISTIC_ID,
            },
            subscription_id: bleng_core::SubscriptionId { value: 1 },
            action: NotificationAction::Enable {
                mode: NotificationModeRequest::PlatformDefault,
            },
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
}

#[test]
fn refresh_gatt_cache_retires_held_read_before_invalidation_and_zeros_pending_io() {
    let (tx, rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let gate = BackendGate::new(backend.clone(), Arc::new(Collector(Mutex::new(tx)))).unwrap();
    let conn = ConnectionId { value: 10 };
    let session = GattSessionId { value: 1 };
    gate.dispatch(ConnectCommand {
        command_id: CommandId { value: 1 },
        connection_id: conn,
        peripheral_id: PeripheralId {
            value: FAKE_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();
    gate.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 2 },
        connection_id: conn,
        gatt_session_id: session,
    })
    .unwrap();
    rx.try_iter().for_each(drop);

    backend.hold_next_read();
    let read_cmd = CommandId { value: 3 };
    gate.dispatch(ReadCharacteristicCommand {
        command_id: read_cmd,
        connection_id: conn,
        gatt_session_id: session,
        characteristic_id: GattCharacteristicId {
            value: FAKE_CHARACTERISTIC_ID,
        },
    })
    .unwrap();
    let before: HashMap<_, _> = backend.active_resource_counts().into_iter().collect();
    assert_eq!(before.get("pending_io"), Some(&1));

    gate.dispatch(RefreshGattCacheCommand {
        command_id: CommandId { value: 4 },
        connection_id: conn,
    })
    .unwrap();
    let after: HashMap<_, _> = backend.active_resource_counts().into_iter().collect();
    assert_eq!(after.get("pending_io"), Some(&0));

    let events: Vec<_> = rx.try_iter().collect();
    let abort_pos = events
        .iter()
        .position(|evt| {
            matches!(
                evt,
                BleEvent::CommandCompleted {
                    command_id,
                    error: Some(err),
                } if *command_id == read_cmd && err.category == BleErrorCategory::OperationAborted
            )
        })
        .expect("held read must abort before GattInvalidated");
    let invalid_pos = events
        .iter()
        .position(|evt| {
            matches!(
                evt,
                BleEvent::GattInvalidated {
                    connection_id,
                    gatt_session_id,
                } if *connection_id == conn && *gatt_session_id == session
            )
        })
        .expect("GattInvalidated must follow");
    assert!(abort_pos < invalid_pos);
}

#[test]
fn link_and_descriptor_commands_reject_unknown_connections_and_attributes() {
    let (tx, _rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let gate = BackendGate::new(backend, Arc::new(Collector(Mutex::new(tx)))).unwrap();
    let missing_conn = ConnectionId { value: 999 };
    assert!(matches!(
        gate.dispatch(CreateBondCommand {
            command_id: CommandId { value: 1 },
            connection_id: missing_conn,
            pin: None,
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(matches!(
        gate.dispatch(ReadRssiCommand {
            command_id: CommandId { value: 2 },
            connection_id: missing_conn,
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    let conn = ConnectionId { value: 10 };
    let session = GattSessionId { value: 1 };
    gate.dispatch(ConnectCommand {
        command_id: CommandId { value: 3 },
        connection_id: conn,
        peripheral_id: PeripheralId {
            value: FAKE_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();
    gate.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 4 },
        connection_id: conn,
        gatt_session_id: session,
    })
    .unwrap();
    assert!(matches!(
        gate.dispatch(ReadDescriptorCommand {
            command_id: CommandId { value: 5 },
            connection_id: conn,
            gatt_session_id: session,
            characteristic_id: GattCharacteristicId {
                value: FAKE_CHARACTERISTIC_ID,
            },
            descriptor_id: GattDescriptorId { value: 999 },
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
    assert!(matches!(
        gate.dispatch(WriteDescriptorCommand {
            command_id: CommandId { value: 6 },
            connection_id: conn,
            gatt_session_id: session,
            characteristic_id: GattCharacteristicId { value: 999 },
            descriptor_id: GattDescriptorId {
                value: FAKE_DESCRIPTOR_ID,
            },
            value: vec![1, 0],
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
}

#[test]
fn debug_formatting_redacts_bond_pin_in_core_commands() {
    let cmd = CreateBondCommand {
        command_id: CommandId { value: 1 },
        connection_id: ConnectionId { value: 2 },
        pin: Some("654321".to_owned()),
    };
    let rendered = format!("{cmd:?}");
    assert!(!rendered.contains("654321"), "raw PIN leaked: {rendered}");
    assert!(rendered.contains("<redacted>"));
}

#[test]
fn connect_rejects_duplicate_connection_id_while_blocked_connect_is_pending() {
    let (tx, _rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let gate = BackendGate::new(backend, Arc::new(Collector(Mutex::new(tx)))).unwrap();
    let conn = ConnectionId { value: 77 };
    gate.dispatch(ConnectCommand {
        command_id: CommandId { value: 1 },
        connection_id: conn,
        peripheral_id: PeripheralId {
            value: BLOCKED_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();
    assert!(matches!(
        gate.dispatch(ConnectCommand {
            command_id: CommandId { value: 2 },
            connection_id: conn,
            peripheral_id: PeripheralId {
                value: FAKE_PERIPHERAL_ID,
            },
            auto_connect: false,
        }),
        Err(CommandDispatchError::InvalidState { .. })
    ));
}
