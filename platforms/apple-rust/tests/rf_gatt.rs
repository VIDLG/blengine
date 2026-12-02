//! A real-fixture GATT sequence for the Rust Apple backend.
//!
//! It drives the canonical engine through the nRF52840 multifunction fixture: scan by service,
//! connect, discover, read the read-only characteristic, write with response and read it back,
//! subscribe to a notifying characteristic, read RSSI and query the MTU, then disconnect.
//!
//! Ignored by default: it needs the DK powered with the multifunction image and a one-time privacy
//! grant for the test binary. Run it with
//! `pixi run cargo test -p blehub-apple --test rf_gatt -- --ignored --nocapture`.

#![cfg(target_vendor = "apple")]

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use blehub::{
    AdapterState, BleEvent, BleEventSink, BleHub, CommandId, ConnectionId, ConnectionState,
    ConnectionStateResult, DeviceQueryKind, DiscoverGattCommand, EventSinkError, GattDatabase,
    GattSessionId, InitializeCommand, MtuCommand, NotificationAction, NotificationMode,
    NotificationModeRequest, NotificationState, QueryDevicesCommand, ReadCharacteristicCommand,
    ReadRssiCommand, ScanOptions, ScanSessionId, SetNotificationsCommand, StartScanCommand,
    StopScanCommand, WriteCharacteristicCommand, WriteType,
};
use blehub_apple::AppleBackend;

const FIXTURE_SERVICES: [&str; 2] = [
    "fd600000-0000-4000-8000-000000000000",
    "fd700000-0000-4000-8000-000000000000",
];
const NAME_PREFIX: &str = "BleHubMultiRf";
const READ_ONLY_UUID: &str = "fff30000-0000-4000-8000-000000000000";
const READ_WRITE_UUID: &str = "fff10000-0000-4000-8000-000000000000";
const UPDATES_UUID: &str = "fff20000-0000-4000-8000-000000000000";

struct ChannelSink {
    sender: Mutex<mpsc::Sender<BleEvent>>,
}

impl BleEventSink for ChannelSink {
    fn on_event(&self, event: BleEvent) -> Result<(), EventSinkError> {
        let _ = self
            .sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .send(event);
        Ok(())
    }
}

struct Events {
    receiver: mpsc::Receiver<BleEvent>,
}

impl Events {
    fn wait(
        &self,
        timeout: Duration,
        mut predicate: impl FnMut(&BleEvent) -> bool,
    ) -> Option<BleEvent> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match self.receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(event) => {
                    if predicate(&event) {
                        return Some(event);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    }
}

/// The fixture only writes its notification value after the host declares the subscription as
/// enabled, and it records `value-applied` when the ATT write left the peer. The directory is
/// created by the `just apple rust-backend-gatt` recipe; a manual run must point at one.
fn coordination_directory() -> std::path::PathBuf {
    let path = std::env::var("BLEHUB_NRF_COORDINATION").unwrap_or_else(|_| {
        panic!(
            "BLEHUB_NRF_COORDINATION must name the fixture coordination directory; \
             run `pixi run just apple rust-backend-gatt`"
        )
    });
    std::path::PathBuf::from(path)
}

fn uuid(value: &str) -> blehub::BluetoothUuid {
    blehub::BluetoothUuid {
        value: value.to_owned(),
    }
}

#[test]
#[ignore = "needs the nRF52840 multifunction fixture and a human-granted privacy permission"]
fn drives_the_multifunction_fixture() {
    let (sender, receiver) = mpsc::channel();
    let backend = AppleBackend::new().expect("the process must not already own a backend");
    let hub = BleHub::new(
        Arc::new(backend),
        Arc::new(ChannelSink {
            sender: Mutex::new(sender),
        }),
    )
    .expect("assemble the canonical hub around the Rust Apple backend");
    let events = Events { receiver };

    hub.initialize(InitializeCommand {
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
    hub.start_scan(StartScanCommand {
        command_id: CommandId { value: 3 },
        scan_session_id: scan_session,
        options: ScanOptions {
            name_prefix: Some(NAME_PREFIX.to_owned()),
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
    hub.stop_scan(StopScanCommand {
        command_id: CommandId { value: 4 },
        scan_session_id: scan_session,
    })
    .expect("stop scan");

    let connection = ConnectionId { value: 5 };
    hub.connect(blehub::ConnectCommand {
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
    hub.discover_gatt(DiscoverGattCommand {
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
    // CoreBluetooth also discovers the mandatory GAP service; the fixture is the one whose
    // primary service carries the canonical multifunction UUID.
    let fixture_service = services
        .iter()
        .find(|service| FIXTURE_SERVICES.contains(&service.uuid.value.as_str()))
        .map(|service| service.uuid.value.clone())
        .expect("the fixture's primary service");

    let find = |uuid: &str| {
        characteristics
            .iter()
            .find(|characteristic| characteristic.uuid.value == uuid)
            .map(|characteristic| characteristic.id)
            .unwrap_or_else(|| panic!("the fixture exposes {uuid}"))
    };
    let read_only = find(READ_ONLY_UUID);
    let read_write = find(READ_WRITE_UUID);
    let updates = find(UPDATES_UUID);

    hub.read_characteristic(ReadCharacteristicCommand {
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
    assert_eq!(value, b"BleHub");

    let echo = vec![0x5a_u8];
    hub.write_characteristic(WriteCharacteristicCommand {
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

    hub.read_characteristic(ReadCharacteristicCommand {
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

    hub.set_notifications(SetNotificationsCommand {
        command_id: CommandId { value: 12 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        subscription_id: blehub::SubscriptionId { value: 13 },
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

    let coordination = coordination_directory();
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

    hub.read_rssi(ReadRssiCommand {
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

    hub.mtu(MtuCommand {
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

    hub.query_devices(QueryDevicesCommand {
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
    hub.disconnect(blehub::DisconnectCommand {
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

    hub.dispose().expect("dispose");
    println!("disposed");
}
