//! State model and fixed fixture constants for the in-memory [`FakeBackend`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bleng_backend_kit::shared::{CompletedHistory, EventSink};
use bleng_core::{
    AdapterSnapshot, AdapterState, AuthorizationState, BackendEventIngressHandle, BleErrorCategory,
    BleEvent, BlePhy, BluetoothUuid, CharacteristicProperties, CommandDispatchError, ConnectionId,
    DeviceRecord, GattCharacteristic, GattCharacteristicId, GattDatabase, GattDescriptor,
    GattDescriptorId, GattService, GattServiceId, GattSessionId, PhyInfo,
    ReadCharacteristicCommand,
};

pub(crate) const FAKE_SERVICE_UUID: &str = "fff0";
pub(crate) const FAKE_CHARACTERISTIC_UUID: &str = "fff1";
/// The characteristic's own CCCD: reading it shows what the peer currently accepts.
pub(crate) const FAKE_CCCD_UUID: &str = "2902";
pub(crate) const FAKE_PERIPHERAL_ID: u64 = 1;
/// A peripheral whose link drops immediately after the connect confirms, so a
/// passive (unrequested) end can be exercised without a radio.
pub(crate) const FAKE_FLAKY_PERIPHERAL_ID: u64 = 99;
/// A peripheral whose connect is never answered. It exists so cancellation can be
/// exercised for real: the command stays open until `cancel_operation` (or the
/// caller's timeout) ends it, like a peer that walked away mid-connect.
pub const BLOCKED_PERIPHERAL_ID: u64 = 98;
/// A second *connectable* peer. It is advertised only when a scan asks for its service,
/// so a lease can hold two links without changing what an unfiltered scan reports.
pub const SECOND_PERIPHERAL_ID: u64 = 97;
/// A peer that refuses the connect: the platform answers the connect command with a failure
/// instead of a link. Advertised only when a scan asks for its service.
pub const REFUSING_PERIPHERAL_ID: u64 = 96;
/// Service that selects the blocked peer. Unfiltered scans never see it, so every
/// existing `count: 1` assertion still holds. Custom 128-bit UUIDs, like the DK fixtures.
pub(crate) const BLOCKED_SERVICE_UUID: &str = "fd980000-0000-4000-8000-000000000000";
/// Service that selects the second connectable peer.
pub(crate) const SECOND_SERVICE_UUID: &str = "fd990000-0000-4000-8000-000000000000";
/// Service that selects the peer which drops its own link right after the connect confirms.
/// Like the two above, it is advertised only when a scan asks for it.
pub(crate) const FLAKY_SERVICE_UUID: &str = "fd9a0000-0000-4000-8000-000000000000";
/// Service that selects the peer that refuses to connect.
pub(crate) const REFUSING_SERVICE_UUID: &str = "fd9b0000-0000-4000-8000-000000000000";
pub(crate) const FAKE_SERVICE_ID: u64 = 1;
pub(crate) const FAKE_CHARACTERISTIC_ID: u64 = 2;
pub(crate) const FAKE_DESCRIPTOR_ID: u64 = 3;
pub(crate) const FAKE_INITIAL_VALUE: &[u8] = b"hello";
pub(crate) const CCCD_NONE: &[u8] = &[0, 0];
pub(crate) const CCCD_NOTIFICATION: &[u8] = &[1, 0];
pub(crate) const CCCD_INDICATION: &[u8] = &[2, 0];
pub(crate) const FAKE_RSSI: i16 = -50;
/// The fake link's ceiling for MTU negotiation.
pub(crate) const FAKE_MAX_MTU: u16 = 517;

pub(crate) fn uuid(value: &str) -> BluetoothUuid {
    BluetoothUuid::canonicalize(value).expect("the fake UUIDs are fixed, canonicalizable constants")
}

