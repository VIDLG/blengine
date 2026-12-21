//! Fixture expiry, GATT watchdog expiry and queued cancellation against a real held read.
//!
//! Run `pixi run just peripheral::apple-watchdog` with a powered DK-A and Bluetooth
//! permission for the test binary. The host owns the lease and the v2 ATT ticket.

#![cfg(target_vendor = "apple")]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bleng_backend_apple::AppleBackend;
use bleng_core::{
    AdapterState, BackendGate, BleErrorCategory, BleEvent, BluetoothUuid, CancelOutcome,
    CommandDispatchError, CommandId, ConnectionId, ConnectionState, ConnectionStateResult,
    DiscoverGattCommand, GattDatabase, GattSessionId, InitializeCommand, ReadCharacteristicCommand,
    ScanOptions, ScanSessionId, StartScanCommand, StopScanCommand,
};

use bleng_backend_kit::DEFAULT_IO_TIMEOUT;

use common::{publish, wait_for_marker};

struct HeldRead {
    gate: Arc<BackendGate>,
    events: common::Events,
    coordination: PathBuf,
    session: String,
    read: ReadCharacteristicCommand,
    watchdog: Duration,
    started: Instant,
}

fn start_held_read() -> HeldRead {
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
    let read = ReadCharacteristicCommand {
        command_id: CommandId { value: 9 },
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: target,
    };
    let started = Instant::now();
    gate.dispatch(read).expect("read the held characteristic");
    HeldRead {
        gate,
        events,
        coordination,
        session,
        read,
        watchdog,
        started,
    }
}

impl HeldRead {
    fn expected_read(&self) -> Vec<u8> {
        std::fs::read(self.coordination.join("expected-read")).expect("frozen read value")
    }

    fn read_event(&self, command: CommandId, timeout: Duration) -> Option<BleEvent> {
        self.events.wait(timeout, |event| {
            event.command_id() == Some(command)
                || matches!(event, BleEvent::CharacteristicRead { .. })
        })
    }

    fn verify_read(&self, command_id: CommandId, expected: &[u8]) {
        assert_eq!(
            self.read_event(command_id, Duration::from_secs(5)),
            Some(BleEvent::CharacteristicRead {
                command_id,
                connection_id: self.read.connection_id,
                gatt_session_id: self.read.gatt_session_id,
                characteristic_id: self.read.characteristic_id,
                value: expected.to_vec(),
            })
        );
    }

    fn reread_and_verify(&self, expected: &[u8]) {
        let next = ReadCharacteristicCommand {
            command_id: CommandId { value: 11 },
            ..self.read
        };
        self.gate
            .dispatch(next)
            .expect("read again on the same link");
        self.verify_read(next.command_id, expected);
    }

    fn disconnect_and_dispose(self) {
        let disconnect = CommandId { value: 12 };
        self.gate
            .dispatch(bleng_core::DisconnectCommand {
                command_id: disconnect,
                connection_id: self.read.connection_id,
            })
            .expect("disconnect");
        self.events
            .wait(Duration::from_secs(10), |event| {
                matches!(event, BleEvent::ConnectionStateChanged {
                    command_id: Some(command),
                    connection_id,
                    result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected },
                } if *command == disconnect && *connection_id == self.read.connection_id)
            })
            .expect("disconnected by the matching command");
        dispose(&self.gate, &self.coordination, &self.session);
    }
}

fn dispose(gate: &BackendGate, coordination: &Path, session: &str) {
    gate.dispose().expect("dispose");
    let counts = gate.active_resource_counts();
    assert!(
        !counts.is_empty() && counts.iter().all(|(_, count)| *count == 0),
        "{counts:?}"
    );
    publish(coordination, "disposed", session);
}

#[test]
#[ignore = "requires a managed fixture that holds the read for 2000 ms without release"]
fn held_read_expires_without_release() {
    const HOLD: Duration = Duration::from_millis(2000);
    const LIMIT: Duration = Duration::from_secs(5);

    let held = start_held_read();
    // A slow coordinator must not make an early ATT rejection look like a full hold.
    let (terminal, elapsed) = std::thread::scope(|scope| {
        scope.spawn(|| wait_for_marker(&held.coordination, "held", &held.session, LIMIT));
        let remaining = LIMIT.saturating_sub(held.started.elapsed());
        let terminal = held.read_event(held.read.command_id, remaining);
        (terminal, held.started.elapsed())
    });
    let Some(BleEvent::CommandCompleted {
        command_id,
        error: Some(error),
    }) = terminal
    else {
        panic!("held read did not return the expected ATT failure: {terminal:?}");
    };
    assert_eq!(command_id, held.read.command_id);
    assert_eq!(error.category, BleErrorCategory::Gatt);
    assert_eq!(
        error
            .platform_details
            .as_ref()
            .and_then(|detail| detail.att_code),
        Some(0x0e)
    );
    assert!(
        elapsed >= HOLD - Duration::from_millis(200) && elapsed <= LIMIT && elapsed < held.watchdog,
        "unexpected held read duration: {elapsed:?}"
    );
    println!("held_elapsed_ms={}", elapsed.as_millis());
    publish(&held.coordination, "expired", &held.session);

    held.reread_and_verify(&held.expected_read());
    publish(&held.coordination, "read-verified", &held.session);
    held.disconnect_and_dispose();
}

#[test]
#[ignore = "requires a fixture that releases the held read on the cancelled marker"]
fn cancels_only_the_queued_read() {
    let held = start_held_read();
    let expected = held.expected_read();
    wait_for_marker(
        &held.coordination,
        "held",
        &held.session,
        Duration::from_secs(5),
    );
    let queued = CommandId { value: 10 };
    held.gate
        .dispatch(ReadCharacteristicCommand {
            command_id: queued,
            ..held.read
        })
        .unwrap();
    assert_eq!(
        held.gate.cancel_operation(queued).unwrap(),
        CancelOutcome::Requested
    );
    assert_eq!(
        held.gate.cancel_operation(held.read.command_id).unwrap(),
        CancelOutcome::NotCancellable
    );
    let terminal = held.read_event(queued, Duration::from_secs(2));
    assert!(
        matches!(terminal, Some(BleEvent::CommandCompleted { error: Some(error), .. }) if error.category == BleErrorCategory::Cancelled)
    );
    publish(&held.coordination, "cancelled", &held.session);

    held.verify_read(held.read.command_id, &expected);
    held.reread_and_verify(&expected);
    held.disconnect_and_dispose();
}

#[test]
#[ignore = "needs the nRF52840 multifunction fixture and a human-granted privacy permission"]
fn retires_a_link_whose_read_never_completes() {
    let HeldRead {
        gate,
        events,
        coordination,
        session,
        read,
        watchdog,
        started,
    } = start_held_read();
    let ReadCharacteristicCommand {
        command_id: read_command,
        connection_id: connection,
        gatt_session_id: gatt_session,
        characteristic_id: target,
    } = read;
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
    dispose(&gate, &coordination, &session);
    println!("watchdog_budget_ms={}", watchdog.as_millis());
    println!("watchdog_elapsed_ms={}", elapsed.as_millis());
}
