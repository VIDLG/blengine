//! Real DK-A scans and GATT around a simulated link loss. The macOS radio stays on.

use std::sync::mpsc;
use std::time::Instant;

use bleng_core::{
    AdapterState, BackendGate, BleEventSink, CommandId, EventSinkError, PeripheralId, ScanOptions,
    ScanSessionId, ScanStopResult,
};
use objc2_core_bluetooth::{CBManagerAuthorization, CBManagerState};

use super::*;
use crate::connection::{ConnectTransition, handle_adapter_state_change, handle_connected};
use bleng_core::InitializeCommand;

const DK_A: &str = "RF-Test-A";
const READ_ONLY_UUID: &str = "fff30000-0000-4000-8000-000000000000";

struct ChannelSink(mpsc::Sender<BleEvent>);

impl BleEventSink for ChannelSink {
    fn on_event(&self, event: BleEvent) -> Result<(), EventSinkError> {
        self.0.send(event).map_err(|_| EventSinkError::Rejected {
            detail: "recovery test receiver closed".to_owned(),
        })
    }
}

struct Events(mpsc::Receiver<BleEvent>);

impl Events {
    fn wait<T>(&self, what: &str, select: impl Fn(BleEvent) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for {what}"));
            let event = self
                .0
                .recv_timeout(remaining)
                .unwrap_or_else(|error| panic!("waiting for {what}: {error}"));
            match event {
                BleEvent::BackendError { .. }
                | BleEvent::CommandCompleted { error: Some(_), .. }
                | BleEvent::ScanStopped {
                    result: ScanStopResult::Err { .. },
                    ..
                } => panic!("waiting for {what}: {event:?}"),
                _ => {
                    if let Some(value) = select(event) {
                        return value;
                    }
                }
            }
        }
    }

    fn snapshot(&self, command: Option<CommandId>, expected: AdapterState) {
        self.wait("adapter snapshot", |event| match event {
            BleEvent::AdapterSnapshotChanged {
                command_id,
                snapshot,
            } if command_id == command && snapshot.state == expected => Some(()),
            _ => None,
        });
    }

    fn link(&self, id: ConnectionId, command: Option<CommandId>) -> ConnectionStateResult {
        self.wait("link transition", |event| match event {
            BleEvent::ConnectionStateChanged {
                result:
                    ConnectionStateResult::Ok {
                        state: ConnectionState::Connecting | ConnectionState::Disconnecting,
                    },
                ..
            } => None,
            BleEvent::ConnectionStateChanged {
                command_id,
                connection_id,
                result,
            } if connection_id == id && command_id == command => Some(result),
            _ => None,
        })
    }
}

fn scan_dk_a(gate: &BackendGate, events: &Events, start: u64) -> PeripheralId {
    let scan_session_id = ScanSessionId { value: start };
    gate.dispatch(StartScanCommand {
        command_id: CommandId { value: start },
        scan_session_id,
        options: ScanOptions {
            exact_name: Some(DK_A.to_owned()),
            ..ScanOptions::default()
        },
    })
    .expect("start DK-A scan");
    let id = events.wait("DK-A advertisement", |event| match event {
        BleEvent::AdvertisementObserved { advertisement }
            if advertisement.scan_session_id == scan_session_id
                && advertisement.local_name.as_deref() == Some(DK_A) =>
        {
            Some(advertisement.peripheral_id)
        }
        _ => None,
    });
    gate.dispatch(StopScanCommand {
        command_id: CommandId { value: start + 1 },
        scan_session_id,
    })
    .expect("stop DK-A scan");
    events.wait("scan stopped", |event| match event {
        BleEvent::ScanStopped {
            scan_id,
            result: ScanStopResult::Ok { .. },
        } if scan_id == scan_session_id => Some(()),
        _ => None,
    });
    id
}

#[test]
#[ignore = "needs a powered-on macOS Bluetooth adapter and existing privacy permission"]
fn still_retained_manager_keeps_quarantine_and_responds_to_disposal() {
    let backend = Arc::new(AppleBackend::new().unwrap());
    let (sender, receiver) = mpsc::channel();
    let events = Events(receiver);
    let gate = BackendGate::new(backend.clone(), Arc::new(ChannelSink(sender))).unwrap();
    let init = CommandId { value: 1 };
    gate.dispatch(InitializeCommand { command_id: init })
        .unwrap();
    events.snapshot(Some(init), AdapterState::PoweredOn);
    let old = backend.shared.act(|state, events| {
        let link = ConnectionId { value: 7 };
        state.insert_connection(Connection::new(
            link,
            PeripheralId { value: 3 },
            "retained".to_owned(),
            CommandId { value: 2 },
        ));
        handle_connected(state, link, events);
        let auth = CBManagerAuthorization::AllowedAlways;
        handle_adapter_state_change(state, CBManagerState::PoweredOff, auth, events);
        assert!(state.queue_recovery(CBManagerState::PoweredOn, auth));
        state.manager.clone().unwrap()
    });
    backend.controller.schedule_replacement();
    events.snapshot(None, AdapterState::PoweredOff);
    events.snapshot(None, AdapterState::PoweredOn);
    backend.shared.act(|state, _| {
        assert!(std::ptr::eq(
            state.manager.as_ref().unwrap().as_ref(),
            old.as_ref()
        ));
        assert_eq!(state.recovery, Recovery::Idle);
        assert!(state.admit_new_link("retained").is_err());
        assert!(state.admit_new_link("independent").is_ok());
    });
    drop(old);
    gate.dispose().unwrap();
    assert!(gate.active_resource_counts().iter().all(|(_, n)| *n == 0));
    AppleBackend::new().expect("lease available immediately after disposal");
}

