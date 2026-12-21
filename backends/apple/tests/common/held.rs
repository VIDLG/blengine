//! Same-link checks after a held operation expires or a write is released.
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use bleng_core::{
    BleCommand, BleErrorCategory, BleEvent, CommandId, DiscoverGattCommand, GattCharacteristicId,
    NotificationAction, NotificationMode, NotificationModeRequest, NotificationState,
    ReadCharacteristicCommand, SetNotificationsCommand, SubscriptionId, WriteCharacteristicCommand,
    WriteType,
};

use super::{Parity, common};

pub(super) const COMMIT_WRITE: &str = "commit-write";
const WAIT: Duration = Duration::from_secs(8);

fn expect_event(run: &Parity<'_>, expected: BleEvent) {
    // A mismatched event can contain the frozen value or a peer identity.
    let actual = run.events.recv_timeout(WAIT).expect("GATT event");
    assert!(actual == expected, "unexpected GATT event");
}

fn completed(run: &Parity<'_>, command_id: CommandId) {
    expect_event(
        run,
        BleEvent::CommandCompleted {
            command_id,
            error: None,
        },
    );
}

fn verify_success(run: &Parity<'_>, command: impl Into<BleCommand>, expected: BleEvent) {
    let command = command.into();
    let id = command.command_id();
    run.gate.dispatch(command).expect("submit GATT command");
    expect_event(run, expected);
    completed(run, id);
}

fn wait_pending(run: &Parity<'_>, name: &str) {
    let path = run.directory.join(name);
    let deadline = Instant::now() + WAIT;
    while !path.is_file() {
        assert!(Instant::now() < deadline, "missing {name} handoff");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Check the session without including either marker value in a panic.
    assert!(
        !path.is_symlink() && std::fs::read(path).expect("read handoff") == run.session.as_bytes(),
        "foreign {name} handoff"
    );
    assert!(
        matches!(
            run.events.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Timeout)
        ),
        "unexpected event before {name} handoff"
    );
}

fn commit_write(run: &Parity<'_>, command: WriteCharacteristicCommand) {
    let directory = run.directory;
    let command_id = command.command_id;
    let written = BleEvent::CharacteristicWritten {
        command_id,
        connection_id: command.connection_id,
        gatt_session_id: command.gatt_session_id,
        characteristic_id: command.characteristic_id,
    };
    assert!(!directory.join("armed").try_exists().unwrap(), "stale arm");
    common::publish(directory, "discovered", &run.session);
    wait_pending(run, "armed");
    assert!(!directory.join("held").try_exists().unwrap(), "stale hold");
    run.gate.dispatch(command).expect("submit held write");
    wait_pending(run, "held");
    assert!(
        !directory.join("release-ready").try_exists().unwrap(),
        "stale release"
    );
    common::publish(directory, "release-ready", &run.session);
    expect_event(run, written);
    completed(run, command_id);
}

fn expire(run: &Parity<'_>, target: &str, command: impl Into<BleCommand>) {
    const LIMIT: Duration = Duration::from_secs(5);
    let command = command.into();
    let id = command.command_id();
    let directory = run.directory;
    let session = &run.session;
    println!("held_target={target}");
    assert!(!directory.join("armed").try_exists().unwrap(), "stale arm");
    common::publish(directory, "discovered", session);
    common::wait_for_marker(directory, "armed", session, WAIT);
    assert!(!directory.join("held").try_exists().unwrap(), "stale hold");

    let started = Instant::now();
    run.gate.dispatch(command).expect("submit held operation");
    // Timestamp the terminal before joining the marker wait, even if the coordinator is slow.
    let (terminal, elapsed) = std::thread::scope(|scope| {
        scope.spawn(|| common::wait_for_marker(directory, "held", session, LIMIT));
        let terminal = run
            .events
            .recv_timeout(LIMIT.saturating_sub(started.elapsed()))
            .expect("held operation terminal");
        (terminal, started.elapsed())
    });
    let BleEvent::CommandCompleted {
        command_id,
        error: Some(error),
    } = terminal
    else {
        panic!("unexpected held {target} result: {terminal:?}");
    };
    assert_eq!(command_id, id);
    assert_eq!(error.category, BleErrorCategory::Gatt);
    assert_eq!(
        error.platform_details.and_then(|detail| detail.att_code),
        Some(0x0e)
    );
    assert!(
        (Duration::from_millis(1800)..=LIMIT).contains(&elapsed),
        "unexpected held {target} duration: {elapsed:?}"
    );
    println!("held_elapsed_ms={}", elapsed.as_millis());
    common::publish(directory, "expired", session);
}

