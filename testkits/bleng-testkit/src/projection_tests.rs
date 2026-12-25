use bleng_core::{
    BleErrorCategory, DiscoverGattCommand, GattCharacteristicId, GattSessionId,
    ReadCharacteristicCommand, SubscriptionId,
};

use super::*;
use crate::{advertisement_observation_fixture, duplicate_gatt_database_fixture};

fn completed(command_id: CommandId) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id,
        error: None,
    }
}

fn notification(
    connection_id: ConnectionId,
    gatt_session_id: GattSessionId,
    subscription_id: SubscriptionId,
    characteristic_id: GattCharacteristicId,
) -> BleEvent {
    BleEvent::NotificationReceived {
        connection_id,
        gatt_session_id,
        subscription_id,
        characteristic_id,
        value: vec![1],
    }
}

#[test]
fn terminal_is_accepted_once_then_classified_as_duplicate() {
    let command_id = CommandId { value: 1 };
    let mut projection = ReferenceProjection::default();
    assert!(projection.register_command(command_id));
    assert_eq!(
        projection.apply(&completed(command_id)),
        EventDisposition::Accepted
    );
    assert_eq!(
        projection.apply(&completed(command_id)),
        EventDisposition::Duplicate
    );
    assert_eq!(
        projection.outcome(command_id),
        Some(ProjectedCommandOutcome::Succeeded)
    );
}

#[test]
fn unknown_terminal_is_orphan() {
    let mut projection = ReferenceProjection::default();
    assert_eq!(
        projection.apply(&completed(CommandId { value: 99 })),
        EventDisposition::Orphan
    );
}

#[test]
fn terminal_after_caller_timeout_is_late_and_cannot_replace_local_outcome() {
    let command_id = CommandId { value: 1 };
    let mut projection = ReferenceProjection::default();
    assert!(projection.register_command(command_id));
    assert!(projection.timeout(command_id));
    assert!(!projection.is_pending(command_id));
    assert_eq!(
        projection.apply(&completed(command_id)),
        EventDisposition::Late
    );
    assert_eq!(
        projection.outcome(command_id),
        Some(ProjectedCommandOutcome::TimedOut)
    );
    assert!(!projection.timeout(command_id));
    assert!(!projection.register_command(command_id));
}

#[test]
fn event_after_immediate_dispatch_rejection_is_a_contract_violation() {
    let command_id = CommandId { value: 1 };
    let error = CommandDispatchError::InvalidState {
        detail: "scripted rejection".to_owned(),
    };
    let mut projection = ReferenceProjection::default();
    assert!(projection.register_command(command_id));
    assert!(projection.dispatch_rejected(command_id, error.clone()));

    assert_eq!(
        projection.apply(&completed(command_id)),
        EventDisposition::ContractViolation
    );
    assert_eq!(
        projection.outcome(command_id),
        Some(ProjectedCommandOutcome::DispatchRejected(error))
    );
}

#[test]
fn command_target_mismatch_does_not_update_the_projection() {
    let command = ReadCharacteristicCommand {
        command_id: CommandId { value: 1 },
        connection_id: ConnectionId { value: 2 },
        gatt_session_id: GattSessionId { value: 3 },
        characteristic_id: GattCharacteristicId { value: 4 },
    };
    let mut projection = ReferenceProjection::default();
    assert!(projection.register(RecordedCommand::ReadCharacteristic(command)));
    let mismatched = BleEvent::CharacteristicRead {
        command_id: command.command_id,
        connection_id: command.connection_id,
        gatt_session_id: GattSessionId { value: 99 },
        characteristic_id: command.characteristic_id,
        value: Vec::new(),
    };

    assert_eq!(
        projection.apply(&mismatched),
        EventDisposition::ContractViolation
    );
    assert!(projection.is_pending(command.command_id));
}

#[test]
fn old_command_callback_is_stale_after_gatt_session_replacement() {
    let connection_id = ConnectionId { value: 1 };
    let old_gatt = GattSessionId { value: 2 };
    let new_gatt = GattSessionId { value: 3 };
    let characteristic_id = GattCharacteristicId { value: 4 };
    let old_command = ReadCharacteristicCommand {
        command_id: CommandId { value: 5 },
        connection_id,
        gatt_session_id: old_gatt,
        characteristic_id,
    };
    let new_command = ReadCharacteristicCommand {
        command_id: CommandId { value: 6 },
        gatt_session_id: new_gatt,
        ..old_command
    };
    let mut projection = ReferenceProjection::default();
    projection.activate_connection(connection_id);
    projection.activate_gatt_session(connection_id, old_gatt);
    assert!(projection.register(RecordedCommand::ReadCharacteristic(old_command)));
    projection.activate_gatt_session(connection_id, new_gatt);
    assert!(projection.register(RecordedCommand::ReadCharacteristic(new_command)));

    assert_eq!(
        projection.apply(&BleEvent::CharacteristicRead {
            command_id: old_command.command_id,
            connection_id,
            gatt_session_id: old_gatt,
            characteristic_id,
            value: vec![1],
        }),
        EventDisposition::Stale
    );
    assert!(projection.is_pending(old_command.command_id));
    assert_eq!(
        projection.apply(&BleEvent::CharacteristicRead {
            command_id: new_command.command_id,
            connection_id,
            gatt_session_id: new_gatt,
            characteristic_id,
            value: vec![2],
        }),
        EventDisposition::Accepted
    );
}

