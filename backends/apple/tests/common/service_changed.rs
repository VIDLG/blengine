//! Observe both Service Changed transitions on one managed Apple connection.
use std::time::{Duration, Instant};

use bleng_core::{
    BleCommand, BleEvent, BluetoothUuid, CommandDispatchError, CommandId, ConnectionId,
    DiscoverGattCommand, GattDatabase, GattSessionId, ReadCharacteristicCommand,
};

use super::{Parity, common};

const WAIT: Duration = Duration::from_secs(10);

fn execute(run: &Parity<'_>, command: impl Into<BleCommand>) -> BleEvent {
    let command = command.into();
    let id = command.command_id();
    let deadline = Instant::now() + WAIT;
    run.gate.dispatch(command).expect("submit GATT command");
    let mut result = None;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "GATT command {id:?} timed out");
        match run.events.recv_timeout(left).expect("GATT command event") {
            BleEvent::CommandCompleted { command_id, error } => {
                assert_eq!(error, None, "failed command {command_id:?}");
                // The connection's successful terminal may precede the first discovery.
                if command_id == id {
                    return result.expect("missing GATT command result");
                }
            }
            event => {
                assert_eq!(event.command_id(), Some(id), "unexpected event {event:?}");
                assert!(
                    result.replace(event).is_none(),
                    "duplicate result for {id:?}"
                );
            }
        }
    }
}

fn services(database: &GattDatabase) -> Vec<&str> {
    // Keep multiplicity even when CoreBluetooth changes the discovery order.
    let mut uuids: Vec<_> = database
        .services
        .iter()
        .map(|item| item.uuid.value.as_str())
        .collect();
    uuids.sort_unstable();
    uuids
}

pub(super) fn verify(
    run: &Parity<'_>,
    connection: ConnectionId,
    service: &BluetoothUuid,
    change: &str,
) {
    let extra = BluetoothUuid::canonicalize(change).expect("invalid BLENG_RF_CHANGE_UUID");
    assert_eq!(
        extra.value, change,
        "BLENG_RF_CHANGE_UUID must be canonical"
    );
    let read_only = std::env::var("BLENG_RF_READ_ONLY").expect("frozen read-only UUID");
    let expected = std::fs::read(run.directory.join("expected-read")).expect("frozen read value");

    let discover = |session, id| {
        let request = DiscoverGattCommand {
            command_id: CommandId { value: id },
            connection_id: connection,
            gatt_session_id: GattSessionId { value: session },
        };
        let BleEvent::GattDiscovered { database, .. } = execute(run, request) else {
            panic!("missing GATT discovery for session {session}");
        };
        assert_eq!(database.connection_id, connection);
        assert_eq!(database.gatt_session_id, request.gatt_session_id);
        database
    };
    let read = |database: &GattDatabase, id| {
        let mut fixtures = database
            .services
            .iter()
            .filter(|item| &item.uuid == service);
        let fixture = fixtures.next().expect("missing fixture service");
        assert!(fixtures.next().is_none(), "ambiguous fixture service");
        let mut matches = fixture
            .characteristics
            .iter()
            .filter(|item| item.uuid.value == read_only);
        let target = matches.next().expect("missing read-only characteristic");
        assert!(
            matches.next().is_none(),
            "ambiguous read-only characteristic"
        );
        let request = ReadCharacteristicCommand {
            command_id: CommandId { value: id },
            connection_id: connection,
            gatt_session_id: database.gatt_session_id,
            characteristic_id: target.id,
        };
        assert_eq!(
            execute(run, request),
            BleEvent::CharacteristicRead {
                command_id: request.command_id,
                connection_id: connection,
                gatt_session_id: database.gatt_session_id,
                characteristic_id: target.id,
                value: expected.clone(),
            }
        );
        request
    };

    let initial = discover(7, 8);
    let baseline = services(&initial);
    assert!(!baseline.contains(&change), "extra service already present");
    let mut previous = read(&initial, 9);
    let mut added = baseline.clone();
    added.push(change);
    added.sort_unstable();

    for (step, session, expected_services) in
        [("change-add", 30, added), ("change-remove", 40, baseline)]
    {
        let confirmed = format!("{step}-confirmed");
        assert!(
            !run.directory.join(&confirmed).try_exists().unwrap(),
            "stale {confirmed}"
        );
        common::publish(run.directory, step, &run.session);
        // Only poll the file here. An earlier RF callback stays queued in the same receiver.
        common::wait_for_marker(run.directory, &confirmed, &run.session, WAIT);
        assert_eq!(
            run.events
                .recv_timeout(WAIT)
                .expect("missing GATT invalidation"),
            BleEvent::GattInvalidated {
                connection_id: connection,
                gatt_session_id: previous.gatt_session_id,
            },
            "{step}"
        );
        let stale = ReadCharacteristicCommand {
            command_id: CommandId { value: session + 1 },
            ..previous
        };
        assert_eq!(
            run.gate.dispatch(stale),
            Err(CommandDispatchError::InvalidState {
                detail: "the GATT session is not the current one for read characteristic".into(),
            }),
            "{step} must retire the previous session"
        );
        let current = discover(session, session + 2);
        assert_eq!(services(&current), expected_services, "{step}");
        previous = read(&current, session + 3);
        common::publish(run.directory, &format!("{step}-verified"), &run.session);
    }
}