pub(super) fn verify(
    run: &Parity<'_>,
    discover: DiscoverGattCommand,
    read_write: GattCharacteristicId,
    subscription: GattCharacteristicId,
    target: &str,
) {
    let connection_id = discover.connection_id;
    let gatt_session_id = discover.gatt_session_id;
    // The shared discovery path stops at GattDiscovered, just before its terminal.
    completed(run, discover.command_id);
    match target {
        "write" | COMMIT_WRITE => {
            let before =
                std::fs::read(run.directory.join("expected-before")).expect("initial value");
            let value = std::fs::read(run.directory.join("requested-write")).expect("write value");
            assert!(
                before != value,
                "held write must change the value if applied"
            );
            let verify_read = |id, expected| {
                let command_id = CommandId { value: id };
                verify_success(
                    run,
                    ReadCharacteristicCommand {
                        command_id,
                        connection_id,
                        gatt_session_id,
                        characteristic_id: read_write,
                    },
                    BleEvent::CharacteristicRead {
                        command_id,
                        connection_id,
                        gatt_session_id,
                        characteristic_id: read_write,
                        value: expected,
                    },
                );
            };
            verify_read(9, before.clone());
            let write = WriteCharacteristicCommand {
                command_id: CommandId { value: 10 },
                connection_id,
                gatt_session_id,
                characteristic_id: read_write,
                value: value.clone(),
                write_type: WriteType::WithResponse,
            };
            if target == COMMIT_WRITE {
                commit_write(run, write);
                verify_read(11, value);
            } else {
                expire(run, target, write);
                verify_read(11, before);
            }
        }
        "enable" | "disable" | "enable-indication" | "disable-indication" => {
            let change = |id, subscription_id, action| SetNotificationsCommand {
                command_id: CommandId { value: id },
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id: subscription,
                action,
            };
            let verify_change = |command: SetNotificationsCommand, state| {
                verify_success(
                    run,
                    command,
                    BleEvent::NotificationStateChanged {
                        command_id: command.command_id,
                        connection_id,
                        gatt_session_id,
                        subscription_id: command.subscription_id,
                        characteristic_id: subscription,
                        state,
                    },
                );
            };
            let (mode, actual) = if target.ends_with("-indication") {
                (
                    NotificationModeRequest::RequireIndication,
                    NotificationMode::Indication,
                )
            } else {
                (
                    NotificationModeRequest::RequireNotification,
                    NotificationMode::Notification,
                )
            };
            let enable = NotificationAction::Enable { mode };
            let enabled = NotificationState::Enabled {
                actual_mode: Some(actual),
            };
            let original = SubscriptionId { value: 13 };
            let active = if target.starts_with("enable") {
                expire(run, target, change(10, original, enable));
                let fresh = SubscriptionId { value: 14 };
                verify_change(change(11, fresh, enable), enabled);
                fresh
            } else {
                verify_change(change(9, original, enable), enabled);
                expire(
                    run,
                    target,
                    change(10, original, NotificationAction::Disable),
                );
                original
            };
            verify_change(
                change(12, active, NotificationAction::Disable),
                NotificationState::Disabled,
            );
        }
        _ => panic!("unknown held GATT target"),
    }
    if target == COMMIT_WRITE {
        println!("committed-write=verified");
    } else {
        println!("held_state=verified");
    }
    common::publish(run.directory, "state-verified", &run.session);
}