#[test]
#[ignore = "needs macOS Bluetooth permission and the nRF52840 multifunction DK-A advertising"]
fn replaces_manager_after_simulated_link_loss_and_reads_dk_a() {
    let backend = Arc::new(AppleBackend::new().expect("exclusive Apple backend"));
    let (sender, receiver) = mpsc::channel();
    let events = Events(receiver);
    let gate = BackendGate::new(backend.clone(), Arc::new(ChannelSink(sender))).expect("bind gate");
    let init = CommandId { value: 1 };
    gate.dispatch(InitializeCommand { command_id: init })
        .expect("initialize");
    events.snapshot(Some(init), AdapterState::PoweredOn);
    let stale = scan_dk_a(&gate, &events, 2);

    // Model a connected peer with no native disconnect callback. Retaining the old delegate
    // prevents address reuse during comparison. No manager or peripheral escapes this action.
    let lost = ConnectionId { value: 1 };
    let simulated = CommandId { value: 4 };
    let (old_delegate, identifier) = backend.shared.act(|state, events| {
        let delegate = state.delegate.clone().expect("initial delegate");
        let identifier = identifier_of(state.peripheral(stale).expect("scanned DK-A").as_ref());
        state.insert_connection(Connection::new(lost, stale, identifier.clone(), simulated));
        assert_eq!(
            handle_connected(state, lost, events),
            ConnectTransition::SetDelegate
        );
        let auth = CBManagerAuthorization::AllowedAlways;
        let invalidated =
            handle_adapter_state_change(state, CBManagerState::PoweredOff, auth, events);
        assert!(invalidated.is_empty());
        assert!(state.is_quarantined(&identifier));
        assert!(state.queue_recovery(CBManagerState::PoweredOn, auth));
        (delegate, identifier)
    });
    backend.controller.schedule_replacement();

    assert_eq!(
        events.link(lost, Some(simulated)),
        ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        }
    );
    events.snapshot(None, AdapterState::PoweredOff);
    assert!(matches!(
        events.link(lost, None),
        ConnectionStateResult::Err { .. }
    ));
    events.snapshot(None, AdapterState::PoweredOn);
    backend.shared.act(|state, _| {
        let current = state.delegate.as_ref().expect("replacement delegate");
        assert!(!std::ptr::eq(old_delegate.as_ref(), current.as_ref()));
        assert!(!state.is_quarantined(&identifier));
        assert!(state.peripheral(stale).is_none());
    });
    drop(old_delegate);
    let rejected = gate.dispatch(ConnectCommand {
        command_id: CommandId { value: 5 },
        connection_id: ConnectionId { value: 2 },
        peripheral_id: stale,
        auto_connect: false,
    });
    assert!(matches!(
        rejected,
        Err(CommandDispatchError::InvalidRequest { .. })
    ));

    let fresh = scan_dk_a(&gate, &events, 6);
    assert_ne!(fresh, stale);
    backend.shared.act(|state, _| {
        let peer = state.peripheral(fresh).expect("rediscovered DK-A");
        assert_eq!(identifier_of(peer.as_ref()), identifier);
    });
    let connection_id = ConnectionId { value: 3 };
    let connect = CommandId { value: 8 };
    gate.dispatch(ConnectCommand {
        command_id: connect,
        connection_id,
        peripheral_id: fresh,
        auto_connect: false,
    })
    .expect("connect to rediscovered DK-A");
    assert_eq!(
        events.link(connection_id, Some(connect)),
        ConnectionStateResult::Ok {
            state: ConnectionState::Connected,
        }
    );

    let gatt_session_id = GattSessionId { value: 1 };
    let discover = CommandId { value: 9 };
    gate.dispatch(DiscoverGattCommand {
        command_id: discover,
        connection_id,
        gatt_session_id,
    })
    .expect("discover GATT");
    let database = events.wait("GATT discovery", |event| match event {
        BleEvent::GattDiscovered {
            command_id,
            database,
        } if command_id == discover => Some(database),
        _ => None,
    });
    assert_eq!(database.connection_id, connection_id);
    assert_eq!(database.gatt_session_id, gatt_session_id);
    let characteristic_id = database
        .services
        .iter()
        .flat_map(|service| &service.characteristics)
        .find(|characteristic| characteristic.uuid.value == READ_ONLY_UUID)
        .expect("DK-A read-only characteristic")
        .id;
    let read = CommandId { value: 10 };
    gate.dispatch(ReadCharacteristicCommand {
        command_id: read,
        connection_id,
        gatt_session_id,
        characteristic_id,
    })
    .expect("read DK-A");
    let result = events.wait("characteristic read", |event| match event {
        BleEvent::CharacteristicRead { command_id, .. } if command_id == read => Some(event),
        _ => None,
    });
    assert_eq!(
        result,
        BleEvent::CharacteristicRead {
            command_id: read,
            connection_id,
            gatt_session_id,
            characteristic_id,
            value: b"READ_1".to_vec(),
        }
    );

    let disconnect = CommandId { value: 11 };
    gate.dispatch(DisconnectCommand {
        command_id: disconnect,
        connection_id,
    })
    .expect("disconnect DK-A");
    assert_eq!(
        events.link(connection_id, Some(disconnect)),
        ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        }
    );
    gate.dispose().expect("dispose");
    assert_eq!(
        gate.active_resource_counts(),
        bleng_backend_kit::resource_counts(0, 0, 0, 0)
    );
}
