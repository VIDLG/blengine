//! An in-memory `BleBackend`: a radio that never touches a radio.
//!
//! This is a **test and sample** double, not a platform backend. It exists so the daemon, the
//! adapters and the sample binaries can be exercised end to end without hardware, and it is
//! **not RF evidence**: nothing here is evidence about a real controller, a real peer or a real
//! stack. It advertises one fixed peripheral, accepts a connection to it, exposes one fixed GATT
//! service/characteristic, echoes writes back on read, and models the rest of the contract
//! honestly: the adapter powers on and off, bonds are created and removed, the `connected`/`bonded`
//! inventories follow its own state, and MTU/priority/cache-refresh answer with the values a peer
//! would report. What a generic platform cannot express — a companion-device association, or
//! cancelling an operation it is not deliberately holding open — is a typed `NotSupported`.
//!
//! It lives in its own crate so no production library can carry it by accident: `bleng` links it
//! only behind the off-by-default `in-memory-backend` feature, and callers that want to inject it
//! directly pass it through `Bleng::open`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bleng_backend_kit::notifications::{self, PendingAccess};
use bleng_backend_kit::shared::{CompletedHistory, EventSink, Shared};
use bleng_core::{
    AdapterSnapshot, AdapterState, AdoptPlatformCommand, AdvertisementObservation,
    AuthorizationState, BackendCapabilities, BackendError, BackendEventIngressHandle, BleBackend,
    BleCommand, BleErrorCategory, BleEvent, BleEventError, BlePhy, BluetoothUuid, BondState,
    CancelOperationRequest, CancelOutcome, CharacteristicProperties, CommandDispatchError,
    ConnectCommand, ConnectionId, ConnectionState, ConnectionStateResult, CreateBondCommand,
    DeviceQueryKind, DeviceRecord, DisconnectCommand, DiscoverGattCommand, GattCharacteristic,
    GattCharacteristicId, GattDatabase, GattDescriptor, GattDescriptorId, GattService,
    GattServiceId, GattSessionId, InitializeCommand, MtuCommand, MtuInfo, NotificationAction,
    NotificationMode, NotificationModeRequest, NotificationState, PeripheralId, PhyCommand,
    PhyInfo, PhyMask, Platform, QueryDevicesCommand, ReadCharacteristicCommand,
    ReadDescriptorCommand, ReadRssiCommand, RefreshGattCacheCommand, RemoveBondCommand,
    ScanStopReason, ScanStopResult, SetConnectionPriorityCommand, SetNotificationsCommand,
    StartScanCommand, StopScanCommand, WriteCharacteristicCommand, WriteDescriptorCommand,
};

const FAKE_SERVICE_UUID: &str = "fff0";
const FAKE_CHARACTERISTIC_UUID: &str = "fff1";
/// The characteristic's own CCCD: reading it shows what the peer currently accepts.
const FAKE_CCCD_UUID: &str = "2902";
const FAKE_PERIPHERAL_ID: u64 = 1;
/// A peripheral whose link drops immediately after the connect confirms, so a
/// passive (unrequested) end can be exercised without a radio.
const FAKE_FLAKY_PERIPHERAL_ID: u64 = 99;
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
const BLOCKED_SERVICE_UUID: &str = "fd980000-0000-4000-8000-000000000000";
/// Service that selects the second connectable peer.
const SECOND_SERVICE_UUID: &str = "fd990000-0000-4000-8000-000000000000";
/// Service that selects the peer which drops its own link right after the connect confirms.
/// Like the two above, it is advertised only when a scan asks for it.
const FLAKY_SERVICE_UUID: &str = "fd9a0000-0000-4000-8000-000000000000";
/// Service that selects the peer that refuses to connect.
const REFUSING_SERVICE_UUID: &str = "fd9b0000-0000-4000-8000-000000000000";
const FAKE_SERVICE_ID: u64 = 1;
const FAKE_CHARACTERISTIC_ID: u64 = 2;
const FAKE_DESCRIPTOR_ID: u64 = 3;
const FAKE_INITIAL_VALUE: &[u8] = b"hello";
const CCCD_NONE: &[u8] = &[0, 0];
const CCCD_NOTIFICATION: &[u8] = &[1, 0];
const CCCD_INDICATION: &[u8] = &[2, 0];
const FAKE_RSSI: i16 = -50;
/// The fake link's ceiling for MTU negotiation.
const FAKE_MAX_MTU: u16 = 517;

