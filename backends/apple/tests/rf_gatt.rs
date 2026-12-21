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
#[path = "common/held.rs"]
mod held;
#[path = "common/service_changed.rs"]
mod service_changed;
#[path = "common/stream.rs"]
mod stream;

use std::path::Path;
use std::time::{Duration, Instant};

use bleng_backend_apple::AppleBackend;
use bleng_core::{
    AdapterState, BackendGate, BleCommand, BleErrorCategory, BleEvent, CommandId, ConnectionId,
    ConnectionState, ConnectionStateResult, DeviceQueryKind, DiscoverGattCommand, GattDatabase,
    GattSessionId, InitializeCommand, MtuCommand, NotificationAction, NotificationMode,
    NotificationModeRequest, NotificationState, QueryDevicesCommand, ReadCharacteristicCommand,
    ReadRssiCommand, ScanOptions, ScanSessionId, SetNotificationsCommand, StartScanCommand,
    StopScanCommand, WriteCharacteristicCommand, WriteType,
};

fn uuid(value: &str) -> bleng_core::BluetoothUuid {
    bleng_core::BluetoothUuid {
        value: value.to_owned(),
    }
}

struct Parity<'a> {
    directory: &'a Path,
    session: String,
    gate: &'a BackendGate,
    events: &'a common::Events,
}