pub(crate) fn gatt_database(connection_id: u64, gatt_session_id: u64) -> GattDatabase {
    GattDatabase {
        connection_id: ConnectionId {
            value: connection_id,
        },
        gatt_session_id: GattSessionId {
            value: gatt_session_id,
        },
        services: vec![GattService {
            id: GattServiceId {
                value: FAKE_SERVICE_ID,
            },
            uuid: uuid(FAKE_SERVICE_UUID),
            primary: true,
            characteristics: vec![GattCharacteristic {
                id: GattCharacteristicId {
                    value: FAKE_CHARACTERISTIC_ID,
                },
                uuid: uuid(FAKE_CHARACTERISTIC_UUID),
                properties: CharacteristicProperties {
                    readable: true,
                    writable_with_response: true,
                    writable_without_response: true,
                    notifiable: true,
                    indicatable: true,
                },
                descriptors: vec![GattDescriptor {
                    id: GattDescriptorId {
                        value: FAKE_DESCRIPTOR_ID,
                    },
                    uuid: uuid(FAKE_CCCD_UUID),
                }],
            }],
        }],
    }
}

pub(crate) struct FakeLinkState {
    pub(crate) peripheral_id: u64,
    pub(crate) mtu: u16,
    pub(crate) phy: PhyInfo,
    pub(crate) gatt_session: Option<GattSessionId>,
    pub(crate) subscription: Option<bleng_core::SubscriptionId>,
    pub(crate) gatt_values: HashMap<u64, Vec<u8>>,
    pub(crate) descriptor_values: HashMap<u64, Vec<u8>>,
}

impl FakeLinkState {
    pub(crate) fn new(peripheral_id: u64) -> Self {
        Self {
            peripheral_id,
            mtu: FAKE_MAX_MTU,
            phy: PhyInfo {
                tx_phy: BlePhy::Le1m,
                rx_phy: BlePhy::Le1m,
            },
            gatt_session: None,
            subscription: None,
            gatt_values: HashMap::new(),
            descriptor_values: HashMap::new(),
        }
    }