#[test]
fn old_discovery_cannot_replace_an_explicit_new_gatt_session() {
    let database = duplicate_gatt_database_fixture();
    let connection_id = database.connection_id;
    let old_gatt = database.gatt_session_id;
    let new_gatt = GattSessionId {
        value: old_gatt.value + 1,
    };
    let characteristic_id = database.services[0].characteristics[0].id;
    let subscription_id = SubscriptionId { value: 10 };
    let discover = DiscoverGattCommand {
        command_id: CommandId { value: 1 },
        connection_id,
        gatt_session_id: old_gatt,
    };
    let mut projection = ReferenceProjection::default();
    projection.activate_connection(connection_id);
    projection.activate_gatt_session(connection_id, old_gatt);
    assert!(projection.register(RecordedCommand::DiscoverGatt(discover)));
    projection.activate_gatt_session(connection_id, new_gatt);
    projection.activate_subscription(connection_id, new_gatt, subscription_id, characteristic_id);

    assert_eq!(
        projection.apply(&BleEvent::GattDiscovered {
            command_id: discover.command_id,
            database,
        }),
        EventDisposition::Stale
    );
    assert!(projection.is_pending(discover.command_id));
    assert_eq!(projection.outcome(discover.command_id), None);
    let read = ReadCharacteristicCommand {
        command_id: CommandId { value: 2 },
        connection_id,
        gatt_session_id: new_gatt,
        characteristic_id,
    };
    assert!(projection.register(RecordedCommand::ReadCharacteristic(read)));
    assert_eq!(
        projection.apply(&BleEvent::CharacteristicRead {
            command_id: read.command_id,
            connection_id,
            gatt_session_id: new_gatt,
            characteristic_id,
            value: vec![1],
        }),
        EventDisposition::Accepted
    );
    assert_eq!(
        projection.apply(&notification(
            connection_id,
            new_gatt,
            subscription_id,
            characteristic_id
        )),
        EventDisposition::Accepted
    );
    assert!(
        projection
            .active_gatt_sessions
            .contains(&(connection_id, new_gatt))
    );
    assert!(
        !projection
            .active_gatt_sessions
            .contains(&(connection_id, old_gatt))
    );
}

#[test]
fn newly_registered_discovery_can_replace_the_current_gatt_session() {
    let mut projection = ReferenceProjection::default();
    let mut database = duplicate_gatt_database_fixture();
    projection.activate_connection(database.connection_id);
    for value in [1, 2] {
        let discover = DiscoverGattCommand {
            command_id: CommandId { value },
            connection_id: database.connection_id,
            gatt_session_id: database.gatt_session_id,
        };
        assert!(projection.register(RecordedCommand::DiscoverGatt(discover)));
        assert_eq!(
            projection.apply(&BleEvent::GattDiscovered {
                command_id: discover.command_id,
                database: database.clone(),
            }),
            EventDisposition::Accepted
        );
        assert_eq!(
            projection.apply(&completed(discover.command_id)),
            EventDisposition::Accepted
        );
        assert!(
            projection
                .active_gatt_sessions
                .contains(&(database.connection_id, database.gatt_session_id))
        );
        database.gatt_session_id.value += 1;
    }
    assert_eq!(projection.active_gatt_sessions.len(), 1);
}

#[test]
fn old_subscription_callback_is_stale_after_gatt_session_replacement() {
    let connection_id = ConnectionId { value: 1 };
    let old_gatt = GattSessionId { value: 2 };
    let new_gatt = GattSessionId { value: 3 };
    let old_subscription = SubscriptionId { value: 4 };
    let new_subscription = SubscriptionId { value: 5 };
    let characteristic_id = GattCharacteristicId { value: 6 };
    let mut projection = ReferenceProjection::default();
    projection.activate_connection(connection_id);
    projection.activate_gatt_session(connection_id, old_gatt);
    projection.activate_subscription(connection_id, old_gatt, old_subscription, characteristic_id);
    projection.activate_gatt_session(connection_id, new_gatt);
    projection.activate_subscription(connection_id, new_gatt, new_subscription, characteristic_id);

    assert_eq!(
        projection.apply(&notification(
            connection_id,
            old_gatt,
            old_subscription,
            characteristic_id,
        )),
        EventDisposition::Stale
    );
    assert_eq!(
        projection.apply(&notification(
            connection_id,
            new_gatt,
            new_subscription,
            characteristic_id,
        )),
        EventDisposition::Accepted
    );
}

