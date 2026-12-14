//! A real-fixture GATT sequence for the Rust Apple backend.
//!
//! It drives the canonical engine through the nRF52840 multifunction fixture: scan by service,
//! connect, discover, read the read-only characteristic, write with response and read it back,
//! subscribe to a notifying characteristic, read RSSI and query the MTU, then disconnect.
//!
//! Ignored by default: it needs the DK powered with the multifunction image and a one-time privacy
//! grant for the test binary. Run it with
//! `pixi run cargo test -p bleng-backend-apple --test rf_gatt -- --ignored --nocapture`.

#![cfg(target_vendor = "apple")]

mod common;

use std::time::Duration;

use bleng_backend_apple::AppleBackend;
use bleng_core::{
    AdapterState, BleEvent, CommandId, ConnectionId, ConnectionState, ConnectionStateResult,
    DeviceQueryKind, DiscoverGattCommand, GattDatabase, GattSessionId, InitializeCommand,
    MtuCommand, NotificationAction, NotificationMode, NotificationModeRequest, NotificationState,
    QueryDevicesCommand, ReadCharacteristicCommand, ReadRssiCommand, ScanOptions, ScanSessionId,
    SetNotificationsCommand, StartScanCommand, StopScanCommand, WriteCharacteristicCommand,
    WriteType,
};

fn uuid(value: &str) -> bleng_core::BluetoothUuid {
    bleng_core::BluetoothUuid {
        value: value.to_owned(),
    }
}