struct FakeLinkState {
    peripheral_id: u64,
    mtu: u16,
    phy: PhyInfo,
    gatt_session: Option<GattSessionId>,
    subscription: Option<bleng_core::SubscriptionId>,
    gatt_values: HashMap<u64, Vec<u8>>,
    descriptor_values: HashMap<u64, Vec<u8>>,
}

impl FakeLinkState {
    fn new(peripheral_id: u64) -> Self {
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

    fn clear_subscription(&mut self) {
        if self.subscription.take().is_some() {
            self.descriptor_values
                .insert(FAKE_DESCRIPTOR_ID, CCCD_NONE.to_vec());
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum BlockedOp {
    Connect(ConnectionId),
    Read(ReadCharacteristicCommand),
}

impl BlockedOp {
    fn connection_id(self) -> ConnectionId {
        match self {
            Self::Connect(id) => id,
            Self::Read(command) => command.connection_id,
        }
    }
}

#[derive(Default)]
struct FakeState {
    ingress: Option<Arc<BackendEventIngressHandle>>,
    initialized: bool,
    disposed: bool,
    links: HashMap<u64, FakeLinkState>,
    bonded: HashSet<u64>,
    adapter_powered: bool,
    /// Connect or read commands held open until cancelled or disconnected.
    blocked: HashMap<u64, BlockedOp>,
    hold_next_read: bool,
    /// Bounded history of recently emitted `CommandCompleted` IDs for `CancelOutcome::AlreadyTerminal`.
    completed: CompletedHistory,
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
    fn adapter_snapshot(&self) -> AdapterSnapshot {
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

    fn inventory_records(&self) -> Vec<DeviceRecord> {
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

    fn require_characteristic(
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

    fn require_open(&self) -> Result<(), CommandDispatchError> {
        if self.disposed {
            Err(CommandDispatchError::Closed)
        } else {
            Ok(())
        }
    }

    fn require_gatt_session(
        &self,
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        operation: &str,
    ) -> Result<&FakeLinkState, CommandDispatchError> {
        let Some(link) = self.links.get(&connection_id.value) else {
            return Err(bleng_backend_kit::invalid_state(
                "connection lifecycle is not connected",
            ));
        };
        if link.gatt_session != Some(gatt_session_id) {
            return Err(bleng_backend_kit::invalid_state(&format!(
                "the GATT session is not the current one for {operation}"
            )));
        }
        Ok(link)
    }
}

/// The single in-memory backend. Construction is infallible.
///
/// Uses [`Shared`] (`bleng-backend-kit`) so all state mutations happen atomically under one mutex
/// and all events are delivered strictly after unlocking, matching `AppleBackend` and `AndroidBackend`.
pub struct FakeBackend {
    shared: Shared<FakeState>,
    value_callbacks: bleng_core::ValueCallbackMode,
}

impl FakeBackend {
    pub fn new() -> Self {
        Self::with_value_callbacks(bleng_core::ValueCallbackMode::Exclusive)
    }

    pub fn with_value_callbacks(value_callbacks: bleng_core::ValueCallbackMode) -> Self {
        Self {
            value_callbacks,
            shared: Shared::new(FakeState::default()),
        }
    }

    /// Parks the next `read_characteristic` command in `blocked` until `cancel_operation` or
    /// disposal releases it.
    pub fn hold_next_read(&self) {
        self.shared.act(|state, _events| {
            state.hold_next_read = true;
        });
    }

    fn gatt_database(&self, connection_id: u64, gatt_session_id: u64) -> GattDatabase {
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
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn uuid(value: &str) -> BluetoothUuid {
    BluetoothUuid::canonicalize(value).expect("the fake UUIDs are fixed, canonicalizable constants")
}

fn unsupported(operation: &str) -> CommandDispatchError {
    CommandDispatchError::NotSupported {
        detail: format!("the fake backend does not implement {operation}"),
    }
}

impl FakeBackend {
    fn initialize(&self, command: InitializeCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            state.initialized = true;
            state.adapter_powered = true;
            events.push(BleEvent::AdapterSnapshotChanged {
                command_id: Some(command.command_id),
                snapshot: state.adapter_snapshot(),
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn query_devices(&self, command: QueryDevicesCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let records = state.inventory_records();
            let devices = match command.kind {
                DeviceQueryKind::Connected => records.into_iter().filter(|r| r.connected).collect(),
                DeviceQueryKind::Bonded => records.into_iter().filter(|r| r.bonded).collect(),
                DeviceQueryKind::Companion => {
                    return Err(unsupported("query_devices(companion)"));
                }
            };
            events.push(BleEvent::DevicesListed {
                command_id: command.command_id,
                devices,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn adopt_platform(&self, command: AdoptPlatformCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let matched = state
                .inventory_records()
                .into_iter()
                .find(|r| r.platform_id.as_deref() == Some(command.platform_id.as_str()))
                .and_then(|r| r.key.parse::<u64>().ok());
            if let Some(id) = matched {
                events.push(BleEvent::PlatformPeerAdopted {
                    command_id: command.command_id,
                    peripheral_id: PeripheralId { value: id },
                });
                events.push(BleEvent::CommandCompleted {
                    command_id: command.command_id,
                    error: None,
                });
            } else {
                events.push(BleEvent::CommandCompleted {
                    command_id: command.command_id,
                    error: Some(BleEventError {
                        category: BleErrorCategory::NotFound,
                        message: "the fake backend never allocated this platform identity"
                            .to_owned(),
                        platform_details: None,
                    }),
                });
            }
            Ok(())
        })
    }

    fn start_scan(&self, command: StartScanCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let scan_id = command.scan_session_id;
            events.push(BleEvent::ScanStarted {
                command_id: command.command_id,
                scan_id,
            });
            let advertisement = AdvertisementObservation {
                scan_session_id: scan_id,
                peripheral_id: PeripheralId {
                    value: FAKE_PERIPHERAL_ID,
                },
                local_name: Some("FakePeripheral".to_owned()),
                advertised_services: vec![uuid(FAKE_SERVICE_UUID)],
                manufacturer_data: Vec::new(),
                service_data: Vec::new(),
                rssi: Some(-50),
                connectable: Some(true),
            };
            if bleng_backend_kit::scan::matches_advertisement(&command.options, &advertisement) {
                events.push(BleEvent::AdvertisementObserved { advertisement });
            }
            for (peripheral, name, service) in [
                (
                    BLOCKED_PERIPHERAL_ID,
                    "FakeBlockedPeer",
                    BLOCKED_SERVICE_UUID,
                ),
                (SECOND_PERIPHERAL_ID, "FakeSecondPeer", SECOND_SERVICE_UUID),
                (
                    FAKE_FLAKY_PERIPHERAL_ID,
                    "FakeFlakyPeer",
                    FLAKY_SERVICE_UUID,
                ),
                (
                    REFUSING_PERIPHERAL_ID,
                    "FakeRefusingPeer",
                    REFUSING_SERVICE_UUID,
                ),
            ] {
                let service = uuid(service);
                if !command.options.service_uuids.contains(&service) {
                    continue;
                }
                let advertisement = AdvertisementObservation {
                    scan_session_id: scan_id,
                    peripheral_id: PeripheralId { value: peripheral },
                    local_name: Some(name.to_owned()),
                    advertised_services: vec![service],
                    manufacturer_data: Vec::new(),
                    service_data: Vec::new(),
                    rssi: Some(-60),
                    connectable: Some(true),
                };
                if bleng_backend_kit::scan::matches_advertisement(&command.options, &advertisement)
                {
                    events.push(BleEvent::AdvertisementObserved { advertisement });
                }
            }
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn stop_scan(&self, command: StopScanCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            events.push(BleEvent::ScanStopped {
                scan_id: command.scan_session_id,
                result: ScanStopResult::Ok {
                    reason: ScanStopReason::Requested {
                        command_id: command.command_id,
                    },
                },
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn connect(&self, command: ConnectCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            if command.auto_connect {
                return Err(CommandDispatchError::NotSupported {
                    detail: "the dev fake cannot model a standing auto-connect link".to_owned(),
                });
            }
            if command.peripheral_id.value == BLOCKED_PERIPHERAL_ID {
                state.blocked.insert(
                    command.command_id.value,
                    BlockedOp::Connect(command.connection_id),
                );
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command.command_id),
                    connection_id: command.connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Connecting,
                    },
                });
                return Ok(());
            }
            if command.peripheral_id.value == REFUSING_PERIPHERAL_ID {
                let error = BleEventError {
                    category: BleErrorCategory::Connection,
                    message: "the peer refused the connection".to_owned(),
                    platform_details: None,
                };
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command.command_id),
                    connection_id: command.connection_id,
                    result: ConnectionStateResult::Err {
                        error: error.clone(),
                    },
                });
                events.push(BleEvent::CommandCompleted {
                    command_id: command.command_id,
                    error: Some(error),
                });
                return Ok(());
            }
            if command.peripheral_id.value != FAKE_FLAKY_PERIPHERAL_ID {
                state.links.insert(
                    command.connection_id.value,
                    FakeLinkState::new(command.peripheral_id.value),
                );
            }
            for link_state in [ConnectionState::Connecting, ConnectionState::Connected] {
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command.command_id),
                    connection_id: command.connection_id,
                    result: ConnectionStateResult::Ok { state: link_state },
                });
            }
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            if command.peripheral_id.value == FAKE_FLAKY_PERIPHERAL_ID {
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: None,
                    connection_id: command.connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                });
            }
            Ok(())
        })
    }

    fn disconnect(&self, command: DisconnectCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            state.links.remove(&command.connection_id.value);
            let pending_cmds: Vec<(u64, BlockedOp)> = state
                .blocked
                .iter()
                .filter_map(|(&cmd, &op)| {
                    (op.connection_id() == command.connection_id).then_some((cmd, op))
                })
                .collect();
            for (cmd, op) in pending_cmds {
                state.blocked.remove(&cmd);
                let message = match op {
                    BlockedOp::Connect(_) => "the pending connect was cancelled by disconnect",
                    BlockedOp::Read(_) => "the held read was aborted by disconnect",
                };
                events.push(BleEvent::CommandCompleted {
                    command_id: bleng_core::CommandId { value: cmd },
                    error: Some(BleEventError {
                        category: BleErrorCategory::Cancelled,
                        message: message.to_owned(),
                        platform_details: None,
                    }),
                });
            }
            events.push(BleEvent::ConnectionStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn discover_gatt(&self, command: DiscoverGattCommand) -> Result<(), CommandDispatchError> {
        let database =
            self.gatt_database(command.connection_id.value, command.gatt_session_id.value);
        self.shared.act(|state, events| {
            state.require_open()?;
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.clear_subscription();
                link.gatt_session = Some(command.gatt_session_id);
            }
            events.push(BleEvent::GattDiscovered {
                command_id: command.command_id,
                database,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn read_characteristic(
        &self,
        command: ReadCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let link = state.require_characteristic(
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "read characteristic",
            )?;
            notifications::validate_read(
                self.value_callbacks,
                command.characteristic_id,
                link.subscription.is_some(),
                std::iter::empty(),
            )?;
            if state.hold_next_read {
                state.hold_next_read = false;
                state
                    .blocked
                    .insert(command.command_id.value, BlockedOp::Read(command));
                return Ok(());
            }
            let value = link
                .gatt_values
                .get(&command.characteristic_id.value)
                .cloned()
                .unwrap_or_else(|| FAKE_INITIAL_VALUE.to_vec());
            events.push(BleEvent::CharacteristicRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                gatt_session_id: command.gatt_session_id,
                characteristic_id: command.characteristic_id,
                value,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn write_characteristic(
        &self,
        command: WriteCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            state.require_characteristic(
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "write characteristic",
            )?;
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.gatt_values
                    .insert(command.characteristic_id.value, command.value.clone());
            }
            events.push(BleEvent::CharacteristicWritten {
                command_id: command.command_id,
                connection_id: command.connection_id,
                gatt_session_id: command.gatt_session_id,
                characteristic_id: command.characteristic_id,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn read_descriptor(&self, command: ReadDescriptorCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            state.require_gatt_session(
                command.connection_id,
                command.gatt_session_id,
                "read descriptor",
            )?;
            let value = state
                .links
                .get(&command.connection_id.value)
                .and_then(|link| link.descriptor_values.get(&command.descriptor_id.value))
                .cloned()
                .unwrap_or_else(|| CCCD_NONE.to_vec());
            events.push(BleEvent::DescriptorRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                gatt_session_id: command.gatt_session_id,
                characteristic_id: command.characteristic_id,
                descriptor_id: command.descriptor_id,
                value,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn write_descriptor(
        &self,
        command: WriteDescriptorCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            state.require_gatt_session(
                command.connection_id,
                command.gatt_session_id,
                "write descriptor",
            )?;
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.descriptor_values
                    .insert(command.descriptor_id.value, command.value.clone());
            }
            events.push(BleEvent::DescriptorWritten {
                command_id: command.command_id,
                connection_id: command.connection_id,
                gatt_session_id: command.gatt_session_id,
                characteristic_id: command.characteristic_id,
                descriptor_id: command.descriptor_id,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn set_notifications(
        &self,
        command: SetNotificationsCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let link = state.require_characteristic(
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "set notifications",
            )?;
            let reads = state.blocked.values().filter_map(|op| match op {
                BlockedOp::Read(read)
                    if read.connection_id == command.connection_id
                        && read.gatt_session_id == command.gatt_session_id =>
                {
                    Some(PendingAccess::Read(read.characteristic_id))
                }
                _ => None,
            });
            notifications::validate_subscription(
                &command,
                link.subscription
                    .into_iter()
                    .map(|id| (command.characteristic_id, id)),
                reads,
            )?;
            let link = state
                .links
                .get_mut(&command.connection_id.value)
                .expect("validated link");
            match command.action {
                NotificationAction::Enable { mode } => {
                    let actual_mode = match mode {
                        NotificationModeRequest::PlatformDefault
                        | NotificationModeRequest::RequireNotification => {
                            NotificationMode::Notification
                        }
                        NotificationModeRequest::RequireIndication => NotificationMode::Indication,
                    };
                    let value = match actual_mode {
                        NotificationMode::Notification => CCCD_NOTIFICATION,
                        NotificationMode::Indication => CCCD_INDICATION,
                    };
                    link.subscription = Some(command.subscription_id);
                    link.descriptor_values
                        .insert(FAKE_DESCRIPTOR_ID, value.to_vec());
                    events.push(BleEvent::NotificationStateChanged {
                        command_id: command.command_id,
                        connection_id: command.connection_id,
                        gatt_session_id: command.gatt_session_id,
                        subscription_id: command.subscription_id,
                        characteristic_id: command.characteristic_id,
                        state: NotificationState::Enabled {
                            actual_mode: Some(actual_mode),
                        },
                    });
                    events.push(BleEvent::CommandCompleted {
                        command_id: command.command_id,
                        error: None,
                    });
                    events.push(BleEvent::NotificationReceived {
                        connection_id: command.connection_id,
                        gatt_session_id: command.gatt_session_id,
                        subscription_id: command.subscription_id,
                        characteristic_id: command.characteristic_id,
                        value: b"notify".to_vec(),
                    });
                    return Ok(());
                }
                NotificationAction::Disable => {
                    link.clear_subscription();
                    events.push(BleEvent::NotificationStateChanged {
                        command_id: command.command_id,
                        connection_id: command.connection_id,
                        gatt_session_id: command.gatt_session_id,
                        subscription_id: command.subscription_id,
                        characteristic_id: command.characteristic_id,
                        state: NotificationState::Disabled,
                    });
                }
            }
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn read_rssi(&self, command: ReadRssiCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            events.push(BleEvent::RssiRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                rssi: FAKE_RSSI,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn mtu(&self, command: MtuCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let mtu = match command.request {
                Some(requested) => {
                    let negotiated = requested.min(FAKE_MAX_MTU);
                    if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                        link.mtu = negotiated;
                    }
                    negotiated
                }
                None => state
                    .links
                    .get(&command.connection_id.value)
                    .map_or(FAKE_MAX_MTU, |link| link.mtu),
            };
            events.push(BleEvent::MtuRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                info: MtuInfo {
                    mtu: Some(mtu),
                    maximum_write_with_response: Some(mtu.saturating_sub(3)),
                    maximum_write_without_response: Some(mtu.saturating_sub(3)),
                },
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn phy(&self, command: PhyCommand) -> Result<(), CommandDispatchError> {
        fn negotiate(mask: PhyMask) -> BlePhy {
            if mask.le2m {
                BlePhy::Le2m
            } else if mask.le1m {
                BlePhy::Le1m
            } else {
                BlePhy::LeCoded
            }
        }
        self.shared.act(|state, events| {
            state.require_open()?;
            let default_phy = PhyInfo {
                tx_phy: BlePhy::Le1m,
                rx_phy: BlePhy::Le1m,
            };
            let info = match command.request {
                Some(pref) => {
                    let negotiated = PhyInfo {
                        tx_phy: negotiate(pref.tx),
                        rx_phy: negotiate(pref.rx),
                    };
                    if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                        link.phy = negotiated;
                    }
                    negotiated
                }
                None => state
                    .links
                    .get(&command.connection_id.value)
                    .map_or(default_phy, |link| link.phy),
            };
            events.push(BleEvent::PhyRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                info,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn set_connection_priority(
        &self,
        command: SetConnectionPriorityCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let _ = command.priority;
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn create_bond(&self, command: CreateBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let peripheral_id = state
                .links
                .get(&command.connection_id.value)
                .map_or(FAKE_PERIPHERAL_ID, |link| link.peripheral_id);
            state.bonded.insert(peripheral_id);
            for bond_state in [BondState::Bonding, BondState::Bonded] {
                events.push(BleEvent::BondStateChanged {
                    command_id: Some(command.command_id),
                    connection_id: command.connection_id,
                    state: bond_state,
                });
            }
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn remove_bond(&self, command: RemoveBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let peripheral_id = state
                .links
                .get(&command.connection_id.value)
                .map_or(FAKE_PERIPHERAL_ID, |link| link.peripheral_id);
            state.bonded.remove(&peripheral_id);
            events.push(BleEvent::BondStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                state: BondState::None,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }

    fn refresh_gatt_cache(
        &self,
        command: RefreshGattCacheCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            if let Some(session) =
                state
                    .links
                    .get_mut(&command.connection_id.value)
                    .and_then(|link| {
                        link.clear_subscription();
                        link.gatt_session.take()
                    })
            {
                events.push(BleEvent::GattInvalidated {
                    connection_id: command.connection_id,
                    gatt_session_id: session,
                });
            }
            events.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
            Ok(())
        })
    }
}

impl BleBackend for FakeBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        Ok(BackendCapabilities {
            value_callbacks: self.value_callbacks,
            ..BackendCapabilities::new(Platform::Test)
        })
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.shared.act(|state, _events| {
            if state.disposed {
                return Err(BackendError::BackendAssembly {
                    detail: "the fake backend is already disposed".to_owned(),
                });
            }
            if state.ingress.is_some() {
                return Err(BackendError::BackendAssembly {
                    detail: "the fake backend event ingress may only be bound once".to_owned(),
                });
            }
            state.ingress = Some(ingress);
            Ok(())
        })
    }

    fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
        match command {
            BleCommand::Initialize(command) => self.initialize(command),
            BleCommand::QueryDevices(command) => self.query_devices(command),
            BleCommand::AdoptPlatform(command) => self.adopt_platform(command),
            BleCommand::StartScan(command) => self.start_scan(command),
            BleCommand::StopScan(command) => self.stop_scan(command),
            BleCommand::Connect(command) => self.connect(command),
            BleCommand::Disconnect(command) => self.disconnect(command),
            BleCommand::DiscoverGatt(command) => self.discover_gatt(command),
            BleCommand::ReadCharacteristic(command) => self.read_characteristic(command),
            BleCommand::WriteCharacteristic(command) => self.write_characteristic(command),
            BleCommand::ReadDescriptor(command) => self.read_descriptor(command),
            BleCommand::WriteDescriptor(command) => self.write_descriptor(command),
            BleCommand::SetNotifications(command) => self.set_notifications(command),
            BleCommand::ReadRssi(command) => self.read_rssi(command),
            BleCommand::Mtu(command) => self.mtu(command),
            BleCommand::Phy(command) => self.phy(command),
            BleCommand::SetConnectionPriority(command) => self.set_connection_priority(command),
            BleCommand::CreateBond(command) => self.create_bond(command),
            BleCommand::RemoveBond(command) => self.remove_bond(command),
            BleCommand::RefreshGattCache(command) => self.refresh_gatt_cache(command),
        }
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let Some(op) = state.blocked.remove(&request.target_command_id.value) else {
                if state.completed.contains(request.target_command_id) {
                    return Ok(CancelOutcome::AlreadyTerminal);
                }
                return Ok(CancelOutcome::NotInFlight);
            };
            let message = match op {
                BlockedOp::Connect(_) => "the peer never answered; the connect was cancelled",
                BlockedOp::Read(_) => "the held read was cancelled",
            };
            let error = BleEventError {
                category: BleErrorCategory::Cancelled,
                message: message.to_owned(),
                platform_details: None,
            };
            if let BlockedOp::Connect(connection_id) = op {
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(request.target_command_id),
                    connection_id,
                    result: ConnectionStateResult::Err {
                        error: error.clone(),
                    },
                });
            }
            events.push(BleEvent::CommandCompleted {
                command_id: request.target_command_id,
                error: Some(error),
            });
            Ok(CancelOutcome::Requested)
        })
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.shared.act(|state, _events| {
            state.disposed = true;
            state.initialized = false;
            state.links.clear();
            state.blocked.clear();
            state.ingress = None;
        });
        Ok(())
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        self.shared.act(|state, _events| {
            bleng_backend_kit::resource_counts(
                u64::from(!state.disposed && state.initialized),
                state.links.len() as u64,
                0,
                state.blocked.len() as u64,
            )
        })
    }
}

#[cfg(test)]
#[path = "environment_tests.rs"]
mod tests;
