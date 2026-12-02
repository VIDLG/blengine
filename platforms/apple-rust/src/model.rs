//! Owned backend state: identity indexes, link lifecycles, one GATT discovery and one serialized
//! I/O lane per link.
//!
//! Identities are allocated here and never reused, exactly like the Swift backend: a peripheral id
//! names one native peer the backend has retained, and an attribute id names one discovered
//! characteristic or descriptor for the lifetime of the process. The engine treats both as opaque.
//!
//! Each connection owns a queue of accepted GATT operations and at most one active operation.
//! Commands only enqueue; the queue is driven after enqueue and after each native callback, the
//! same shape the Swift backend uses. A watchdog per connection makes a lost callback a typed
//! timeout instead of a caller that waits forever, and expiry retires the link fail-closed.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use blehub::{
    AdapterSnapshot, BleEvent, BleEventError, CharacteristicProperties, CommandId, ConnectionId,
    GattCharacteristicId, GattDescriptorId, GattServiceId, GattSessionId, NotificationMode,
    NotificationModeRequest, PeripheralId, ReadCharacteristicCommand, ReadDescriptorCommand,
    ReadRssiCommand, ScanOptions, ScanSessionId, SetNotificationsCommand,
    WriteCharacteristicCommand, WriteDescriptorCommand, WriteType,
};
use objc2_core_bluetooth::{CBCharacteristic, CBDescriptor, CBPeripheral, CBService};

use crate::native::NativeRetained;

/// The backend's identity for one retained native peer.
pub(crate) struct PeripheralEntry {
    pub(crate) id: PeripheralId,
    pub(crate) native: NativeRetained<CBPeripheral>,
}

pub(crate) struct ScanSession {
    pub(crate) id: ScanSessionId,
    pub(crate) options: ScanOptions,
}

#[derive(Clone, Copy)]
pub(crate) enum ConnectionPhase {
    Connecting,
    Connected,
    Disconnecting {
        command: CommandId,
        pending_connect: bool,
    },
    /// The link is being torn down by the backend itself (a watchdog expiry or an unusable adapter),
    /// so no caller command owns the disconnect.
    Retiring,
}

pub(crate) struct Subscription {
    pub(crate) id: blehub::SubscriptionId,
    pub(crate) mode: NotificationMode,
}

pub(crate) struct DescriptorEntry {
    pub(crate) characteristic: GattCharacteristicId,
    pub(crate) uuid: blehub::BluetoothUuid,
    pub(crate) native: NativeRetained<CBDescriptor>,
}

impl Clone for DescriptorEntry {
    fn clone(&self) -> Self {
        Self {
            characteristic: self.characteristic,
            uuid: self.uuid.clone(),
            native: self.native.clone(),
        }
    }
}

/// One accepted GATT operation, holding the native attribute it addresses.
///
/// The native handles are retained at enqueue time, so a later rediscovery invalidates the ids
/// (the engine must resubmit) but cannot make a queued operation address a replacement object.
pub(crate) enum IoOperation {
    Read {
        command: ReadCharacteristicCommand,
        characteristic_id: GattCharacteristicId,
        characteristic: NativeRetained<CBCharacteristic>,
    },
    Write {
        command: WriteCharacteristicCommand,
        characteristic_id: GattCharacteristicId,
        characteristic: NativeRetained<CBCharacteristic>,
    },
    ReadDescriptor {
        command: ReadDescriptorCommand,
        descriptor_id: GattDescriptorId,
        descriptor: NativeRetained<CBDescriptor>,
    },
    WriteDescriptor {
        command: WriteDescriptorCommand,
        descriptor_id: GattDescriptorId,
        descriptor: NativeRetained<CBDescriptor>,
    },
    Rssi {
        command: ReadRssiCommand,
    },
    SetNotifications {
        command: SetNotificationsCommand,
        characteristic_id: GattCharacteristicId,
        characteristic: NativeRetained<CBCharacteristic>,
        enable: bool,
        mode: Option<NotificationMode>,
    },
}

impl IoOperation {
    pub(crate) fn command(&self) -> CommandId {
        match self {
            Self::Read { command, .. } => command.command_id,
            Self::Write { command, .. } => command.command_id,
            Self::ReadDescriptor { command, .. } => command.command_id,
            Self::WriteDescriptor { command, .. } => command.command_id,
            Self::SetNotifications { command, .. } => command.command_id,
            Self::Rssi { command } => command.command_id,
        }
    }
}