#[test]
fn old_scan_observation_is_stale_after_session_replacement() {
    let old_scan = ScanSessionId { value: 101 };
    let new_scan = ScanSessionId { value: 102 };
    let mut old_observation = advertisement_observation_fixture();
    old_observation.scan_session_id = old_scan;
    let mut new_observation = old_observation.clone();
    new_observation.scan_session_id = new_scan;
    let mut projection = ReferenceProjection::default();
    projection.activate_scan(old_scan);
    projection.invalidate_scan(old_scan);
    projection.activate_scan(new_scan);

    assert_eq!(
        projection.apply(&BleEvent::AdvertisementObserved {
            advertisement: old_observation,
        }),
        EventDisposition::Stale
    );
    assert_eq!(
        projection.apply(&BleEvent::AdvertisementObserved {
            advertisement: new_observation,
        }),
        EventDisposition::Accepted
    );
}

#[test]
fn old_passive_disconnect_is_stale_after_connection_replacement() {
    let old_connection = ConnectionId { value: 1 };
    let new_connection = ConnectionId { value: 2 };
    let mut projection = ReferenceProjection::default();
    projection.activate_connection(old_connection);
    projection.invalidate_connection(old_connection);
    projection.activate_connection(new_connection);

    assert_eq!(
        projection.apply(&BleEvent::ConnectionStateChanged {
            command_id: None,
            connection_id: old_connection,
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        }),
        EventDisposition::Stale
    );
    assert_eq!(
        projection.apply(&BleEvent::ConnectionStateChanged {
            command_id: None,
            connection_id: new_connection,
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        }),
        EventDisposition::Accepted
    );
}

#[test]
fn failed_terminal_preserves_the_structured_error() {
    let command_id = CommandId { value: 1 };
    let error = BleEventError {
        category: BleErrorCategory::Timeout,
        message: "platform timeout".to_owned(),
        platform_details: None,
    };
    let mut projection = ReferenceProjection::default();
    assert!(projection.register_command(command_id));

    assert_eq!(
        projection.apply(&BleEvent::CommandCompleted {
            command_id,
            error: Some(error.clone()),
        }),
        EventDisposition::Accepted
    );
    assert_eq!(
        projection.outcome(command_id),
        Some(ProjectedCommandOutcome::Failed(error))
    );
}

#[test]
fn late_gatt_discovered_on_disconnected_link_is_stale_and_cannot_resurrect_session() {
    let database = duplicate_gatt_database_fixture();
    let connection_id = database.connection_id;
    let gatt_session_id = database.gatt_session_id;
    let characteristic_id = database.services[0].characteristics[0].id;
    let discover = DiscoverGattCommand {
        command_id: CommandId { value: 1 },
        connection_id,
        gatt_session_id,
    };
    let mut projection = ReferenceProjection::default();
    projection.activate_connection(connection_id);
    assert!(projection.register(RecordedCommand::DiscoverGatt(discover)));
    projection.invalidate_connection(connection_id);

    assert_eq!(
        projection.apply(&BleEvent::GattDiscovered {
            command_id: discover.command_id,
            database,
        }),
        EventDisposition::Stale
    );
    assert!(
        !projection
            .active_gatt_sessions
            .contains(&(connection_id, gatt_session_id))
    );

    let read = ReadCharacteristicCommand {
        command_id: CommandId { value: 2 },
        connection_id,
        gatt_session_id,
        characteristic_id,
    };
    assert!(projection.register(RecordedCommand::ReadCharacteristic(read)));
    assert_eq!(
        projection.apply(&BleEvent::CharacteristicRead {
            command_id: read.command_id,
            connection_id,
            gatt_session_id,
            characteristic_id,
            value: vec![1],
        }),
        EventDisposition::Stale
    );
}

#[test]
fn successful_refresh_gatt_cache_invalidates_active_gatt_session_and_subscriptions() {
    let connection_id = ConnectionId { value: 1 };
    let gatt_session_id = GattSessionId { value: 2 };
    let subscription_id = SubscriptionId { value: 3 };
    let characteristic_id = GattCharacteristicId { value: 4 };
    let refresh = bleng_core::RefreshGattCacheCommand {
        command_id: CommandId { value: 10 },
        connection_id,
    };
    let read = ReadCharacteristicCommand {
        command_id: CommandId { value: 11 },
        connection_id,
        gatt_session_id,
        characteristic_id,
    };
    let mut projection = ReferenceProjection::default();
    projection.activate_connection(connection_id);
    projection.activate_gatt_session(connection_id, gatt_session_id);
    projection.activate_subscription(
        connection_id,
        gatt_session_id,
        subscription_id,
        characteristic_id,
    );
    assert!(projection.register(RecordedCommand::RefreshGattCache(refresh)));
    assert!(projection.register(RecordedCommand::ReadCharacteristic(read)));

    assert_eq!(
        projection.apply(&completed(refresh.command_id)),
        EventDisposition::Accepted
    );
    assert!(
        !projection
            .active_gatt_sessions
            .contains(&(connection_id, gatt_session_id))
    );
    assert_eq!(
        projection.apply(&BleEvent::CharacteristicRead {
            command_id: read.command_id,
            connection_id,
            gatt_session_id,
            characteristic_id,
            value: vec![7],
        }),
        EventDisposition::Stale
    );
    assert_eq!(
        projection.apply(&notification(
            connection_id,
            gatt_session_id,
            subscription_id,
            characteristic_id,
        )),
        EventDisposition::Stale
    );
}
