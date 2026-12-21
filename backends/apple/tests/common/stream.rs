//! Central-side observations for one managed candidate stream batch.
use std::fs::{self, File};
use std::io::Write;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use bleng_core::{
    BleEvent, CommandId, ConnectionId, GattCharacteristicId, GattSessionId, NotificationAction,
    NotificationMode, NotificationModeRequest, NotificationState, ReadCharacteristicCommand,
    SetNotificationsCommand, SubscriptionId,
};

use super::{Parity, common};

const WAIT: Duration = Duration::from_secs(8);

fn next(run: &Parity<'_>, deadline: Instant) -> BleEvent {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "missing stream observation");
        match run.events.recv_timeout(left).expect("stream event") {
            BleEvent::CommandCompleted { error: None, .. } => continue,
            event => return event,
        }
    }
}

pub(super) fn receive(
    run: &Parity<'_>,
    connection: ConnectionId,
    session: GattSessionId,
    target: GattCharacteristicId,
    read_only: GattCharacteristicId,
    mode: &str,
) {
    let values = fs::read(run.directory.join("expected.bin")).unwrap();
    assert!((20..=2000).contains(&values.len()) && values.len().is_multiple_of(20));
    let expected_read = fs::read(run.directory.join("expected-read")).unwrap();
    let mut log = File::create_new(run.directory.join("received.bin")).unwrap();
    let overlap = matches!(mode, "read-first" | "publish-first");
    let (request, expected) = match mode {
        "indication" => (
            NotificationModeRequest::RequireIndication,
            NotificationMode::Indication,
        ),
        "notification" | "read-first" | "publish-first" => (
            NotificationModeRequest::RequireNotification,
            NotificationMode::Notification,
        ),
        _ => panic!("invalid stream mode"),
    };
    let subscription = SubscriptionId { value: 13 };
    let set = |id, action, expected_state| {
        let command = CommandId { value: id };
        run.gate
            .dispatch(SetNotificationsCommand {
                command_id: command,
                connection_id: connection,
                gatt_session_id: session,
                subscription_id: subscription,
                characteristic_id: target,
                action,
            })
            .expect("submit subscription change");
        assert_eq!(
            next(run, Instant::now() + WAIT),
            BleEvent::NotificationStateChanged {
                command_id: command,
                connection_id: connection,
                gatt_session_id: session,
                subscription_id: subscription,
                characteristic_id: target,
                state: expected_state,
            }
        );
    };
    let signal = |name: &str| common::publish(run.directory, name, &run.session);
    let wait = |name: &str| common::wait_for_marker(run.directory, name, &run.session, WAIT);
    set(
        12,
        NotificationAction::Enable { mode: request },
        NotificationState::Enabled {
            actual_mode: Some(expected),
        },
    );
    signal("enabled");
    for (index, expected_value) in values.chunks_exact(20).enumerate() {
        let command = CommandId {
            value: 100 + index as u64,
        };
        if overlap {
            if mode == "publish-first" {
                wait(&format!("published-{index}"));
            }
            run.gate
                .dispatch(ReadCharacteristicCommand {
                    command_id: command,
                    connection_id: connection,
                    gatt_session_id: session,
                    characteristic_id: read_only,
                })
                .expect("submit independent read");
            if mode == "read-first" {
                signal(&format!("reading-{index}"));
            }
        }
        let deadline = Instant::now() + WAIT;
        let mut read = false;
        let mut received = None;
        let mut order = b'-';
        // Waiting for one event with a predicate would discard the other callback.
        while received.is_none() || (overlap && !read) {
            match next(run, deadline) {
                BleEvent::NotificationReceived {
                    connection_id,
                    gatt_session_id,
                    subscription_id,
                    characteristic_id,
                    value,
                } => {
                    assert_eq!(
                        (
                            connection_id,
                            gatt_session_id,
                            subscription_id,
                            characteristic_id
                        ),
                        (connection, session, subscription, target)
                    );
                    assert!(received.is_none(), "duplicate stream value");
                    assert_eq!(value, expected_value, "wrong stream value at {index}");
                    if overlap {
                        order = if read { b'R' } else { b'N' };
                    }
                    received = Some(value);
                }
                BleEvent::CharacteristicRead {
                    command_id,
                    connection_id,
                    gatt_session_id,
                    characteristic_id,
                    value,
                } => {
                    assert!(overlap && !read, "unexpected read");
                    assert_eq!(
                        (
                            command_id,
                            connection_id,
                            gatt_session_id,
                            characteristic_id
                        ),
                        (command, connection, session, read_only)
                    );
                    assert_eq!(value, expected_read);
                    read = true;
                }
                other => panic!("unexpected stream event: {other:?}"),
            }
        }
        log.write_all(&received.unwrap()).unwrap();
        log.write_all(&[order]).unwrap();
        signal(&format!("received-{index}"));
    }
    wait("published-all");
    set(14, NotificationAction::Disable, NotificationState::Disabled);
    signal("disabled");
    wait("stored");
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline {
        match run
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Err(RecvTimeoutError::Timeout) => break,
            Ok(BleEvent::CommandCompleted { error: None, .. }) => (),
            other => panic!("unexpected event after disable: {other:?}"),
        }
    }
    signal("quiet");
}
