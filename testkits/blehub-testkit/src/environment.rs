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
//! It lives in its own crate so no production library can carry it by accident: `bleng-host`
//! names only backends it can build for real, and a caller that wants this one injects it through
//! the same seam a foreign platform host uses (`Host::assemble_with`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use blehub::{
    AdapterSnapshot, AdapterState, AdoptPlatformCommand, AdvertisementObservation,
    AssociateCompanionDeviceCommand, AuthorizationState, BackendCapabilities,
    BackendEventIngressHandle, BleBackend, BleErrorCategory, BleEvent, BleEventError, BleHubError,
    BluetoothUuid, BondState, CancelOperationRequest, CancelOutcome, CharacteristicProperties,
    CommandDispatchError, ConnectCommand, ConnectionState, ConnectionStateResult,
    CreateBondCommand, DeviceQueryKind, DeviceRecord, DisconnectCommand, DiscoverGattCommand,
    GattCharacteristic, GattCharacteristicId, GattDatabase, GattDescriptor, GattDescriptorId,
    GattService, GattServiceId, GattSessionId, InitializeCommand, MtuCommand, MtuInfo,
    NotificationAction, NotificationMode, NotificationModeRequest, NotificationState, PeripheralId,
    Platform, QueryDevicesCommand, ReadCharacteristicCommand, ReadDescriptorCommand,
    ReadRssiCommand, RefreshGattCacheCommand, RemoveBondCommand, ScanStopReason, ScanStopResult,
    SetAdapterEnabledCommand, SetConnectionPriorityCommand, SetNotificationsCommand,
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

/// The single in-memory backend. Construction is infallible.
pub struct FakeBackend {
    ingress: Mutex<Option<Arc<BackendEventIngressHandle>>>,
    disposed: AtomicBool,
    /// Values written to a characteristic, keyed by characteristic id.
    gatt_values: Mutex<HashMap<u64, Vec<u8>>>,
    /// Values written to a descriptor, keyed by descriptor id.
    descriptor_values: Mutex<HashMap<u64, Vec<u8>>>,
    /// Whether the one fake peripheral currently has a link.
    connected: AtomicBool,
    /// Whether the one fake peripheral was paired.
    bonded: AtomicBool,
    /// Whether the fake radio is powered.
    adapter_powered: AtomicBool,
    /// Connect commands the fake is deliberately holding open (the blocked peer).
    blocked: Mutex<HashSet<u64>>,
}

impl FakeBackend {
    pub fn new() -> Self {
        Self {
            ingress: Mutex::new(None),
            disposed: AtomicBool::new(false),
            gatt_values: Mutex::new(HashMap::new()),
            descriptor_values: Mutex::new(HashMap::new()),
            connected: AtomicBool::new(false),
            bonded: AtomicBool::new(false),
            adapter_powered: AtomicBool::new(false),
            blocked: Mutex::new(HashSet::new()),
        }
    }

    fn adapter_snapshot(&self) -> AdapterSnapshot {
        AdapterSnapshot {
            state: if self.adapter_powered.load(Ordering::Acquire) {
                AdapterState::PoweredOn
            } else {
                AdapterState::PoweredOff
            },
            scan_authorization: AuthorizationState::Authorized,
            connection_authorization: AuthorizationState::Authorized,
            name: Some("Fake Adapter".to_owned()),
        }
    }

    /// The one inventory record this fake can report. The key is the peripheral id,
    /// because a backend owns the key's shape.
    fn device_record(&self) -> DeviceRecord {
        DeviceRecord {
            key: FAKE_PERIPHERAL_ID.to_string(),
            platform_id: Some("fake-platform-peer".to_owned()),
            local_name: Some("FakePeripheral".to_owned()),
            connected: self.connected.load(Ordering::Acquire),
            bonded: self.bonded.load(Ordering::Acquire),
        }
    }

    /// Records what a real CCCD write would leave on the peer.
    fn set_cccd(&self, value: &[u8]) {
        if let Ok(mut values) = self.descriptor_values.lock() {
            values.insert(FAKE_DESCRIPTOR_ID, value.to_vec());
        }
    }

    /// Pushes one event through the bound ingress, ignoring a closed or absent
    /// ingress. The backend never blocks or waits on the Hub.
    fn push(&self, event: BleEvent) {
        let ingress = self.ingress.lock().ok().and_then(|slot| slot.clone());
        if let Some(ingress) = ingress {
            let _ = ingress.push(event);
        }
    }

