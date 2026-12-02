//! The GATT watchdog's **expiry** path against the real nRF52840 fixture.
//!
//! The production watchdog is 30 s and exists for a callback that never arrives, not for a slow
//! peer — and the fixture's own held-operation cap is shorter than that, so a production-budget
//! run would always see the peer's answer first. This test therefore constructs the backend with
//! an explicit short watchdog and lets the peer park one read indefinitely (`desktop-read-hold`):
//!
//! - the read never completes, so the watchdog must fire before the fixture releases the slot;
//! - the expiry must be a fail-closed retirement: the operation terminal is `Timeout`, the link
//!   is retired (a further dispatch is refused), and the peer observes the detach;
//! - the peer's receipt (`python -m tests.peripherals.nrf52840.read_hold verify`) states that it
//!   captured that read, really held it, and lost the link while holding it.
//!
//! Ignored by default: it needs the DK powered with the multifunction image, a one-time privacy
//! grant for the test binary, and the fixture armed by the recipe:
//! `pixi run just apple rust-backend-watchdog`.

#![cfg(target_vendor = "apple")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use blehub::{
    AdapterState, BleErrorCategory, BleEvent, BleEventSink, BleHub, CommandDispatchError,
    CommandId, ConnectionId, ConnectionState, ConnectionStateResult, DiscoverGattCommand,
    EventSinkError, GattDatabase, GattSessionId, InitializeCommand, ReadCharacteristicCommand,
    ScanOptions, ScanSessionId, StartScanCommand, StopScanCommand,
};
use blehub_apple::AppleBackend;

/// Short enough to fire while the fixture still holds the read (its own cap is 20 s), long enough
/// that a healthy ATT exchange (milliseconds on this peer) always finishes first.
const WATCHDOG: Duration = Duration::from_secs(4);
const FIXTURE_SERVICES: [&str; 2] = [
    "fd600000-0000-4000-8000-000000000000",
    "fd700000-0000-4000-8000-000000000000",
];
const NAME_PREFIX: &str = "BleHubMultiRf";
const READ_WRITE_UUID: &str = "fff10000-0000-4000-8000-000000000000";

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

fn coordination_directory() -> PathBuf {
    let path = std::env::var("BLEHUB_NRF_COORDINATION").unwrap_or_else(|_| {
        panic!(
            "BLEHUB_NRF_COORDINATION must name the fixture coordination directory; \
             run `pixi run just apple rust-backend-watchdog`"
        )
    });
    std::path::PathBuf::from(path)
}

/// Waits for the fixture's own marker. The read must not be dispatched before the peer has armed
/// it: an unarmed read completes normally and the scene would be racing its own handshake.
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
    let (sender, receiver) = mpsc::channel();
    let backend = AppleBackend::with_io_timeout(WATCHDOG)
        .expect("the process must not already own a backend");
    let hub = BleHub::new(
        Arc::new(backend),
        Arc::new(ChannelSink {
            sender: Mutex::new(sender),
        }),
    )
    .expect("assemble the canonical hub around the Rust Apple backend");
    let events = Events { receiver };
    let coordination = coordination_directory();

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
    println!("adapter={:?} watchdog={:?}", snapshot.state, WATCHDOG);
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
    let target = services
        .iter()
        .filter(|service| FIXTURE_SERVICES.contains(&service.uuid.value.as_str()))
        .flat_map(|service| service.characteristics.iter())
        .find(|characteristic| characteristic.uuid.value == READ_WRITE_UUID)
        .map(|characteristic| characteristic.id)
        .expect("the fixture exposes fff10000 on its primary service");
    println!("discovered the hold target");

    // The peer binds its ARM to the live link and parks the next read; only then does this side
    // dispatch the read that must never be answered.
    wait_for_marker(&coordination, "read-hold-armed", Duration::from_secs(30));
    let read_command = CommandId { value: 9 };
    hub.read_characteristic(ReadCharacteristicCommand {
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

    // Fail closed: the retired link refuses the next operation instead of queueing it behind a
    // callback that will never arrive.
    let refused = hub.read_characteristic(ReadCharacteristicCommand {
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