/// One watchdog owned by a connection. Only the latest token is current.
#[derive(Clone, Copy)]
pub(crate) struct Watchdog {
    pub(crate) token: u64,
    pub(crate) kind: WatchdogKind,
}

#[derive(Clone, Copy)]
pub(crate) enum WatchdogKind {
    /// The active GATT operation's own callback.
    Io,
    /// A GATT discovery command.
    Discovery,
    /// A write-without-response waiting for CoreBluetooth's write capacity.
    WriteCapacity(CommandId),
}

pub(crate) struct Connection {
    pub(crate) id: ConnectionId,
    pub(crate) peripheral_id: PeripheralId,
    pub(crate) identifier: String,
    pub(crate) connect_command: CommandId,
    pub(crate) phase: ConnectionPhase,
    pub(crate) gatt_session: Option<GattSessionId>,
    pub(crate) characteristics: HashMap<GattCharacteristicId, NativeRetained<CBCharacteristic>>,
    pub(crate) descriptors: HashMap<GattDescriptorId, DescriptorEntry>,
    pub(crate) subscriptions: HashMap<GattCharacteristicId, Subscription>,
    pub(crate) queue: VecDeque<IoOperation>,
    pub(crate) active: Option<IoOperation>,
    pub(crate) watchdog: Option<Watchdog>,
    pub(crate) waiting_for_capacity: bool,
}

impl Connection {
    pub(crate) fn new(
        id: ConnectionId,
        peripheral_id: PeripheralId,
        identifier: String,
        connect_command: CommandId,
    ) -> Self {
        Self {
            id,
            peripheral_id,
            identifier,
            connect_command,
            phase: ConnectionPhase::Connecting,
            gatt_session: None,
            characteristics: HashMap::new(),
            descriptors: HashMap::new(),
            subscriptions: HashMap::new(),
            queue: VecDeque::new(),
            active: None,
            watchdog: None,
            waiting_for_capacity: false,
        }
    }

    pub(crate) fn characteristic_id(
        &self,
        characteristic: &CBCharacteristic,
    ) -> Option<GattCharacteristicId> {
        self.characteristics.iter().find_map(|(id, native)| {
            std::ptr::eq(native.as_ref() as *const CBCharacteristic, characteristic).then_some(*id)
        })
    }

    pub(crate) fn descriptor_id(&self, descriptor: &CBDescriptor) -> Option<GattDescriptorId> {
        self.descriptors.iter().find_map(|(id, entry)| {
            std::ptr::eq(entry.native.as_ref() as *const CBDescriptor, descriptor).then_some(*id)
        })
    }

    /// Whether the lane can start the next queued operation.
    pub(crate) fn lane_is_free(&self) -> bool {
        self.active.is_none() && self.watchdog.is_none()
    }

    /// Whether any GATT operation is queued or in flight.
    pub(crate) fn has_pending_io(&self) -> bool {
        self.active.is_some() || !self.queue.is_empty()
    }
}

/// One terminal failure per retired in-flight operation, with the active one named separately so a
/// timeout is distinguishable from the work it aborted.
pub(crate) fn retire_io(
    connection: &mut Connection,
    active_error: &BleEventError,
    queued_error: &BleEventError,
    events: &mut Vec<BleEvent>,
) {
    if let Some(operation) = connection.active.take() {
        events.push(BleEvent::CommandCompleted {
            command_id: operation.command(),
            error: Some(active_error.clone()),
        });
    }
    for operation in connection.queue.drain(..) {
        events.push(BleEvent::CommandCompleted {
            command_id: operation.command(),
            error: Some(queued_error.clone()),
        });
    }
    connection.watchdog = None;
    connection.waiting_for_capacity = false;
}

pub(crate) struct Discovery {
    pub(crate) connection: ConnectionId,
    pub(crate) gatt_session: GattSessionId,
    pub(crate) command: CommandId,
    pub(crate) services: Vec<ServiceDraft>,
    pub(crate) stage: DiscoveryStage,
    pub(crate) characteristic_count: usize,
    pub(crate) descriptor_count: usize,
}

/// The single discovery step CoreBluetooth is currently running.
pub(crate) enum DiscoveryStage {
    Services,
    Characteristics {
        service: usize,
    },
    Descriptors {
        service: usize,
        characteristic: usize,
    },
}