    fn closed(&self) -> bool {
        self.disposed.load(Ordering::Acquire)
    }

    fn gatt_database(&self, connection_id: u64, gatt_session_id: u64) -> GattDatabase {
        GattDatabase {
            connection_id: blehub::ConnectionId {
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
                        indicatable: false,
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

impl BleBackend for FakeBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BleHubError> {
        let mut capabilities = BackendCapabilities::new(Platform::Test);
        // The fake answers connected RSSI, so advertise it rather than contradicting
        // itself (a client may gate a control on this flag).
        capabilities.supports_read_rssi = true;
        Ok(capabilities)
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BleHubError> {
        *self
            .ingress
            .lock()
            .map_err(|_| BleHubError::BackendAssembly {
                detail: "fake backend ingress slot is poisoned".to_owned(),
            })? = Some(ingress);
        Ok(())
    }

    fn initialize(&self, command: InitializeCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        self.adapter_powered.store(true, Ordering::Release);
        self.push(BleEvent::AdapterSnapshotChanged {
            command_id: Some(command.command_id),
            snapshot: self.adapter_snapshot(),
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn set_adapter_enabled(
        &self,
        command: SetAdapterEnabledCommand,
    ) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        // A real platform would report the resulting state; the fake reports it too,
        // so an observer sees the change instead of just the accepted command.
        self.adapter_powered
            .store(command.enabled, Ordering::Release);
        self.push(BleEvent::AdapterSnapshotChanged {
            command_id: Some(command.command_id),
            snapshot: self.adapter_snapshot(),
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn query_devices(&self, command: QueryDevicesCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        let record = self.device_record();
        let devices = match command.kind {
            DeviceQueryKind::Connected if record.connected => vec![record],
            DeviceQueryKind::Bonded if record.bonded => vec![record],
            DeviceQueryKind::Companion => {
                // The generic platform has no companion-association model.
                return Err(unsupported("query_devices(companion)"));
            }
            _ => Vec::new(),
        };
        self.push(BleEvent::DevicesListed {
            command_id: command.command_id,
            devices,
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn associate_companion_device(
        &self,
        _: AssociateCompanionDeviceCommand,
    ) -> Result<(), CommandDispatchError> {
        Err(unsupported("associate_companion_device"))
    }

    /// One fake peer, one platform identity: resolving the identity it reports allocates the same
    /// peripheral id its inventory record and advertisements use, and resolving any other is the
    /// platform's own `NotFound` (never a silent success).
    fn adopt_platform(&self, command: AdoptPlatformCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        let record = self.device_record();
        if record.platform_id.as_deref() == Some(command.platform_id.as_str()) {
            self.push(BleEvent::PlatformPeerAdopted {
                command_id: command.command_id,
                peripheral_id: PeripheralId {
                    value: FAKE_PERIPHERAL_ID,
                },
            });
            self.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: None,
            });
        } else {
            self.push(BleEvent::CommandCompleted {
                command_id: command.command_id,
                error: Some(BleEventError {
                    category: BleErrorCategory::NotFound,
                    message: "the fake backend never allocated this platform identity".to_owned(),
                    platform_details: None,
                }),
            });
        }
        Ok(())
    }

    fn start_scan(&self, command: StartScanCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        let scan_id = command.scan_session_id;
        self.push(BleEvent::ScanStarted {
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
        // The predicate belongs to the platform, so the fake applies it here instead of
        // letting every caller post-filter: a filter that excludes this peer must produce
        // a run with no advertisement at all, exactly like a real scan predicate.
        if command.options.matches(&advertisement) {
            self.push(BleEvent::AdvertisementObserved { advertisement });
        }
        // Peers that exist for one particular test are advertised only when the scan asks
        // for their service. An unfiltered scan therefore still reports exactly one peer,
        // which keeps every existing count-based assertion honest.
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
            if command.options.matches(&advertisement) {
                self.push(BleEvent::AdvertisementObserved { advertisement });
            }
        }
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn stop_scan(&self, command: StopScanCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        self.push(BleEvent::ScanStopped {
            scan_id: command.scan_session_id,
            result: ScanStopResult::Ok {
                reason: ScanStopReason::Requested {
                    command_id: command.command_id,
                },
            },
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn connect(&self, command: ConnectCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        if command.auto_connect {
            // The dev fake has no standing-connect model of its own (both production platforms
            // do, by waiting), so it refuses with a typed error rather than silently connecting
            // once: this keeps the refusal path exercised offline.
            return Err(CommandDispatchError::NotSupported {
                detail: "the dev fake cannot model a standing auto-connect link".to_owned(),
            });
        }
        if command.peripheral_id.value == BLOCKED_PERIPHERAL_ID {
            // No link, no completion: the command stays open until it is cancelled, which
            // is what a peer that never answers looks like to a Central.
            self.push(BleEvent::ConnectionStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connecting,
                },
            });
            if let Ok(mut blocked) = self.blocked.lock() {
                blocked.insert(command.command_id.value);
            }
            return Ok(());
        }
        if command.peripheral_id.value == REFUSING_PERIPHERAL_ID {
            // No link and no progress state: a Central that is refused sees the connect command
            // itself fail, correlated by its own command id. Nothing is left to end later.
            self.push(BleEvent::ConnectionStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                result: ConnectionStateResult::Err {
                    error: BleEventError {
                        category: BleErrorCategory::Connection,
                        message: "the peer refused the connection".to_owned(),
                        platform_details: None,
                    },
                },
            });
            return Ok(());
        }
        for state in [ConnectionState::Connecting, ConnectionState::Connected] {
            self.push(BleEvent::ConnectionStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                result: ConnectionStateResult::Ok { state },
            });
        }
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        if command.peripheral_id.value == FAKE_FLAKY_PERIPHERAL_ID {
            // The peer drops the link without any disconnect command.
            self.push(BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id: command.connection_id,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
            });
            self.connected.store(false, Ordering::Release);
        } else {
            self.connected.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn disconnect(&self, command: DisconnectCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        self.connected.store(false, Ordering::Release);
        self.push(BleEvent::ConnectionStateChanged {
            command_id: Some(command.command_id),
            connection_id: command.connection_id,
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn discover_gatt(&self, command: DiscoverGattCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        let database =
            self.gatt_database(command.connection_id.value, command.gatt_session_id.value);
        self.push(BleEvent::GattDiscovered {
            command_id: command.command_id,
            database,
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn read_characteristic(
        &self,
        command: ReadCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        let value = self
            .gatt_values
            .lock()
            .ok()
            .and_then(|values| values.get(&command.characteristic_id.value).cloned())
            .unwrap_or_else(|| FAKE_INITIAL_VALUE.to_vec());
        self.push(BleEvent::CharacteristicRead {
            command_id: command.command_id,
            connection_id: command.connection_id,
            gatt_session_id: command.gatt_session_id,
            characteristic_id: command.characteristic_id,
            value,
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn write_characteristic(
        &self,
        command: WriteCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        if let Ok(mut values) = self.gatt_values.lock() {
            values.insert(command.characteristic_id.value, command.value.clone());
        }
        self.push(BleEvent::CharacteristicWritten {
            command_id: command.command_id,
            connection_id: command.connection_id,
            gatt_session_id: command.gatt_session_id,
            characteristic_id: command.characteristic_id,
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn read_descriptor(&self, command: ReadDescriptorCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        let value = self
            .descriptor_values
            .lock()
            .ok()
            .and_then(|values| values.get(&command.descriptor_id.value).cloned())
            .unwrap_or_else(|| CCCD_NONE.to_vec());
        self.push(BleEvent::DescriptorRead {
            command_id: command.command_id,
            connection_id: command.connection_id,
            gatt_session_id: command.gatt_session_id,
            characteristic_id: command.characteristic_id,
            descriptor_id: command.descriptor_id,
            value,
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn write_descriptor(
        &self,
        command: WriteDescriptorCommand,
    ) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        if let Ok(mut values) = self.descriptor_values.lock() {
            values.insert(command.descriptor_id.value, command.value.clone());
        }
        self.push(BleEvent::DescriptorWritten {
            command_id: command.command_id,
            connection_id: command.connection_id,
            gatt_session_id: command.gatt_session_id,
            characteristic_id: command.characteristic_id,
            descriptor_id: command.descriptor_id,
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn set_notifications(
        &self,
        command: SetNotificationsCommand,
    ) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        match command.action {
            NotificationAction::Enable { mode } => {
                let actual_mode = match mode {
                    NotificationModeRequest::PlatformDefault
                    | NotificationModeRequest::RequireNotification => {
                        NotificationMode::Notification
                    }
                    NotificationModeRequest::RequireIndication => NotificationMode::Indication,
                };
                // A real peer flips its own CCCD when the subscription is enabled.
                self.set_cccd(match actual_mode {
                    NotificationMode::Notification => CCCD_NOTIFICATION,
                    NotificationMode::Indication => CCCD_INDICATION,
                });
                self.push(BleEvent::NotificationStateChanged {
                    command_id: command.command_id,
                    connection_id: command.connection_id,
                    gatt_session_id: command.gatt_session_id,
                    subscription_id: command.subscription_id,
                    characteristic_id: command.characteristic_id,
                    state: NotificationState::Enabled {
                        actual_mode: Some(actual_mode),
                    },
                });
                self.push(BleEvent::NotificationReceived {
                    connection_id: command.connection_id,
                    gatt_session_id: command.gatt_session_id,
                    subscription_id: command.subscription_id,
                    characteristic_id: command.characteristic_id,
                    value: b"notify".to_vec(),
                });
            }
            NotificationAction::Disable => {
                self.set_cccd(CCCD_NONE);
                self.push(BleEvent::NotificationStateChanged {
                    command_id: command.command_id,
                    connection_id: command.connection_id,
                    gatt_session_id: command.gatt_session_id,
                    subscription_id: command.subscription_id,
                    characteristic_id: command.characteristic_id,
                    state: NotificationState::Disabled,
                });
            }
        }
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn read_rssi(&self, command: ReadRssiCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        self.push(BleEvent::RssiRead {
            command_id: command.command_id,
            connection_id: command.connection_id,
            rssi: FAKE_RSSI,
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn mtu(&self, command: MtuCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        // A request reports the smaller of the asked-for and the fake's ceiling,
        // which is what a peer that cannot exceed its own limit would answer.
        let mtu = command.request.unwrap_or(FAKE_MAX_MTU).min(FAKE_MAX_MTU);
        self.push(BleEvent::MtuRead {
            command_id: command.command_id,
            connection_id: command.connection_id,
            info: MtuInfo {
                mtu: Some(mtu),
                maximum_write_with_response: Some(mtu.saturating_sub(3)),
                maximum_write_without_response: Some(mtu.saturating_sub(3)),
            },
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn set_connection_priority(
        &self,
        command: SetConnectionPriorityCommand,
    ) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        // There is no platform report for the effective scheduling: the accepted
        // command is the whole answer.
        let _ = command.priority;
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn create_bond(&self, command: CreateBondCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        // `Bonding` is progress; the terminal `Bonded` is the operation's receipt.
        for state in [BondState::Bonding, BondState::Bonded] {
            self.push(BleEvent::BondStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                state,
            });
        }
        self.bonded.store(true, Ordering::Release);
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn remove_bond(&self, command: RemoveBondCommand) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        self.bonded.store(false, Ordering::Release);
        self.push(BleEvent::BondStateChanged {
            command_id: Some(command.command_id),
            connection_id: command.connection_id,
            state: BondState::None,
        });
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn refresh_gatt_cache(
        &self,
        command: RefreshGattCacheCommand,
    ) -> Result<(), CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        self.push(BleEvent::CommandCompleted {
            command_id: command.command_id,
            error: None,
        });
        Ok(())
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        if self.closed() {
            return Err(CommandDispatchError::Closed);
        }
        let held = self
            .blocked
            .lock()
            .map(|mut blocked| blocked.remove(&request.target_command_id.value))
            .unwrap_or(false);
        if !held {
            // Only the deliberately blocked connect is cancellable here; a refusal is an answer,
            // not a dispatch fault, because the engine reports it to the caller as one.
            return Ok(CancelOutcome::NotCancellable);
        }
        // A cancelled command still needs a terminal: the engine publishes whatever the
        // platform reports, and `Cancelled` is the platform-independent word for this.
        self.push(BleEvent::CommandCompleted {
            command_id: request.target_command_id,
            error: Some(BleEventError {
                category: BleErrorCategory::Cancelled,
                message: "the peer never answered; the connect was cancelled".to_owned(),
                platform_details: None,
            }),
        });
        Ok(CancelOutcome::Requested)
    }

    fn dispose(&self) -> Result<(), BleHubError> {
        self.disposed.store(true, Ordering::Release);
        if let Ok(mut blocked) = self.blocked.lock() {
            blocked.clear();
        }
        if let Ok(mut slot) = self.ingress.lock() {
            *slot = None;
        }
        Ok(())
    }
}