    pub(crate) fn clear_subscription(&mut self) {
        if self.subscription.take().is_some() {
            self.descriptor_values
                .insert(FAKE_DESCRIPTOR_ID, CCCD_NONE.to_vec());
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum BlockedOp {
    Connect(ConnectionId),
    Read(ReadCharacteristicCommand),
}

impl BlockedOp {
    pub(crate) fn connection_id(self) -> ConnectionId {
        match self {
            Self::Connect(id) => id,
            Self::Read(command) => command.connection_id,
        }
    }
}

#[derive(Default)]
pub(crate) struct FakeState {
    pub(crate) ingress: Option<Arc<BackendEventIngressHandle>>,
    pub(crate) initialized: bool,
    pub(crate) disposed: bool,
    pub(crate) links: HashMap<u64, FakeLinkState>,
    pub(crate) bonded: HashSet<u64>,
    pub(crate) adapter_powered: bool,
    /// Connect or read commands held open until cancelled, invalidated, or disconnected.
    pub(crate) blocked: HashMap<u64, BlockedOp>,
    pub(crate) hold_next_read: bool,
    /// Bounded history of recently emitted `CommandCompleted` IDs for `CancelOutcome::AlreadyTerminal`.
    pub(crate) completed: CompletedHistory,
}

impl EventSink for FakeState {
    fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>> {
        self.ingress.clone()
    }

    fn observe_emitted(&mut self, events: &[BleEvent]) {
        self.completed.observe_events(events);
    }
}

impl FakeState {
    pub(crate) fn adapter_snapshot(&self) -> AdapterSnapshot {
        AdapterSnapshot {
            state: if self.adapter_powered {
                AdapterState::PoweredOn
            } else {
                AdapterState::PoweredOff
            },
            scan_authorization: AuthorizationState::Authorized,
            connection_authorization: AuthorizationState::Authorized,
            name: Some("Fake Adapter".to_owned()),
        }
    }

    pub(crate) fn inventory_records(&self) -> Vec<DeviceRecord> {
        let connected_peripherals: HashSet<u64> =
            self.links.values().map(|link| link.peripheral_id).collect();
        let mut records = vec![DeviceRecord {
            key: FAKE_PERIPHERAL_ID.to_string(),
            platform_id: Some("fake-platform-peer".to_owned()),
            local_name: Some("FakePeripheral".to_owned()),
            connected: connected_peripherals.contains(&FAKE_PERIPHERAL_ID),
            bonded: self.bonded.contains(&FAKE_PERIPHERAL_ID),
        }];
        if connected_peripherals.contains(&SECOND_PERIPHERAL_ID)
            || self.bonded.contains(&SECOND_PERIPHERAL_ID)
        {
            records.push(DeviceRecord {
                key: SECOND_PERIPHERAL_ID.to_string(),
                platform_id: Some("fake-second-platform-peer".to_owned()),
                local_name: Some("FakeSecondPeer".to_owned()),
                connected: connected_peripherals.contains(&SECOND_PERIPHERAL_ID),
                bonded: self.bonded.contains(&SECOND_PERIPHERAL_ID),
            });
        }
        records
    }

    pub(crate) fn require_open(&self) -> Result<(), CommandDispatchError> {
        if self.disposed {
            Err(CommandDispatchError::Closed)
        } else {
            Ok(())
        }
    }

    pub(crate) fn require_link(
        &self,
        connection_id: ConnectionId,
    ) -> Result<&FakeLinkState, CommandDispatchError> {
        self.links.get(&connection_id.value).ok_or_else(|| {
            bleng_backend_kit::invalid_state("connection lifecycle is not connected")
        })
    }

    pub(crate) fn require_link_mut(
        &mut self,
        connection_id: ConnectionId,
    ) -> Result<&mut FakeLinkState, CommandDispatchError> {
        self.links.get_mut(&connection_id.value).ok_or_else(|| {
            bleng_backend_kit::invalid_state("connection lifecycle is not connected")
        })
    }

    pub(crate) fn require_gatt_session(
        &self,
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        operation: &str,
    ) -> Result<&FakeLinkState, CommandDispatchError> {
        let link = self.require_link(connection_id)?;
        if link.gatt_session != Some(gatt_session_id) {
            return Err(bleng_backend_kit::invalid_state(&format!(
                "the GATT session is not the current one for {operation}"
            )));
        }
        Ok(link)
    }

    pub(crate) fn require_characteristic(
        &self,
        connection_id: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        operation: &str,
    ) -> Result<&FakeLinkState, CommandDispatchError> {
        let link = self.require_gatt_session(connection_id, session, operation)?;
        if characteristic.value != FAKE_CHARACTERISTIC_ID {
            return Err(bleng_backend_kit::invalid_state(
                "characteristic was not discovered",
            ));
        }
        Ok(link)
    }

    pub(crate) fn require_descriptor(
        &self,
        connection_id: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
        operation: &str,
    ) -> Result<&FakeLinkState, CommandDispatchError> {
        let link =
            self.require_characteristic(connection_id, session, characteristic, operation)?;
        if descriptor.value != FAKE_DESCRIPTOR_ID {
            return Err(bleng_backend_kit::invalid_state(
                "descriptor was not discovered",
            ));
        }
        Ok(link)
    }

    /// Retires any held GATT read for `connection_id` (optionally scoped to `session`), emitting
    /// `OperationAborted` before any subsequent invalidation or rediscovery event.
    pub(crate) fn retire_held_reads(
        &mut self,
        connection_id: ConnectionId,
        session: Option<GattSessionId>,
        message: &str,
        events: &mut Vec<BleEvent>,
    ) {
        let held: Vec<u64> = self
            .blocked
            .iter()
            .filter_map(|(&cmd, &op)| match op {
                BlockedOp::Read(read)
                    if read.connection_id == connection_id
                        && session.is_none_or(|s| read.gatt_session_id == s) =>
                {
                    Some(cmd)
                }
                _ => None,
            })
            .collect();
        for cmd in held {
            self.blocked.remove(&cmd);
            events.push(bleng_backend_kit::command_completed(
                bleng_core::CommandId { value: cmd },
                Some(bleng_backend_kit::event_error(
                    BleErrorCategory::OperationAborted,
                    message,
                )),
            ));
        }
    }
}
