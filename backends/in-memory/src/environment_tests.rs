use std::sync::{Mutex, mpsc};

use bleng_core::{BackendGate, BleEventSink, CommandId, ConnectionId, EventSinkError, WriteType};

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
    let hub = BackendGate::new(backend, Arc::new(Collector(Mutex::new(tx)))).unwrap();

    let connect_1 = CommandId { value: 1 };
    let conn_1 = ConnectionId { value: 10 };
    hub.dispatch(ConnectCommand {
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
    hub.dispatch(ConnectCommand {
        command_id: connect_2,
        connection_id: conn_2,
        peripheral_id: PeripheralId {
            value: SECOND_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();

    hub.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 21 },
        connection_id: conn_1,
        gatt_session_id: GattSessionId { value: 1 },
    })
    .unwrap();

    hub.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 22 },
        connection_id: conn_2,
        gatt_session_id: GattSessionId { value: 2 },
    })
    .unwrap();

    hub.dispatch(WriteCharacteristicCommand {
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

    hub.dispatch(ReadCharacteristicCommand {
        command_id: CommandId { value: 4 },
        connection_id: conn_2,
        gatt_session_id: GattSessionId { value: 2 },
        characteristic_id: GattCharacteristicId {
            value: FAKE_CHARACTERISTIC_ID,
        },
    })
    .unwrap();

    hub.dispatch(DisconnectCommand {
        command_id: CommandId { value: 5 },
        connection_id: conn_2,
    })
    .unwrap();

    hub.dispatch(QueryDevicesCommand {
        command_id: CommandId { value: 6 },
        kind: DeviceQueryKind::Connected,
        service_uuids: Vec::new(),
    })
    .unwrap();

    drop(hub);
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
    let hub = BackendGate::new(backend.clone(), Arc::new(Collector(Mutex::new(tx)))).unwrap();

    let inert: HashMap<_, _> = backend.active_resource_counts().into_iter().collect();
    assert_eq!(inert.get("callbacks"), Some(&0));

    hub.dispatch(InitializeCommand {
        command_id: CommandId { value: 76 },
    })
    .unwrap();

    let connect_cmd = CommandId { value: 77 };
    let conn_id = ConnectionId { value: 88 };
    hub.dispatch(ConnectCommand {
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

    let outcome = hub.cancel_operation(connect_cmd).unwrap();
    assert_eq!(outcome, CancelOutcome::Requested);

    drop(hub);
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
fn cancel_recently_completed_command_reports_already_terminal() {
    let (tx, _rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let hub = BackendGate::new(backend, Arc::new(Collector(Mutex::new(tx)))).unwrap();

    let init_cmd = CommandId { value: 1 };
    hub.dispatch(InitializeCommand {
        command_id: init_cmd,
    })
    .unwrap();

    assert_eq!(
        hub.cancel_operation(init_cmd).unwrap(),
        CancelOutcome::AlreadyTerminal
    );
    assert_eq!(
        hub.cancel_operation(CommandId { value: 999 }).unwrap(),
        CancelOutcome::NotInFlight
    );
}

#[test]
fn refresh_gatt_cache_invalidates_session_and_rejects_stale_gatt_operations() {
    let (tx, _rx) = mpsc::channel();
    let backend = Arc::new(FakeBackend::new());
    let hub = BackendGate::new(backend, Arc::new(Collector(Mutex::new(tx)))).unwrap();

    let conn = ConnectionId { value: 10 };
    let session = GattSessionId { value: 1 };
    hub.dispatch(ConnectCommand {
        command_id: CommandId { value: 1 },
        connection_id: conn,
        peripheral_id: PeripheralId {
            value: FAKE_PERIPHERAL_ID,
        },
        auto_connect: false,
    })
    .unwrap();
    hub.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 2 },
        connection_id: conn,
        gatt_session_id: session,
    })
    .unwrap();
    hub.dispatch(RefreshGattCacheCommand {
        command_id: CommandId { value: 3 },
        connection_id: conn,
    })
    .unwrap();

    assert!(matches!(
        hub.dispatch(ReadCharacteristicCommand {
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
        hub.dispatch(WriteCharacteristicCommand {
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
        hub.dispatch(ReadDescriptorCommand {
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
        hub.dispatch(WriteDescriptorCommand {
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
        hub.dispatch(SetNotificationsCommand {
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
