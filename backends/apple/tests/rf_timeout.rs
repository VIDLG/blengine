//! The GATT watchdog's **expiry** path against the real nRF52840 fixture.
//!
//! Ignored by default: it needs the DK powered with the multifunction image, a one-time privacy
//! grant for the test binary, and the fixture armed before running:
//! `pixi run cargo test -p bleng-backend-apple --test rf_timeout -- --ignored --nocapture`.

#![cfg(target_vendor = "apple")]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use bleng_backend_apple::AppleBackend;
use bleng_core::{
    AdapterState, BleErrorCategory, BleEvent, CommandDispatchError, CommandId, ConnectionId,
    ConnectionState, ConnectionStateResult, DiscoverGattCommand, GattDatabase, GattSessionId,
    InitializeCommand, ReadCharacteristicCommand, ScanOptions, ScanSessionId, StartScanCommand,
    StopScanCommand,
};

/// Short enough to fire while the fixture still holds the read (its own cap is 20 s), long enough
/// that a healthy ATT exchange (milliseconds on this peer) always finishes first.
const WATCHDOG: Duration = Duration::from_secs(4);

fn wait_for_marker(directory: &Path, name: &str, timeout: Duration) {
    let path = directory.join(name);
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.is_file() {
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
    let backend = AppleBackend::with_io_timeout(WATCHDOG)
        .expect("the process must not already own a backend");
    let (hub, events) = common::assemble(backend);
    let coordination = common::coordination_directory(
        "pixi run cargo test -p bleng-backend-apple --test rf_timeout -- --ignored --nocapture",
    );

    hub.dispatch(InitializeCommand {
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
    println!("adapter={:?} watchdog={:?}", snapshot.state, WATCHDOG);
    assert_eq!(snapshot.state, AdapterState::PoweredOn);

    let scan_session = ScanSessionId { value: 2 };
    hub.dispatch(StartScanCommand {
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
    let peripheral_id = advertisement.peripheral_id;
    hub.dispatch(StopScanCommand {
        command_id: CommandId { value: 4 },
        scan_session_id: scan_session,
    })
    .expect("stop scan");

    let connection = ConnectionId { value: 5 };
    hub.dispatch(bleng_core::ConnectCommand {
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
    hub.dispatch(DiscoverGattCommand {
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
    let target = services
        .iter()
        .filter(|service| common::FIXTURE_SERVICES.contains(&service.uuid.value.as_str()))
        .flat_map(|service| service.characteristics.iter())
        .find(|characteristic| characteristic.uuid.value == common::READ_WRITE_UUID)
        .map(|characteristic| characteristic.id)
        .expect("the fixture exposes fff10000 on its primary service");
    println!("discovered the hold target");

    wait_for_marker(&coordination, "read-hold-armed", Duration::from_secs(30));
    let read_command = CommandId { value: 9 };
    hub.dispatch(ReadCharacteristicCommand {
        command_id: read_command,
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: target,
    })
    .expect("read the held characteristic");

    let terminal = events
        .wait(Duration::from_secs(20), |event| {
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
    println!("watchdog terminal: {error:?}");
    assert_eq!(
        error.category,
        BleErrorCategory::Timeout,
        "a lost ATT callback is a timeout: {error}"
    );
    assert!(
        error.message.contains("watchdog"),
        "the terminal must name the watchdog, not the peer: {error}"
    );
    assert!(
        coordination.join("read-hold-held").is_file(),
        "the peer never recorded that it held this read"
    );

    let refused = hub.dispatch(ReadCharacteristicCommand {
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

    hub.dispose().expect("dispose");
    println!("disposed");
}