#[test]
#[ignore = "needs the nRF52840 multifunction fixture and a human-granted privacy permission"]
fn drives_the_multifunction_fixture() {
    let backend = AppleBackend::new().expect("the process must not already own a backend");
    let (gate, events) = common::assemble(backend);

    gate.dispatch(InitializeCommand {
        command_id: CommandId { value: 1 },
    })
    .expect("initialize");
    let snapshot = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::AdapterSnapshotChanged { .. })
        })
        .expect("adapter snapshot");
    let BleEvent::AdapterSnapshotChanged { snapshot, .. } = snapshot else {
        unreachable!()
    };
    println!("adapter={:?}", snapshot.state);
    assert_eq!(snapshot.state, AdapterState::PoweredOn);

    let scan_session = ScanSessionId { value: 2 };
    gate.dispatch(StartScanCommand {
        command_id: CommandId { value: 3 },
        scan_session_id: scan_session,
        options: ScanOptions {
            name_prefix: Some(common::NAME_PREFIX.to_owned()),
            ..ScanOptions::default()
        },
    })
    .expect("start scan");

    let advertisement = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::AdvertisementObserved { .. })
        })
        .expect("the fixture advertisement");
    let BleEvent::AdvertisementObserved { advertisement } = advertisement else {
        unreachable!()
    };
    println!(
        "fixture name={:?} rssi={:?} services={:?}",
        advertisement.local_name, advertisement.rssi, advertisement.advertised_services
    );
    let peripheral_id = advertisement.peripheral_id;
    gate.dispatch(StopScanCommand {
        command_id: CommandId { value: 4 },
        scan_session_id: scan_session,
    })
    .expect("stop scan");

    let connection = ConnectionId { value: 5 };
    gate.dispatch(bleng_core::ConnectCommand {
        command_id: CommandId { value: 6 },
        connection_id: connection,
        peripheral_id,
        auto_connect: false,
    })
    .expect("connect");
    let connected = events
        .wait(Duration::from_secs(25), |event| {
            matches!(
                event,
                BleEvent::ConnectionStateChanged {
                    connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Connected,
                    },
                    ..
                } if *connection_id == connection
            )
        })
        .expect("connection established");
    println!("connected: {connected:?}");

    let gatt_session = GattSessionId { value: 7 };
    gate.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 8 },
        connection_id: connection,
        gatt_session_id: gatt_session,
    })
    .expect("discover GATT");
    let discovered = events
        .wait(Duration::from_secs(25), |event| {
            matches!(event, BleEvent::GattDiscovered { .. })
        })
        .expect("GATT discovery");
    let BleEvent::GattDiscovered { database, .. } = discovered else {
        unreachable!()
    };
    let GattDatabase { services, .. } = &database;
    let characteristics: Vec<_> = services
        .iter()
        .flat_map(|service| service.characteristics.iter())
        .collect();
    println!(
        "services={} characteristics={:?}",
        services.len(),
        characteristics
            .iter()
            .map(|characteristic| characteristic.uuid.value.as_str())
            .collect::<Vec<_>>()
    );
    assert!(characteristics.len() >= 5);
    let fixture_service = services
        .iter()
        .find(|service| common::FIXTURE_SERVICES.contains(&service.uuid.value.as_str()))
        .map(|service| service.uuid.value.clone())
        .expect("the fixture's primary service");

    let find = |uuid: &str| {
        characteristics
            .iter()
            .find(|characteristic| characteristic.uuid.value == uuid)
            .map(|characteristic| characteristic.id)
            .unwrap_or_else(|| panic!("the fixture exposes {uuid}"))
    };
    let read_only = find(common::READ_ONLY_UUID);
    let read_write = find(common::READ_WRITE_UUID);
    let updates = find(common::UPDATES_UUID);

    gate.dispatch(ReadCharacteristicCommand {
        command_id: CommandId { value: 9 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: read_only,
    })
    .expect("read the read-only characteristic");
    let read = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::CharacteristicRead { .. })
        })
        .expect("read result");
    let BleEvent::CharacteristicRead { value, .. } = read else {
        unreachable!()
    };
    println!("read-only={value:02x?}");
    assert_eq!(value, b"READ_1");

    let echo = vec![0x5a_u8];
    gate.dispatch(WriteCharacteristicCommand {
        command_id: CommandId { value: 10 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: read_write,
        value: echo.clone(),
        write_type: WriteType::WithResponse,
    })
    .expect("write with response");
    events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::CharacteristicWritten { .. })
        })
        .expect("write receipt");

    gate.dispatch(ReadCharacteristicCommand {
        command_id: CommandId { value: 11 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: read_write,
    })
    .expect("read back");
    let read_back = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::CharacteristicRead { .. })
        })
        .expect("read-back result");
    let BleEvent::CharacteristicRead { value, .. } = read_back else {
        unreachable!()
    };
    println!("read-back={value:02x?}");
    assert_eq!(value, echo);

    gate.dispatch(SetNotificationsCommand {
        command_id: CommandId { value: 12 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        subscription_id: bleng_core::SubscriptionId { value: 13 },
        characteristic_id: updates,
        action: NotificationAction::Enable {
            mode: NotificationModeRequest::PlatformDefault,
        },
    })
    .expect("subscribe");
    let subscribed = events
        .wait(Duration::from_secs(20), |event| {
            matches!(
                event,
                BleEvent::NotificationStateChanged {
                    state: NotificationState::Enabled {
                        actual_mode: Some(NotificationMode::Notification),
                    },
                    ..
                }
            )
        })
        .expect("subscription enabled");
    println!("subscription: {subscribed:?}");

    let coordination = common::coordination_directory(
        "pixi run cargo test -p bleng-backend-apple --test rf_gatt -- --ignored --nocapture",
    );
    std::fs::write(coordination.join("subscription-enabled"), "ready\n")
        .expect("declare the subscription enabled to the fixture");
    let notification = events
        .wait(Duration::from_secs(30), |event| {
            matches!(event, BleEvent::NotificationReceived { .. })
        })
        .expect("the fixture notification");
    assert!(
        coordination.join("value-applied").is_file(),
        "the fixture did not record that its ATT write left the peer"
    );
    let BleEvent::NotificationReceived { value, .. } = notification else {
        unreachable!()
    };
    println!("notification={value:02x?}");
    assert_eq!(value, vec![0xef]);

    gate.dispatch(ReadRssiCommand {
        command_id: CommandId { value: 14 },
        connection_id: connection,
    })
    .expect("read RSSI");
    let rssi = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::RssiRead { .. })
        })
        .expect("RSSI result");
    println!("rssi={rssi:?}");

    gate.dispatch(MtuCommand {
        command_id: CommandId { value: 15 },
        connection_id: connection,
        request: None,
    })
    .expect("query MTU");
    let mtu = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::MtuRead { .. })
        })
        .expect("MTU result");
    println!("mtu={mtu:?}");

    gate.dispatch(QueryDevicesCommand {
        command_id: CommandId { value: 16 },
        kind: DeviceQueryKind::Connected,
        service_uuids: vec![uuid(&fixture_service)],
    })
    .expect("query connected devices");
    let listed = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::DevicesListed { .. })
        })
        .expect("connected inventory");
    let BleEvent::DevicesListed { devices, .. } = listed else {
        unreachable!()
    };
    println!("connected inventory={devices:?}");

    println!("disconnecting");
    gate.dispatch(bleng_core::DisconnectCommand {
        command_id: CommandId { value: 17 },
        connection_id: connection,
    })
    .expect("disconnect");
    println!("disconnect accepted");
    events
        .wait(Duration::from_secs(20), |event| {
            matches!(
                event,
                BleEvent::ConnectionStateChanged {
                    connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                    ..
                } if *connection_id == connection
            )
        })
        .expect("disconnected");
    println!("disconnected");

    gate.dispose().expect("dispose");
    println!("disposed");
}
