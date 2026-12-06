use std::time::Duration;

use bleng_core::{
    BleEvent, CommandId, ConnectionId, DiscoverGattCommand, GattCharacteristicId, GattSessionId,
    PeripheralId,
};
use objc2::AnyThread;
use objc2_core_bluetooth::{
    CBAttributePermissions, CBCharacteristicProperties, CBMutableCharacteristic, CBUUID,
};
use objc2_foundation::{NSError, NSString};

use super::*;
use crate::model::{Connection, ConnectionPhase, DiscoveryStage, State};
use crate::native::NativeRetained;
use crate::shared::{expire, shared};

fn add_link(state: &mut State, value: u64) -> ConnectionId {
    let id = ConnectionId { value };
    let mut link = Connection::new(
        id,
        PeripheralId { value },
        format!("peer-{value}"),
        CommandId { value },
    );
    link.phase = ConnectionPhase::Connected;
    link.connect_command = None;
    state.insert_connection(link);
    id
}

fn discover(connection_id: ConnectionId, value: u64) -> DiscoverGattCommand {
    DiscoverGattCommand {
        connection_id,
        command_id: CommandId { value },
        gatt_session_id: GattSessionId { value },
    }
}

#[test]
fn discovery_watchdog_retires_only_its_link_and_ignores_stale_tokens() {
    let shared = shared(Duration::from_secs(30));
    let mut state = shared.lock();
    let a = add_link(&mut state, 1);
    let b = add_link(&mut state, 2);
    state.begin_discovery(discover(a, 10)).unwrap();
    state.begin_discovery(discover(b, 20)).unwrap();
    let (a_token, _) = state.connection(a).unwrap().watchdog.active().unwrap();
    let (b_token, _) = state.connection(b).unwrap().watchdog.active().unwrap();
    drop(state);

    expire(&shared, a.value, b_token);
    assert!(shared.lock().connection(a).unwrap().discovery.is_some());
    expire(&shared, a.value, a_token);

    let mut state = shared.lock();
    let expired = state.connection(a).unwrap();
    assert!(matches!(expired.phase, ConnectionPhase::Retiring));
    assert!(
        matches!(
            expired.watchdog.active(),
            Some((_, crate::model::WatchdogKind::Disconnect))
        ) && expired.discovery.is_none()
    );
    let survivor = state.connection_mut(b).unwrap();
    assert_eq!(survivor.watchdog.active().unwrap().0, b_token);
    let draft = survivor.discovery.take().unwrap();
    let mut events = Vec::new();
    finish_discovery(draft, &mut state, &mut events);
    assert!(
        matches!(&events[..], [BleEvent::GattDiscovered { database, .. }, BleEvent::CommandCompleted { command_id, error: None }] if database.connection_id == b && database.gatt_session_id.value == 20 && command_id.value == 20)
    );
}

#[test]
fn rediscovery_keeps_committed_attributes_through_refusal_and_callback_failure() {
    let mut state = State::new(Duration::from_secs(30));
    let id = add_link(&mut state, 1);
    let attribute = GattCharacteristicId { value: 7 };
    let committed = GattSessionId { value: 10 };
    let native = unsafe {
        let uuid = CBUUID::UUIDWithString(&NSString::from_str("2A00"));
        CBMutableCharacteristic::initWithType_properties_value_permissions(
            CBMutableCharacteristic::alloc(),
            &uuid,
            CBCharacteristicProperties::Read,
            None,
            CBAttributePermissions::Readable,
        )
    }
    .into_super();
    let link = state.connection_mut(id).unwrap();
    link.gatt_session = Some(committed);
    link.characteristics
        .insert(attribute, NativeRetained(native.clone()));

    state.begin_discovery(discover(id, 11)).unwrap();
    let (token, _) = state.connection(id).unwrap().watchdog.active().unwrap();
    assert!(state.begin_discovery(discover(id, 12)).is_err());
    let link = state.connection_mut(id).unwrap();
    assert_eq!(link.gatt_session, Some(committed));
    assert_eq!(link.discovery.as_ref().unwrap().command.value, 11);
    let error =
        unsafe { NSError::errorWithDomain_code_userInfo(&NSString::from_str("test"), 1, None) };
    let mut events = Vec::new();
    assert!(
        take_discovery_for(
            link,
            None,
            |_| false,
            Some(&error),
            "stale callback",
            &mut events
        )
        .is_none()
    );
    assert!(events.is_empty());
    assert_eq!(link.watchdog.active().unwrap().0, token);
    assert!(
        take_discovery_for(
            link,
            None,
            |_| true,
            Some(&error),
            "service discovery failed",
            &mut events
        )
        .is_none()
    );
    assert!(
        matches!(&events[..], [BleEvent::CommandCompleted { command_id, error: Some(_) }] if command_id.value == 11)
    );
    assert!(link.discovery.is_none() && link.watchdog.active().is_none());
    assert_eq!(link.gatt_session, Some(committed));
    assert_eq!(link.characteristic_id(&native), Some(attribute));

    state.begin_discovery(discover(id, 13)).unwrap();
    let draft = state.connection_mut(id).unwrap().discovery.take().unwrap();
    finish_discovery(draft, &mut state, &mut events);
    let link = state.connection(id).unwrap();
    assert_eq!(link.gatt_session, Some(GattSessionId { value: 13 }));
    assert_eq!(link.characteristic_id(&native), None);
    assert!(link.watchdog.active().is_none());
}

#[test]
fn advance_after_characteristics_reaches_explicit_complete_stage() {
    let mut discovery = Discovery {
        connection: ConnectionId { value: 1 },
        gatt_session: GattSessionId { value: 1 },
        command: CommandId { value: 1 },
        services: Vec::new(),
        stage: DiscoveryStage::Characteristics { service: 0 },
        characteristic_count: 0,
        descriptor_count: 0,
    };
    advance_after_characteristics(&mut discovery, 0);
    assert_eq!(discovery.stage, DiscoveryStage::Complete);
}