pub(crate) struct ServiceDraft {
    pub(crate) id: GattServiceId,
    pub(crate) native: NativeRetained<CBService>,
    pub(crate) uuid: blehub::BluetoothUuid,
    pub(crate) primary: bool,
    pub(crate) characteristics: Vec<CharacteristicDraft>,
}

pub(crate) struct CharacteristicDraft {
    pub(crate) id: GattCharacteristicId,
    pub(crate) native: NativeRetained<CBCharacteristic>,
    pub(crate) uuid: blehub::BluetoothUuid,
    pub(crate) properties: CharacteristicProperties,
    pub(crate) descriptors: Vec<DescriptorDraft>,
}

pub(crate) struct DescriptorDraft {
    pub(crate) id: GattDescriptorId,
    pub(crate) native: NativeRetained<CBDescriptor>,
    pub(crate) uuid: blehub::BluetoothUuid,
}

/// FFI/allocation guards, mirrored from the Swift backend. They are not ATT limits.
pub(crate) const MAXIMUM_DISCOVERED_SERVICES: usize = 128;
pub(crate) const MAXIMUM_DISCOVERED_CHARACTERISTICS: usize = 1_024;
pub(crate) const MAXIMUM_DISCOVERED_DESCRIPTORS: usize = 2_048;

/// The default watchdog for one GATT operation or one discovery, shared with the Android backend so
/// expiry means the same thing on both.
pub(crate) const DEFAULT_IO_TIMEOUT: Duration = blehub_backend::DEFAULT_IO_TIMEOUT;

pub(crate) use blehub_backend::timer::TimerHandle;

pub(crate) struct State {
    pub(crate) disposed: bool,
    pub(crate) ingress: Option<std::sync::Arc<blehub::BackendEventIngressHandle>>,
    pub(crate) manager: Option<NativeRetained<objc2_core_bluetooth::CBCentralManager>>,
    pub(crate) adapter: AdapterSnapshot,
    pub(crate) init_command: Option<CommandId>,
    pub(crate) scan: Option<ScanSession>,
    pub(crate) last_stopped_scan: Option<ScanSessionId>,
    /// The platform's own identity for each peer, and the id this backend handed out for it.
    identities: blehub_backend::identity::IdentityIndex,
    /// Every attribute this backend hands out shares one never-reusing counter.
    attributes: blehub_backend::ids::Monotonic,
    next_watchdog_token: u64,
    pub(crate) io_timeout: Duration,
    pub(crate) timers: Option<TimerHandle>,
    pub(crate) peripherals: HashMap<String, PeripheralEntry>,
    pub(crate) connections: HashMap<u64, Connection>,
    pub(crate) connection_by_identifier: HashMap<String, ConnectionId>,
    pub(crate) discovery: Option<Discovery>,
}

impl State {
    pub(crate) fn new(io_timeout: Duration) -> Self {
        Self {
            disposed: false,
            ingress: None,
            manager: None,
            adapter: AdapterSnapshot {
                state: blehub::AdapterState::Unknown,
                scan_authorization: blehub::AuthorizationState::NotDetermined,
                connection_authorization: blehub::AuthorizationState::NotDetermined,
                name: None,
            },
            init_command: None,
            scan: None,
            last_stopped_scan: None,
            identities: blehub_backend::identity::IdentityIndex::new(),
            attributes: blehub_backend::ids::Monotonic::new(),
            next_watchdog_token: 1,
            io_timeout,
            timers: None,
            peripherals: HashMap::new(),
            connections: HashMap::new(),
            connection_by_identifier: HashMap::new(),
            discovery: None,
        }
    }

    pub(crate) fn allocate_peripheral_id(&mut self, identifier: &str) -> Option<PeripheralId> {
        self.identities
            .allocate(identifier)
            .map(|value| PeripheralId { value })
    }

    pub(crate) fn allocate_attribute_id(&mut self) -> Option<u64> {
        self.attributes.allocate()
    }

    /// Retains a native peer under this backend's own id.
    pub(crate) fn retain_peripheral(
        &mut self,
        identifier: &str,
        peripheral: &CBPeripheral,
    ) -> Option<PeripheralId> {
        let id = self.allocate_peripheral_id(identifier)?;
        if !self.peripherals.contains_key(identifier) {
            let retained = unsafe {
                objc2::rc::Retained::retain(peripheral as *const CBPeripheral as *mut CBPeripheral)
            }?;
            self.peripherals.insert(
                identifier.to_owned(),
                PeripheralEntry {
                    id,
                    native: NativeRetained(retained),
                },
            );
        }
        Some(id)
    }

