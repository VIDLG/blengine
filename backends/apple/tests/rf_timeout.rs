//! The GATT watchdog's **expiry** path against the real nRF52840 fixture.
//!
//! Run `pixi run just peripheral::apple-watchdog` with a powered DK-A and Bluetooth
//! permission for the test binary. The host owns the lease and the v2 ATT ticket.

#![cfg(target_vendor = "apple")]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use bleng_backend_apple::AppleBackend;
use bleng_core::{
    AdapterState, BleErrorCategory, BleEvent, BluetoothUuid, CommandDispatchError, CommandId,
    ConnectionId, ConnectionState, ConnectionStateResult, DiscoverGattCommand, GattDatabase,
    GattSessionId, InitializeCommand, ReadCharacteristicCommand, ScanOptions, ScanSessionId,
    StartScanCommand, StopScanCommand,
};

use bleng_backend_kit::DEFAULT_IO_TIMEOUT;

fn publish(directory: &Path, name: &str, session: &str) {
    let temporary = directory.join(format!("{name}.tmp"));
    std::fs::write(&temporary, session).expect("write handoff");
    std::fs::rename(temporary, directory.join(name)).expect("publish handoff");
}

fn wait_for_marker(directory: &Path, name: &str, session: &str, timeout: Duration) {
    let path = directory.join(name);
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.is_file() {
            assert_eq!(
                std::fs::read_to_string(&path).expect("read handoff"),
                session
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!(
        "the fixture never published {} in {}",
        name,
        directory.display()
    );
}

#[test]
#[ignore = "needs the nRF52840 multifunction fixture and a human-granted privacy permission"]
fn retires_a_link_whose_read_never_completes() {
    let coordination = common::coordination_directory("pixi run just peripheral::apple-watchdog");
    let session = std::env::var("BLENG_RF_SESSION").expect("frozen fixture session ID");
    let service =
        BluetoothUuid::canonicalize(&std::env::var("BLENG_RF_SERVICE").expect("fixture service"))
            .expect("canonical fixture service");
    let characteristic_uuid = std::env::var("BLENG_RF_CHARACTERISTIC").expect("hold target");
    let (watchdog, backend) = match std::env::var("BLENG_RF_WATCHDOG").as_deref() {
        Ok("production") => (DEFAULT_IO_TIMEOUT, AppleBackend::new()),
        Ok("control") => {
            let timeout = Duration::from_secs(5);
            (timeout, AppleBackend::with_io_timeout(timeout))
        }
        _ => panic!("the managed watcher must name its watchdog policy"),
    };
    let backend = backend.expect("the process must not already own a backend");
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
    println!("adapter={:?} watchdog={:?}", snapshot.state, watchdog);
    assert_eq!(snapshot.state, AdapterState::PoweredOn);

    let scan_session = ScanSessionId { value: 2 };
    gate.dispatch(StartScanCommand {
        command_id: CommandId { value: 3 },
        scan_session_id: scan_session,
        options: ScanOptions {
            service_uuids: vec![service.clone()],
            ..ScanOptions::default()
        },
    })
    .expect("start scan");
    let advertisement = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::AdvertisementObserved { advertisement }
                if advertisement.scan_session_id == scan_session && advertisement.advertised_services.contains(&service))
        })
        .expect("the fixture advertisement");
    let BleEvent::AdvertisementObserved { advertisement } = advertisement else {
        unreachable!()
    };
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
    events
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
    println!("connected");

    let gatt_session = GattSessionId { value: 7 };
    gate.dispatch(DiscoverGattCommand {
        command_id: CommandId { value: 8 },
        connection_id: connection,
        gatt_session_id: gatt_session,
    })
    .expect("discover GATT");
    let discovered = events
        .wait(Duration::from_secs(25), |event| {
            matches!(event, BleEvent::GattDiscovered { command_id, database }
                if command_id.value == 8 && database.connection_id == connection && database.gatt_session_id == gatt_session)
        })
        .expect("GATT discovery");
    let BleEvent::GattDiscovered { database, .. } = discovered else {
        unreachable!()
    };
    let GattDatabase { services, .. } = &database;
    let mut targets = services
        .iter()
        .filter(|item| item.uuid == service)
        .flat_map(|item| &item.characteristics)
        .filter(|item| item.uuid.value == characteristic_uuid);
    let target = targets.next().expect("fixture read target").id;
    assert!(targets.next().is_none(), "ambiguous fixture read target");
    println!("discovered the hold target");

    publish(&coordination, "discovered", &session);
    wait_for_marker(&coordination, "armed", &session, Duration::from_secs(8));
    let read_command = CommandId { value: 9 };
    let started = Instant::now();
    gate.dispatch(ReadCharacteristicCommand {
        command_id: read_command,
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: target,
    })
    .expect("read the held characteristic");

    let terminal = events
        .wait(watchdog + Duration::from_secs(5), |event| {
            matches!(
                event,
                BleEvent::CommandCompleted {
                    command_id,
                    error: Some(_)
                } if *command_id == read_command
            )
        })
        .expect("the watchdog must terminate the read");
    let BleEvent::CommandCompleted {
        error: Some(error), ..
    } = terminal
    else {
        unreachable!()
    };
    let elapsed = started.elapsed();
    println!("watchdog terminal after {elapsed:?}: {error:?}");
    assert!(
        elapsed + Duration::from_millis(100) >= watchdog,
        "early timeout"
    );
    assert_eq!(
        error.category,
        BleErrorCategory::Timeout,
        "a lost ATT callback is a timeout: {error}"
    );
    assert!(
        error.message.contains("watchdog"),
        "the terminal must name the watchdog, not the peer: {error}"
    );
    wait_for_marker(&coordination, "held", &session, Duration::from_secs(1));

    let refused = gate.dispatch(ReadCharacteristicCommand {
        command_id: CommandId { value: 10 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: target,
    });
    println!("dispatch after retirement: {refused:?}");
    assert!(
        matches!(refused, Err(CommandDispatchError::InvalidState { .. })),
        "a retired link must refuse dispatch, got {refused:?}"
    );

    // Disposal can itself cancel a native link. Observe the watchdog retirement first.
    events
        .wait(Duration::from_secs(6), |event| {
            matches!(event, BleEvent::ConnectionStateChanged {
            command_id: None,
            connection_id,
            result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected },
        } if *connection_id == connection)
        })
        .expect("watchdog did not retire the matching native link before disposal");
    publish(&coordination, "disconnected", &session);
    wait_for_marker(&coordination, "retired", &session, Duration::from_secs(8));
    gate.dispose().expect("dispose");
    let counts = gate.active_resource_counts();
    assert!(
        !counts.is_empty() && counts.iter().all(|(_, count)| *count == 0),
        "{counts:?}"
    );
    publish(&coordination, "disposed", &session);
    println!("watchdog_budget_ms={}", watchdog.as_millis());
    println!("watchdog_elapsed_ms={}", elapsed.as_millis());
}