impl Parity<'_> {
    fn reject(&self, step: &str, command: impl Into<BleCommand>) {
        let command = command.into();
        let id = command.command_id();
        common::publish(self.directory, step, &self.session);
        common::wait_for_marker(
            self.directory,
            &format!("{step}-armed"),
            &self.session,
            Duration::from_secs(8),
        );
        self.gate
            .dispatch(command)
            .expect("submit the bound operation");
        let terminal = self.events.wait(Duration::from_secs(10), |event| {
            event.command_id() == Some(id)
        });
        let Some(BleEvent::CommandCompleted {
            error: Some(error), ..
        }) = terminal
        else {
            panic!("{step} did not return the expected ATT failure: {terminal:?}");
        };
        assert_eq!(error.category, BleErrorCategory::Gatt);
        assert_eq!(
            error
                .platform_details
                .as_ref()
                .and_then(|detail| detail.att_code),
            Some(14)
        );
        common::publish(self.directory, &format!("{step}-rejected"), &self.session);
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

    let coordination = common::coordination_directory("the Apple GATT fixture driver");
    let parity = std::env::var_os("BLENG_RF_PARITY").map(|_| Parity {
        directory: &coordination,
        session: std::env::var("BLENG_RF_SESSION").expect("frozen session"),
        gate: &gate,
        events: &events,
    });
    let held_target = parity
        .as_ref()
        .and_then(|_| std::env::var_os("BLENG_RF_HELD_TARGET"));
    let commit_write = held_target.as_deref() == Some(held::COMMIT_WRITE.as_ref());
    let service = parity
        .as_ref()
        .map(|_| uuid(&std::env::var("BLENG_RF_SERVICE").expect("frozen service")));
    let exact_name = parity
        .as_ref()
        .map(|_| std::env::var("BLENG_RF_NAME").expect("frozen name"));
    let scan_session = ScanSessionId { value: 2 };
    gate.dispatch(StartScanCommand {
        command_id: CommandId { value: 3 },
        scan_session_id: scan_session,
        options: ScanOptions {
            name_prefix: parity.is_none().then(|| common::NAME_PREFIX.to_owned()),
            exact_name: exact_name.clone(),
            service_uuids: service.iter().cloned().collect(),
            ..ScanOptions::default()
        },
    })
    .expect("start scan");

    let advertisement = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::AdvertisementObserved { advertisement }
                if advertisement.scan_session_id == scan_session
                    && exact_name.as_ref().is_none_or(|name| advertisement.local_name.as_ref() == Some(name))
                    && service.as_ref().is_none_or(|id| advertisement.advertised_services.contains(id)))
        })
        .expect("the fixture advertisement");
    let BleEvent::AdvertisementObserved { advertisement } = advertisement else {
        unreachable!()
    };
    if !commit_write {
        println!(
            "fixture name={:?} rssi={:?} services={:?}",
            advertisement.local_name, advertisement.rssi, advertisement.advertised_services
        );
    }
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
    if !commit_write {
        println!("connected: {connected:?}");
    }

    if let (Some(run), Some(service)) = (&parity, &service)
        && let Some(change) = std::env::var_os("BLENG_RF_CHANGE_UUID")
        && std::env::var_os("BLENG_RF_STREAM").is_none()
    {
        service_changed::verify(
            run,
            connection,
            service,
            change.to_str().expect("BLENG_RF_CHANGE_UUID must be UTF-8"),
        );
        return disconnect(&gate, &events, connection, parity.as_ref());
    }

    let gatt_session = GattSessionId { value: 7 };
    let discover = DiscoverGattCommand {
        command_id: CommandId { value: 8 },
        connection_id: connection,
        gatt_session_id: gatt_session,
    };
    gate.dispatch(discover).expect("discover GATT");
    let discovered = events
        .wait(Duration::from_secs(25), |event| {
            matches!(event, BleEvent::GattDiscovered { .. })
        })
        .expect("GATT discovery");
    let BleEvent::GattDiscovered {
        command_id,
        database,
    } = discovered
    else {
        unreachable!()
    };
    assert_eq!(database.connection_id, connection);
    assert_eq!(database.gatt_session_id, gatt_session);
    let GattDatabase { services, .. } = &database;
    let mut matches = services.iter().filter(|item| {
        common::FIXTURE_SERVICES.contains(&item.uuid.value.as_str())
            && service
                .as_ref()
                .is_none_or(|expected| item.uuid == *expected)
    });
    let fixture = matches.next().expect("the fixture's primary service");
    assert!(matches.next().is_none(), "ambiguous fixture service");
    let characteristics = &fixture.characteristics;
    if !commit_write {
        println!(
            "services={} characteristics={:?}",
            services.len(),
            characteristics
                .iter()
                .map(|characteristic| characteristic.uuid.value.as_str())
                .collect::<Vec<_>>()
        );
    }
    assert!(characteristics.len() >= 5);
    let fixture_service = fixture.uuid.value.clone();

    let find = |uuid: &str| {
        characteristics
            .iter()
            .find(|characteristic| characteristic.uuid.value == uuid)
            .map(|characteristic| characteristic.id)
            .unwrap_or_else(|| {
                if commit_write {
                    panic!("missing frozen characteristic");
                }
                panic!("the fixture exposes {uuid}")
            })
    };
    let role = |key, default: &str| {
        if parity.is_some() {
            find(&std::env::var(key).expect("frozen characteristic"))
        } else {
            find(default)
        }
    };
    let read_only = role("BLENG_RF_READ_ONLY", common::READ_ONLY_UUID);
    let read_write = role("BLENG_RF_READ_WRITE", common::READ_WRITE_UUID);
    let updates = role("BLENG_RF_UPDATES", common::UPDATES_UUID);
    if let Some(run) = &parity
        && let Ok(mode) = std::env::var("BLENG_RF_STREAM")
    {
        let target = if mode == "indication" {
            find(&std::env::var("BLENG_RF_INDICATIONS").expect("indication role"))
        } else {
            updates
        };
        stream::receive(run, connection, gatt_session, target, read_only, &mode);
        return disconnect(&gate, &events, connection, parity.as_ref());
    }
    if let Some(run) = &parity
        && let Some(target) = held_target
        && std::env::var_os("BLENG_RF_READ_ONCE").is_none()
    {
        assert_eq!(connected.command_id(), Some(CommandId { value: 6 }));
        assert_eq!(command_id, discover.command_id);
        let target = target.to_str().expect("BLENG_RF_HELD_TARGET must be UTF-8");
        let subscription = if target.ends_with("-indication") {
            find(&std::env::var("BLENG_RF_INDICATIONS").expect("indication role"))
        } else {
            updates
        };
        held::verify(run, discover, read_write, subscription, target);
        return disconnect(&gate, &events, connection, parity.as_ref());
    }
    let subscribe = SetNotificationsCommand {
        command_id: CommandId { value: 12 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        subscription_id: bleng_core::SubscriptionId { value: 13 },
        characteristic_id: updates,
        action: NotificationAction::Enable {
            mode: NotificationModeRequest::PlatformDefault,
        },
    };

    gate.dispatch(ReadCharacteristicCommand {
        command_id: CommandId { value: 9 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: read_only,
    })
    .expect("read the read-only characteristic");
    let read = events
        .wait(Duration::from_secs(20), |event| {
            matches!(
                event,
                BleEvent::CharacteristicRead {
                    command_id: CommandId { value: 9 },
                    connection_id,
                    gatt_session_id,
                    characteristic_id,
                    ..
                } if *connection_id == connection
                    && *gatt_session_id == gatt_session
                    && *characteristic_id == read_only
            )
        })
        .expect("read result");
    let BleEvent::CharacteristicRead { value, .. } = read else {
        unreachable!()
    };
    println!("read-only={value:02x?}");
    if let Some(run) = &parity {
        assert_eq!(
            value,
            std::fs::read(coordination.join("expected-read")).unwrap()
        );
        if std::env::var_os("BLENG_RF_READ_ONCE").is_some() {
            let wait_for_exit = std::env::var("BLENG_RF_WAIT_OWNER_EXIT").as_deref() == Ok("1");
            if wait_for_exit {
                assert!(!coordination.join("owner-exited").try_exists().unwrap());
            }
            common::publish(&coordination, "read-verified", &run.session);
            if wait_for_exit {
                common::wait_for_marker(
                    &coordination,
                    "owner-exited",
                    &run.session,
                    Duration::from_secs(10),
                );
                println!("owner-exited");
                if std::env::var("BLENG_RF_WAIT_EXPIRY").as_deref() == Ok("1") {
                    return wait_for_expiry(run, connection);
                }
            }
            return disconnect(&gate, &events, connection, parity.as_ref());
        }
    } else {
        assert_eq!(value, b"READ_1");
    }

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
    if let Some(run) = &parity {
        run.reject(
            "reject-write",
            WriteCharacteristicCommand {
                command_id: CommandId { value: 20 },
                connection_id: connection,
                gatt_session_id: gatt_session,
                characteristic_id: read_write,
                value: std::fs::read(coordination.join("requested-write")).unwrap(),
                write_type: WriteType::WithResponse,
            },
        );
        gate.dispatch(ReadCharacteristicCommand {
            command_id: CommandId { value: 21 },
            connection_id: connection,
            gatt_session_id: gatt_session,
            characteristic_id: read_write,
        })
        .unwrap();
        let read = events.wait(Duration::from_secs(8), |event| matches!(event, BleEvent::CharacteristicRead { command_id, .. } if command_id.value == 21));
        assert!(
            matches!(read, Some(BleEvent::CharacteristicRead { value, characteristic_id, .. }) if value == echo && characteristic_id == read_write)
        );
        run.reject(
            "reject-read",
            ReadCharacteristicCommand {
                command_id: CommandId { value: 22 },
                connection_id: connection,
                gatt_session_id: gatt_session,
                characteristic_id: read_only,
            },
        );
        run.reject(
            "reject-enable",
            SetNotificationsCommand {
                command_id: CommandId { value: 23 },
                subscription_id: bleng_core::SubscriptionId { value: 24 },
                ..subscribe
            },
        );
    }

    gate.dispatch(subscribe).expect("subscribe");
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

    let applied = coordination.join("value-applied");
    assert!(
        !applied.try_exists().expect("check fixture marker"),
        "stale fixture marker"
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let marker = parity.as_ref().map_or("ready\n", |p| p.session.as_str());
    common::publish(&coordination, "subscription-enabled", marker);
    let notification = events
        .wait(
            deadline.saturating_duration_since(Instant::now()),
            |event| matches!(event, BleEvent::NotificationReceived { connection_id, gatt_session_id, subscription_id, characteristic_id, .. } if *connection_id == connection && *gatt_session_id == gatt_session && *subscription_id == subscribe.subscription_id && *characteristic_id == updates),
        )
        .expect("the fixture notification");
    // RF delivery may beat the fixture's independent UART completion receipt.
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "missing fixture value-applied receipt"
        );
        match std::fs::read(&applied) {
            Ok(data) if data == marker.as_bytes() => break,
            Ok(data) if data.is_empty() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            other => panic!("invalid fixture value-applied receipt: {other:?}"),
        }
        std::thread::sleep(remaining.min(Duration::from_millis(20)));
    }
    let BleEvent::NotificationReceived { value, .. } = notification else {
        unreachable!()
    };
    println!("notification={value:02x?}");
    if let Some(run) = &parity {
        let expected = std::fs::read(coordination.join("expected-notification")).unwrap();
        assert_eq!(value, expected);
        run.reject(
            "reject-disable",
            SetNotificationsCommand {
                command_id: CommandId { value: 25 },
                action: NotificationAction::Disable,
                ..subscribe
            },
        );
        let indicate = find(&std::env::var("BLENG_RF_INDICATIONS").expect("indication role"));
        let id = bleng_core::SubscriptionId { value: 27 };
        gate.dispatch(SetNotificationsCommand {
            command_id: CommandId { value: 26 },
            connection_id: connection,
            gatt_session_id: gatt_session,
            subscription_id: id,
            characteristic_id: indicate,
            action: NotificationAction::Enable {
                mode: NotificationModeRequest::RequireIndication,
            },
        })
        .expect("enable indications");
        events.wait(Duration::from_secs(8), |event| matches!(event, BleEvent::NotificationStateChanged {
            subscription_id, state: NotificationState::Enabled { actual_mode: Some(NotificationMode::Indication) }, ..
        } if *subscription_id == id)).expect("indication enabled");
        common::publish(&coordination, "indication-enabled", marker);
        let indication = events.wait(Duration::from_secs(8), |event| matches!(event,
            BleEvent::NotificationReceived { subscription_id, characteristic_id, connection_id, gatt_session_id, .. }
                if *subscription_id == id && *characteristic_id == indicate && *connection_id == connection && *gatt_session_id == gatt_session));
        assert!(
            matches!(indication, Some(BleEvent::NotificationReceived { value, .. }) if value == expected)
        );
        common::wait_for_marker(
            &coordination,
            "indication-applied",
            marker,
            Duration::from_secs(5),
        );
    } else {
        assert_eq!(value, vec![0xef]);
    }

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

    disconnect(&gate, &events, connection, parity.as_ref());
}