    pub(crate) fn peripheral(&self, id: PeripheralId) -> Option<&NativeRetained<CBPeripheral>> {
        let identifier = self.identities.identity_of(id.value)?;
        self.peripherals.get(identifier).map(|entry| &entry.native)
    }

    /// A retained clone, so a command can hold the peer while it also mutates link state.
    pub(crate) fn peripheral_owned(
        &self,
        id: PeripheralId,
    ) -> Option<NativeRetained<CBPeripheral>> {
        self.peripheral(id).cloned()
    }

    /// Every retained peer, drained for shutdown.
    pub(crate) fn take_peripherals(&mut self) -> Vec<PeripheralEntry> {
        self.identities.clear();
        self.peripherals.drain().map(|(_, entry)| entry).collect()
    }

    /// Every link lifecycle, drained for shutdown.
    pub(crate) fn remove_all_connections(&mut self) -> Vec<Connection> {
        self.connection_by_identifier.clear();
        self.connections.drain().map(|(_, entry)| entry).collect()
    }

    pub(crate) fn connection(&self, id: ConnectionId) -> Option<&Connection> {
        self.connections.get(&id.value)
    }

    pub(crate) fn connection_mut(&mut self, id: ConnectionId) -> Option<&mut Connection> {
        self.connections.get_mut(&id.value)
    }

    pub(crate) fn connected_connection_mut(&mut self, id: ConnectionId) -> Option<&mut Connection> {
        self.connection_mut(id)
            .filter(|connection| matches!(connection.phase, ConnectionPhase::Connected))
    }

    pub(crate) fn remove_connection(&mut self, id: ConnectionId) -> Option<Connection> {
        let connection = self.connections.remove(&id.value)?;
        self.connection_by_identifier.remove(&connection.identifier);
        Some(connection)
    }

    /// Arms (or replaces) the connection's watchdog and schedules its expiry.
    pub(crate) fn arm_watchdog(&mut self, connection_id: ConnectionId, kind: WatchdogKind) {
        let token = self.next_watchdog_token;
        self.next_watchdog_token = token.checked_add(1).unwrap_or(1);
        if let Some(connection) = self.connection_mut(connection_id) {
            connection.watchdog = Some(Watchdog { token, kind });
        } else {
            return;
        }
        if let Some(handle) = &self.timers {
            let deadline = Instant::now() + self.io_timeout;
            let _ = handle.arm(deadline, connection_id.value, token);
        }
    }

    pub(crate) fn cancel_watchdog(&mut self, connection_id: ConnectionId) {
        if let Some(connection) = self.connection_mut(connection_id) {
            connection.watchdog = None;
        }
    }
}

/// The enable mode CoreBluetooth can actually deliver for one request.
pub(crate) fn select_notification_mode(
    request: NotificationModeRequest,
    properties: CharacteristicProperties,
) -> Result<NotificationMode, &'static str> {
    match request {
        NotificationModeRequest::PlatformDefault if properties.notifiable => {
            Ok(NotificationMode::Notification)
        }
        NotificationModeRequest::PlatformDefault if properties.indicatable => {
            Ok(NotificationMode::Indication)
        }
        NotificationModeRequest::PlatformDefault => {
            Err("characteristic supports neither notification nor indication")
        }
        NotificationModeRequest::RequireNotification if properties.notifiable => {
            Ok(NotificationMode::Notification)
        }
        NotificationModeRequest::RequireNotification => {
            Err("characteristic does not advertise the Notify property")
        }
        NotificationModeRequest::RequireIndication
            if properties.indicatable && !properties.notifiable =>
        {
            Ok(NotificationMode::Indication)
        }
        NotificationModeRequest::RequireIndication => {
            Err("characteristic does not advertise the Indicate property exclusively")
        }
    }
}

/// Whether this descriptor is the client characteristic configuration that carries a subscription.
pub(crate) fn characteristic_is_client_configuration(uuid: &blehub::BluetoothUuid) -> bool {
    blehub_backend::notifications::is_client_configuration(&uuid.value)
}

pub(crate) fn write_type_is_without_response(command: &WriteCharacteristicCommand) -> bool {
    command.write_type == WriteType::WithoutResponse
}