fn wait_for_expiry(run: &Parity<'_>, connection: ConnectionId) {
    let ended = run
        .events
        .wait(Duration::from_secs(135), |event| {
            matches!(event, BleEvent::ConnectionStateChanged { connection_id, .. }
                if *connection_id == connection)
        })
        .expect("peer disconnect at OPEN lease expiry");
    let BleEvent::ConnectionStateChanged {
        command_id: None,
        result,
        ..
    } = ended
    else {
        panic!("unexpected local command at lease expiry");
    };
    match result {
        ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        } => {
            println!("expiry-result=disconnected");
        }
        // CoreBluetooth may report a peer-initiated disconnect as an NSError.
        // Do not admit a watchdog, a connection timeout or any other link error.
        ConnectionStateResult::Err { error } => {
            let details = error
                .platform_details
                .expect("CoreBluetooth disconnect details");
            println!("expiry-error={:?}/{:?}", error.category, details.status);
            assert_eq!(error.category, BleErrorCategory::Connection);
            assert_eq!(details.platform, bleng_core::Platform::Apple);
            assert_eq!(details.name.as_deref(), Some("CBErrorDomain"));
            let code = objc2_core_bluetooth::CBError::PeripheralDisconnected.0 as i32;
            assert_eq!(details.status, Some(code));
            assert_eq!(details.code, Some(code.to_string()));
            assert!(details.att_code.is_none());
            println!("expiry-result=CBErrorDomain/{code}");
        }
        _ => panic!("unexpected connection phase at lease expiry"),
    }
    common::publish(run.directory, "expiry-disconnected", &run.session);
    println!("expiry-disconnected");
    dispose_disconnected(run.gate, Some(run));
}

fn disconnect(
    gate: &BackendGate,
    events: &common::Events,
    connection: ConnectionId,
    parity: Option<&Parity<'_>>,
) {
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
                    command_id: Some(CommandId { value: 17 }),
                    connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                } if *connection_id == connection
            )
        })
        .expect("disconnected");
    dispose_disconnected(gate, parity);
}

fn dispose_disconnected(gate: &BackendGate, parity: Option<&Parity<'_>>) {
    println!("disconnected");

    gate.dispose().expect("dispose");
    if let Some(run) = parity {
        let counts = gate.active_resource_counts();
        assert!(!counts.is_empty() && counts.iter().all(|(_, count)| *count == 0));
        common::publish(run.directory, "disposed", &run.session);
    }
    println!("disposed");
}
