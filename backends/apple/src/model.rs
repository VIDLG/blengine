//! Owned backend state: identity indexes, link lifecycles, one GATT discovery and one serialized
//! I/O lane per link.
//!
//! Identities are allocated here and never reused: a peripheral id names one native peer the
//! backend has retained, and an attribute id names one discovered characteristic or descriptor for
//! the lifetime of the process. The engine treats both as opaque.
//!
//! Each connection owns an [`OperationLane`] of accepted GATT operations and a [`WatchdogSlot`]
//! whose expiry retires the link fail-closed when a request CoreBluetooth accepted never answers.
//! A write parked for write capacity was never sent, so its expiry fails only that write.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use bleng_backend_kit::lane::{OperationLane, QueuedOperation};
use bleng_backend_kit::notifications::{self, PendingAccess};
use bleng_backend_kit::scan::ScanTracker;
use bleng_backend_kit::timer::{TimerHandle, WatchdogSlot};
use bleng_core::{
    AdapterSnapshot, BleEvent, BleEventError, CharacteristicProperties, CommandId, ConnectionId,
    GattCharacteristicId, GattDescriptorId, GattServiceId, GattSessionId, NotificationMode,
    NotificationModeRequest, PeripheralId, ReadCharacteristicCommand, ReadDescriptorCommand,
    ReadRssiCommand, SetNotificationsCommand, WriteCharacteristicCommand, WriteDescriptorCommand,
    WriteType,
};
use objc2_core_bluetooth::{CBCharacteristic, CBDescriptor, CBPeripheral, CBService};

use crate::native::{NativeRetained, NotificationSources};

/// The backend's identity for one retained native peer.
pub(crate) struct PeripheralEntry {
    pub(crate) id: PeripheralId,
    pub(crate) native: NativeRetained<CBPeripheral>,
}

/// A superseding `connect` queued behind a cancelled pending connect on the same `CBPeripheral`.
///
/// CoreBluetooth delivers `didDisconnectPeripheral:` / `didFailToConnectPeripheral:`
/// asynchronously after `cancelPeripheralConnection:`. Only a native terminal can promote this
/// request; a drain timeout fails it and quarantines the peripheral identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingReconnect {
    pub(crate) connection_id: ConnectionId,
    pub(crate) peripheral_id: PeripheralId,
    pub(crate) connect_command: CommandId,
}

#[derive(Clone, Copy)]
pub(crate) enum ConnectionPhase {
    Connecting,
    /// A pending `connect` was cancelled via `cancel_operation`; its terminal was already emitted
    /// and the native link stays fenced here until CoreBluetooth delivers `didDisconnectPeripheral:`
    /// / `didFailToConnectPeripheral:` or the short cancel-drain watchdog expires.
    CancellingConnect {
        pending_reconnect: Option<PendingReconnect>,
    },
    Connected,
    Disconnecting {
        command: CommandId,
        pending_connect: bool,
    },
    /// The link is being torn down by the backend itself (a watchdog expiry or an unusable adapter),
    /// so no caller command owns the disconnect.
    Retiring,
}

pub(crate) struct DescriptorEntry {
    pub(crate) characteristic: GattCharacteristicId,
    pub(crate) uuid: bleng_core::BluetoothUuid,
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
    /// Whether the operation addresses an attribute of a GATT session (everything but RSSI).
    ///
    /// Only these are retired when CoreBluetooth invalidates the session under a live link.
    pub(crate) fn is_session_scoped(&self) -> bool {
        !matches!(self, Self::Rssi { .. })
    }

    /// Whether `characteristic` is the native object a characteristic operation was sent to.
    pub(crate) fn targets_characteristic(&self, characteristic: &CBCharacteristic) -> bool {
        match self {
            Self::Read {
                characteristic: native,
                ..
            }
            | Self::Write {
                characteristic: native,
                ..
            }
            | Self::SetNotifications {
                characteristic: native,
                ..
            } => std::ptr::eq(native.as_ref(), characteristic),
            _ => false,
        }
    }

    /// Whether `descriptor` is the native object a descriptor operation was sent to.
    pub(crate) fn targets_descriptor(&self, descriptor: &CBDescriptor) -> bool {
        match self {
            Self::ReadDescriptor {
                descriptor: native, ..
            }
            | Self::WriteDescriptor {
                descriptor: native, ..
            } => std::ptr::eq(native.as_ref(), descriptor),
            _ => false,
        }
    }
}

impl QueuedOperation for IoOperation {
    fn command_id(&self) -> CommandId {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WatchdogKind {
    /// The active GATT operation's own callback.
    Io,
    /// A GATT discovery command.
    Discovery,
    /// A pending disconnect or link retirement awaiting CoreBluetooth's disconnect callback.
    Disconnect,
    /// A cancelled pending connect draining its stale `didDisconnectPeripheral:` /
    /// `didFailToConnectPeripheral:` callback on a short budget so a superseding reconnect is never
    /// stalled for the full 30s I/O timeout if CoreBluetooth omits the callback.
    CancelConnectDrain,
    /// A write-without-response waiting for CoreBluetooth's write capacity. Nothing has been sent
    /// to the platform yet, so its expiry fails only that write; the link stays up.
    WriteCapacity(CommandId),
}

/// One in-flight CoreBluetooth discovery step whose command already received a terminal due to
/// `didModifyServices:`. Its late native callback is absorbed instead of completing a retry.
pub(crate) enum OrphanDiscovery {
    Services,
    Characteristics(NativeRetained<CBService>),
    Descriptors(NativeRetained<CBCharacteristic>),
}

impl OrphanDiscovery {
    fn from_discovery(discovery: &Discovery) -> Option<Self> {
        match discovery.stage {
            DiscoveryStage::Services => Some(Self::Services),
            DiscoveryStage::Characteristics { service } => discovery
                .services
                .get(service)
                .map(|draft| Self::Characteristics(draft.native.clone())),
            DiscoveryStage::Descriptors {
                service,
                characteristic,
            } => discovery
                .services
                .get(service)
                .and_then(|draft| draft.characteristics.get(characteristic))
                .map(|draft| Self::Descriptors(draft.native.clone())),
            DiscoveryStage::Complete => None,
        }
    }
}

pub(crate) struct Connection {
    pub(crate) id: ConnectionId,
    pub(crate) peripheral_id: PeripheralId,
    pub(crate) identifier: String,
    /// Pending `connect` command, cleared once the link transitions to `Connected`.
    pub(crate) connect_command: Option<CommandId>,
    pub(crate) phase: ConnectionPhase,
    pub(crate) discovery: Option<Discovery>,
    pub(crate) gatt_session: Option<GattSessionId>,
    pub(crate) characteristics: HashMap<GattCharacteristicId, NativeRetained<CBCharacteristic>>,
    pub(crate) descriptors: HashMap<GattDescriptorId, DescriptorEntry>,
    pub(crate) subscriptions: HashMap<GattCharacteristicId, bleng_core::SubscriptionId>,
    /// The delegate names an object, even if a later database assigns it a different id.
    pub(crate) read_fences: NotificationSources,
    pub(crate) io: OperationLane<IoOperation>,
    pub(crate) watchdog: WatchdogSlot<WatchdogKind>,
    pub(crate) waiting_for_capacity: bool,
    /// An operation CoreBluetooth is still executing although its command already has a terminal
    /// (its GATT session was invalidated under a live link).
    ///
    /// CoreBluetooth correlates nothing: its callback names only the attribute, so the native reply
    /// to this request would otherwise be taken as the reply to the next operation on the same
    /// attribute. The lane stays fenced until that callback is absorbed (matched by native object)
    /// or `orphan_watchdog` retires the link.
    pub(crate) orphan: Option<IoOperation>,
    /// An in-flight discovery step retired by `didModifyServices:` whose native reply is still
    /// pending at CoreBluetooth.
    pub(crate) orphan_discovery: Option<OrphanDiscovery>,
    /// The deadline of the native request that outlived its GATT session.
    pub(crate) orphan_watchdog: WatchdogSlot<()>,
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
            connect_command: Some(connect_command),
            phase: ConnectionPhase::Connecting,
            discovery: None,
            gatt_session: None,
            characteristics: HashMap::new(),
            descriptors: HashMap::new(),
            subscriptions: HashMap::new(),
            read_fences: NotificationSources::default(),
            io: OperationLane::new(),
            watchdog: WatchdogSlot::new(),
            waiting_for_capacity: false,
            orphan: None,
            orphan_discovery: None,
            orphan_watchdog: WatchdogSlot::new(),
        }
    }

    /// Retires the I/O of an invalidated GATT session while the link itself stays up.
    ///
    /// Every session-scoped operation gets `error` as its terminal (the active one first, then the
    /// queue in order); RSSI work is not addressed through the session and stays queued. The
    /// session-scoped active operation is still executing at CoreBluetooth, so it is kept as the
    /// lane's [`orphan`](Self::orphan) and its native reply is absorbed instead of misattributed.
    /// Returns whether an orphan was fenced (the caller arms its deadline).
    pub(crate) fn retire_session_io(
        &mut self,
        timers: Option<&TimerHandle>,
        error: &BleEventError,
        events: &mut Vec<BleEvent>,
    ) -> bool {
        if self.waiting_for_capacity {
            // The parked operation is a write without response: session-scoped, never sent.
            self.waiting_for_capacity = false;
            self.watchdog.disarm(timers, self.id.value);
        }
        let retired_active = self
            .io
            .retire_where(IoOperation::is_session_scoped, error, events);
        if let Some(active) = retired_active {
            self.watchdog.disarm(timers, self.id.value);
            self.orphan = Some(active);
            true
        } else {
            false
        }
    }

    /// Drops the orphan fences and their deadline.
    pub(crate) fn clear_orphan(&mut self, timers: Option<&TimerHandle>) {
        self.orphan = None;
        self.orphan_discovery = None;
        self.orphan_watchdog.disarm(timers, self.id.value);
    }

    pub(crate) fn clear_orphan_discovery(&mut self, timers: Option<&TimerHandle>) {
        self.orphan_discovery = None;
        if self.orphan.is_none() {
            self.orphan_watchdog.disarm(timers, self.id.value);
        }
    }

    pub(crate) fn retire_discovery(
        &mut self,
        timers: Option<&TimerHandle>,
        error: &BleEventError,
        events: &mut Vec<BleEvent>,
    ) {
        if let Some(discovery) = self.discovery.take() {
            self.watchdog.disarm(timers, self.id.value);
            events.push(bleng_backend_kit::command_completed(
                discovery.command,
                Some(error.clone()),
            ));
        }
    }

    /// Retires an in-flight discovery due to `didModifyServices:` and fences its pending native
    /// callback so it cannot hijack an immediate retry discovery. Returns whether a fence was set.
    pub(crate) fn retire_discovery_with_fence(
        &mut self,
        timers: Option<&TimerHandle>,
        error: &BleEventError,
        events: &mut Vec<BleEvent>,
    ) -> bool {
        let Some(discovery) = self.discovery.take() else {
            return false;
        };
        self.watchdog.disarm(timers, self.id.value);
        events.push(bleng_backend_kit::command_completed(
            discovery.command,
            Some(error.clone()),
        ));
        self.orphan_discovery = OrphanDiscovery::from_discovery(&discovery);
        self.orphan_discovery.is_some()
    }

    pub(crate) fn retire_io(
        &mut self,
        timers: Option<&TimerHandle>,
        active_error: &BleEventError,
        queued_error: &BleEventError,
        events: &mut Vec<BleEvent>,
    ) {
        self.io
            .retire(active_error.clone(), queued_error.clone(), events);
        self.watchdog.disarm(timers, self.id.value);
        self.waiting_for_capacity = false;
    }

    fn pending_access(&self) -> impl Iterator<Item = PendingAccess> {
        self.io.pending().filter_map(|op| match op {
            IoOperation::Read { command, .. } => {
                Some(PendingAccess::Read(command.characteristic_id))
            }
            IoOperation::SetNotifications { command, .. } => Some(PendingAccess::Transition(
                command.characteristic_id,
                command.subscription_id,
            )),
            _ => None,
        })
    }

    /// Preserve native notification sources before releasing the old attribute table. A pending
    /// enable can have reached CoreBluetooth without reporting its state to the delegate yet.
    pub(crate) fn clear_database(&mut self) {
        for (id, _) in self.subscriptions.drain() {
            if let Some(native) = self.characteristics.get(&id) {
                self.read_fences.remember(native.as_ref());
            }
        }
        if let Some(IoOperation::SetNotifications { characteristic, .. }) = &self.orphan {
            self.read_fences.remember(characteristic.as_ref());
        }
        self.characteristics.clear();
        self.descriptors.clear();
        self.read_fences.prune();
    }

    pub(crate) fn validate_read(
        &self,
        id: GattCharacteristicId,
    ) -> Result<(), bleng_core::CommandDispatchError> {
        if self
            .characteristics
            .get(&id)
            .is_some_and(|native| self.read_fences.contains(native.as_ref()))
        {
            return Err(bleng_backend_kit::invalid_state(
                "CoreBluetooth reused a notification source; a read needs a fresh characteristic object",
            ));
        }
        notifications::validate_read(
            bleng_core::ValueCallbackMode::Exclusive,
            id,
            self.subscriptions.contains_key(&id),
            self.pending_access(),
        )
    }

    pub(crate) fn validate_subscription(
        &self,
        command: &SetNotificationsCommand,
    ) -> Result<(), bleng_core::CommandDispatchError> {
        notifications::validate_subscription(
            command,
            self.subscriptions.iter().map(|(&id, &owner)| (id, owner)),
            self.pending_access(),
        )?;
        // Bound live historical identities. Reserve room for every outstanding enable, even
        // when all of them end together on service invalidation. Never evict a live fence.
        if matches!(
            command.action,
            bleng_core::NotificationAction::Enable { .. }
        ) && self.read_fences.len() + self.subscriptions.len() + self.io.len()
            >= MAXIMUM_DISCOVERED_CHARACTERISTICS
            && let Some(native) = self.characteristics.get(&command.characteristic_id)
            && !self.read_fences.contains(native.as_ref())
        {
            let new_sources = self
                .subscriptions
                .keys()
                .chain(self.io.pending().filter_map(|op| match op {
                    IoOperation::SetNotifications {
                        characteristic_id,
                        enable: true,
                        ..
                    } => Some(characteristic_id),
                    _ => None,
                }))
                .filter_map(|id| self.characteristics.get(id))
                .filter(|source| !self.read_fences.contains(source.as_ref()))
                .count();
            let live = self.read_fences.live_count();
            if live + new_sources >= MAXIMUM_DISCOVERED_CHARACTERISTICS {
                return Err(bleng_core::CommandDispatchError::ResourceExhausted {
                    detail: "Apple notification source capacity exhausted on this link".into(),
                });
            }
        }
        Ok(())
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

    /// An invalidated discovery still owns the lane until its native reply drains.
    pub(crate) fn discovery_blocks_io(&self) -> bool {
        self.discovery.is_some() || self.orphan_discovery.is_some()
    }

    /// Whether the lane can start the next queued operation.
    pub(crate) fn lane_is_free(&self) -> bool {
        !self.discovery_blocks_io()
            && self.io.active().is_none()
            && self.orphan.is_none()
            && self.watchdog.active().is_none()
    }

    /// Whether any GATT operation is queued or in flight.
    pub(crate) fn has_pending_io(&self) -> bool {
        self.io.has_pending()
    }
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

/// The single discovery step CoreBluetooth is currently running on this link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiscoveryStage {
    Services,
    Characteristics {
        service: usize,
    },
    Descriptors {
        service: usize,
        characteristic: usize,
    },
    Complete,
}

pub(crate) struct ServiceDraft {
    pub(crate) id: GattServiceId,
    pub(crate) native: NativeRetained<CBService>,
    pub(crate) uuid: bleng_core::BluetoothUuid,
    pub(crate) primary: bool,
    pub(crate) characteristics: Vec<CharacteristicDraft>,
}

pub(crate) struct CharacteristicDraft {
    pub(crate) id: GattCharacteristicId,
    pub(crate) native: NativeRetained<CBCharacteristic>,
    pub(crate) uuid: bleng_core::BluetoothUuid,
    pub(crate) properties: CharacteristicProperties,
    pub(crate) descriptors: Vec<DescriptorDraft>,
}

pub(crate) struct DescriptorDraft {
    pub(crate) id: GattDescriptorId,
    pub(crate) native: NativeRetained<CBDescriptor>,
    pub(crate) uuid: bleng_core::BluetoothUuid,
}

/// FFI/allocation guards. They are not ATT limits.
pub(crate) const MAXIMUM_DISCOVERED_SERVICES: usize = 128;
pub(crate) const MAXIMUM_DISCOVERED_CHARACTERISTICS: usize = 1_024;
pub(crate) const MAXIMUM_DISCOVERED_DESCRIPTORS: usize = 2_048;

/// The default watchdog for one GATT operation or one discovery, shared with the Android backend so
/// expiry means the same thing on both.
pub(crate) const DEFAULT_IO_TIMEOUT: Duration = bleng_backend_kit::DEFAULT_IO_TIMEOUT;

/// Short drain ceiling for a cancelled pending connect awaiting CoreBluetooth's cancel callback.
pub(crate) const CANCEL_CONNECT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recovery {
    #[default]
    Idle,
    Lost,
    Queued,
    AwaitingState,
}

pub(crate) struct State {
    pub(crate) disposed: bool,
    pub(crate) ingress: Option<std::sync::Arc<bleng_core::BackendEventIngressHandle>>,
    pub(crate) manager: Option<NativeRetained<objc2_core_bluetooth::CBCentralManager>>,
    pub(crate) delegate: Option<NativeRetained<crate::delegate::Delegate>>,
    pub(crate) recovery: Recovery,
    pub(crate) recovery_watchdog: WatchdogSlot<()>,
    pub(crate) adapter: AdapterSnapshot,
    pub(crate) initializing: bool,
    /// State update that arrived from `didUpdateState:` while `CBCentralManager` was still being
    /// constructed outside the state lock; replayed once `state.manager` is installed.
    pub(crate) deferred_init_state: Option<(
        objc2_core_bluetooth::CBManagerState,
        objc2_core_bluetooth::CBManagerAuthorization,
    )>,
    pub(crate) init_command: Option<CommandId>,
    pub(crate) scans: ScanTracker,
    /// The platform's own identity for each peer, and the id this backend handed out for it.
    identities: bleng_backend_kit::identity::IdentityIndex,
    /// Every attribute this backend hands out shares one never-reusing counter.
    attributes: bleng_backend_kit::ids::Monotonic,
    next_watchdog_token: u64,
    pub(crate) io_timeout: Duration,
    pub(crate) timers: Option<TimerHandle>,
    pub(crate) peripherals: HashMap<String, PeripheralEntry>,
    pub(crate) connections: HashMap<u64, Connection>,
    pub(crate) connection_by_identifier: HashMap<String, ConnectionId>,
    /// Survives cache eviction and radio transitions within this manager generation.
    quarantined: HashSet<String>,
    /// Peers iOS handed back through `willRestoreState`, each pinned once against eviction.
    pub(crate) restored: HashSet<u64>,
    /// iOS restored a scan no scan session owns; it is stopped once the adapter is powered on.
    pub(crate) restored_scan: bool,
    /// Bounded history of recently emitted `CommandCompleted` IDs so `cancel_operation` can answer
    /// `CancelOutcome::AlreadyTerminal` instead of `NotInFlight` during completion-vs-cancel races.
    pub(crate) completed: bleng_backend_kit::shared::CompletedHistory,
}

impl State {
    pub(crate) fn new(io_timeout: Duration) -> Self {
        Self {
            disposed: false,
            ingress: None,
            manager: None,
            delegate: None,
            recovery: Recovery::Idle,
            recovery_watchdog: WatchdogSlot::new(),
            adapter: AdapterSnapshot {
                state: bleng_core::AdapterState::Unknown,
                scan_authorization: bleng_core::AuthorizationState::NotDetermined,
                connection_authorization: bleng_core::AuthorizationState::NotDetermined,
                name: None,
            },
            initializing: false,
            deferred_init_state: None,
            init_command: None,
            scans: ScanTracker::new(),
            identities: bleng_backend_kit::identity::IdentityIndex::new(),
            attributes: bleng_backend_kit::ids::Monotonic::new(),
            next_watchdog_token: 0,
            io_timeout,
            timers: None,
            peripherals: HashMap::new(),
            connections: HashMap::new(),
            connection_by_identifier: HashMap::new(),
            quarantined: HashSet::new(),
            restored: HashSet::new(),
            restored_scan: false,
            completed: bleng_backend_kit::shared::CompletedHistory::new(),
        }
    }

    pub(crate) fn was_recently_completed(&self, command_id: CommandId) -> bool {
        self.completed.contains(command_id)
    }

    pub(crate) fn is_restored_identifier(&self, identifier: &str) -> bool {
        self.peripherals
            .get(identifier)
            .is_some_and(|entry| self.restored.contains(&entry.id.value))
    }

    /// Detaches delegates and removes every cached `CBPeripheral` invalidated when CoreBluetooth
    /// drops below `PoweredOff` (e.g., `Resetting`). Returns the removed entries so the caller can
    /// drop the Objective-C references outside the state mutex.
    pub(crate) fn clear_invalidated_peripherals(&mut self) -> Vec<PeripheralEntry> {
        // Forget both directions, not the monotonic counter. A newly retrieved CBPeripheral
        // with the same UUID must not become reachable via a pre-reset handle.
        self.restored.clear();
        self.restored_scan = false;
        self.identities.clear();
        self.peripherals
            .drain()
            .map(|(_, entry)| {
                unsafe { entry.native.as_ref().setDelegate(None) };
                entry
            })
            .collect()
    }

    pub(crate) fn allocate_attribute_id(&mut self) -> Option<u64> {
        self.attributes.allocate()
    }

    /// Retains a native peer under this backend's own id and returns any evicted or replaced
    /// `PeripheralEntry` handles so the caller drops them outside the state mutex.
    pub(crate) fn retain_peripheral(
        &mut self,
        identifier: &str,
        peripheral: &CBPeripheral,
    ) -> Option<(PeripheralId, Vec<PeripheralEntry>)> {
        let (value, evicted) = self.identities.allocate_with_eviction(identifier)?;
        let mut released = Vec::new();
        for (_evicted_id, evicted_identifier) in evicted {
            if let Some(entry) = self.peripherals.remove(&evicted_identifier) {
                unsafe { entry.native.as_ref().setDelegate(None) };
                released.push(entry);
            }
        }
        let id = PeripheralId { value };
        let needs_replace = if self.connection_by_identifier.contains_key(identifier) {
            false
        } else {
            match self.peripherals.get(identifier) {
                None => true,
                Some(existing) => !std::ptr::eq(existing.native.as_ref(), peripheral),
            }
        };
        if needs_replace {
            let retained = unsafe {
                objc2::rc::Retained::retain(peripheral as *const CBPeripheral as *mut CBPeripheral)
            }?;
            if let Some(old) = self.peripherals.insert(
                identifier.to_owned(),
                PeripheralEntry {
                    id,
                    native: NativeRetained(retained),
                },
            ) {
                unsafe { old.native.as_ref().setDelegate(None) };
                released.push(old);
            }
        }
        Some((id, released))
    }

    /// Retains a peer iOS restored and pins its identity, once, for the life of the process.
    ///
    /// A restored peer may still hold an OS-level link the engine has not adopted yet, so bounded
    /// scan-cache eviction must never drop (and un-delegate) it. Returns the id only on first sight,
    /// together with any evicted/replaced entries to drop outside the lock.
    pub(crate) fn retain_restored_peripheral(
        &mut self,
        identifier: &str,
        peripheral: &CBPeripheral,
    ) -> (Option<PeripheralId>, Vec<PeripheralEntry>) {
        let Some((id, released)) = self.retain_peripheral(identifier, peripheral) else {
            return (None, Vec::new());
        };
        (self.pin_restored(id).then_some(id), released)
    }

    /// Marks one peer as restored and pins it, only the first time. Returns whether it was new.
    pub(crate) fn pin_restored(&mut self, id: PeripheralId) -> bool {
        if !self.restored.insert(id.value) {
            return false;
        }
        self.identities.pin(id.value);
        true
    }

    /// Releases a restored-peer marker and its extra identity pin once adopted or disconnected.
    pub(crate) fn clear_restored(&mut self, id: PeripheralId) {
        if self.restored.remove(&id.value) {
            self.identities.unpin(id.value);
        }
    }

    /// Releases a restored-peer marker by CoreBluetooth identifier if present.
    pub(crate) fn clear_restored_identifier(&mut self, identifier: &str) {
        if let Some(id) = self
            .identities
            .id_for(identifier)
            .map(|value| PeripheralId { value })
        {
            self.clear_restored(id);
        }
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
        self.restored.clear();
        self.peripherals.drain().map(|(_, entry)| entry).collect()
    }

    pub(crate) fn is_quarantined(&self, identifier: &str) -> bool {
        self.quarantined.contains(identifier)
    }

    pub(crate) fn can_replace_manager(&self) -> bool {
        !self.disposed
            && !self.initializing
            && self.init_command.is_none()
            && !self.quarantined.is_empty()
            && self.connections.is_empty()
            && !self.scans.is_active()
            && self.restored.is_empty()
            && !self.restored_scan
    }

    pub(crate) fn queue_recovery(
        &mut self,
        code: objc2_core_bluetooth::CBManagerState,
        authorization: objc2_core_bluetooth::CBManagerAuthorization,
    ) -> bool {
        if matches!(self.recovery, Recovery::Lost | Recovery::Queued)
            && self.can_replace_manager()
            && code == objc2_core_bluetooth::CBManagerState::PoweredOn
            && authorization == objc2_core_bluetooth::CBManagerAuthorization::AllowedAlways
        {
            self.recovery = Recovery::Queued;
            return true;
        }
        false
    }

    /// Only a replacement manager with a distinct callback target can supersede
    /// missing native terminals. No command or scan is replayed across the boundary.
    pub(crate) fn manager_replaced(&mut self) {
        debug_assert_eq!(self.recovery, Recovery::AwaitingState);
        self.quarantined.clear();
        // Timer tokens are unique across all slots, including a link numbered zero.
        self.recovery_watchdog.arm(
            self.timers.as_ref(),
            0,
            (),
            self.io_timeout,
            &mut self.next_watchdog_token,
        );
    }

    pub(crate) fn admit_new_link(
        &self,
        identifier: &str,
    ) -> Result<(), bleng_core::CommandDispatchError> {
        if self.is_quarantined(identifier) {
            return Err(bleng_backend_kit::invalid_state(
                "CoreBluetooth still owes a link terminal for this peer. If it never arrives, \
                 dispose the owner and rediscover the peer with a new owner",
            ));
        }
        // Reserve room for every live link to time out. Never evict an undrained identifier.
        if self.connections.len() + self.quarantined.len()
            >= bleng_backend_kit::identity::DEFAULT_MAX_ENTRIES
        {
            return Err(bleng_core::CommandDispatchError::ResourceExhausted {
                detail: "Apple connection and pending native drain capacity exhausted".to_owned(),
            });
        }
        Ok(())
    }

    pub(crate) fn quarantine_connection(&mut self, id: ConnectionId) -> Option<Connection> {
        let connection = self.remove_connection(id)?;
        self.quarantined.insert(connection.identifier.clone());
        Some(connection)
    }

    /// Only didFailToConnect and didDisconnect drain a retired lifecycle, never didConnect.
    pub(crate) fn route_link_terminal(&mut self, identifier: &str) -> Option<ConnectionId> {
        if self.quarantined.remove(identifier) {
            return None;
        }
        self.connection_by_identifier.get(identifier).copied()
    }

    /// Registers a new connection and pins its peripheral identity against eviction.
    pub(crate) fn insert_connection(&mut self, connection: Connection) {
        self.identities.pin(connection.peripheral_id.value);
        self.connection_by_identifier
            .insert(connection.identifier.clone(), connection.id);
        self.connections.insert(connection.id.value, connection);
    }

    /// Every link lifecycle, drained for shutdown.
    pub(crate) fn remove_all_connections(&mut self) -> Vec<Connection> {
        self.connection_by_identifier.clear();
        self.quarantined.clear();
        let timers = self.timers.clone();
        self.connections
            .drain()
            .map(|(_, mut entry)| {
                self.identities.unpin(entry.peripheral_id.value);
                entry.watchdog.disarm(timers.as_ref(), entry.id.value);
                entry.clear_orphan(timers.as_ref());
                entry
            })
            .collect()
    }

    pub(crate) fn connection_id_in_use(&self, id: ConnectionId) -> bool {
        self.connections.contains_key(&id.value)
            || self.connections.values().any(|connection| {
                matches!(
                    connection.phase,
                    ConnectionPhase::CancellingConnect {
                        pending_reconnect: Some(next),
                    } if next.connection_id == id
                )
            })
    }

    pub(crate) fn take_pending_reconnect_by_connection(
        &mut self,
        id: ConnectionId,
    ) -> Option<PendingReconnect> {
        for connection in self.connections.values_mut() {
            if let ConnectionPhase::CancellingConnect { pending_reconnect } = &mut connection.phase
                && pending_reconnect.is_some_and(|next| next.connection_id == id)
            {
                return pending_reconnect.take();
            }
        }
        None
    }

    pub(crate) fn take_pending_reconnect_by_command(
        &mut self,
        command: CommandId,
    ) -> Option<PendingReconnect> {
        for connection in self.connections.values_mut() {
            if let ConnectionPhase::CancellingConnect { pending_reconnect } = &mut connection.phase
                && pending_reconnect.is_some_and(|next| next.connect_command == command)
            {
                return pending_reconnect.take();
            }
        }
        None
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
        let mut connection = self.connections.remove(&id.value)?;
        self.connection_by_identifier.remove(&connection.identifier);
        self.identities.unpin(connection.peripheral_id.value);
        connection
            .watchdog
            .disarm(self.timers.as_ref(), connection.id.value);
        connection.clear_orphan(self.timers.as_ref());
        Some(connection)
    }

    /// Retires a connected link fail-closed: discovery and I/O get their terminals, every
    /// subscription ends, and the phase becomes `Retiring` so no command or late callback can use
    /// it. The caller then asks CoreBluetooth to drop the link (`shared::cancel_native_link`), whose
    /// `didDisconnectPeripheral:` publishes the link's own terminal.
    ///
    /// Only a `Connected` link is retired: a connecting or disconnecting link is already waiting
    /// for a platform callback that carries its command terminals. Returns whether it retired.
    pub(crate) fn retire_link(
        &mut self,
        connection_id: ConnectionId,
        discovery_error: &BleEventError,
        active_error: &BleEventError,
        queued_error: &BleEventError,
        events: &mut Vec<BleEvent>,
    ) -> bool {
        let timers = self.timers.clone();
        let Some(connection) = self.connected_connection_mut(connection_id) else {
            return false;
        };
        connection.retire_discovery(timers.as_ref(), discovery_error, events);
        connection.retire_io(timers.as_ref(), active_error, queued_error, events);
        connection.clear_orphan(timers.as_ref());
        connection.subscriptions.clear();
        connection.phase = ConnectionPhase::Retiring;
        self.arm_watchdog(connection_id, WatchdogKind::Disconnect);
        true
    }

    pub(crate) fn begin_discovery(
        &mut self,
        command: bleng_core::DiscoverGattCommand,
    ) -> Result<(), bleng_core::CommandDispatchError> {
        let connection = self
            .connected_connection_mut(command.connection_id)
            .ok_or_else(|| {
                bleng_backend_kit::invalid_state("connection lifecycle is not connected")
            })?;
        if connection.discovery_blocks_io() {
            return Err(bleng_backend_kit::invalid_state(
                "an Apple GATT discovery is already active",
            ));
        }
        if !connection.subscriptions.is_empty() {
            return Err(bleng_backend_kit::invalid_state(
                "disable active Apple subscriptions before rediscovering GATT",
            ));
        }
        if connection.has_pending_io() || connection.orphan.is_some() {
            return Err(bleng_backend_kit::invalid_state(
                "Apple GATT discovery cannot replace a database while I/O is pending",
            ));
        }
        connection.discovery = Some(Discovery {
            connection: command.connection_id,
            gatt_session: command.gatt_session_id,
            command: command.command_id,
            services: Vec::new(),
            stage: DiscoveryStage::Services,
            characteristic_count: 0,
            descriptor_count: 0,
        });
        self.arm_watchdog(command.connection_id, WatchdogKind::Discovery);
        Ok(())
    }

    /// Arms (or replaces) the connection's watchdog and schedules its expiry.
    pub(crate) fn arm_watchdog(&mut self, connection_id: ConnectionId, kind: WatchdogKind) {
        let timers = self.timers.clone();
        let timeout = match kind {
            WatchdogKind::CancelConnectDrain => self.io_timeout.min(CANCEL_CONNECT_DRAIN_TIMEOUT),
            _ => self.io_timeout,
        };
        let next_token = &mut self.next_watchdog_token;
        if let Some(connection) = self.connections.get_mut(&connection_id.value) {
            connection.watchdog.arm(
                timers.as_ref(),
                connection_id.value,
                kind,
                timeout,
                next_token,
            );
        }
    }

    /// Arms the orphan fence's deadline (see [`Connection::orphan`]).
    pub(crate) fn arm_orphan_watchdog(&mut self, connection_id: ConnectionId) {
        let timers = self.timers.clone();
        let timeout = self.io_timeout;
        let next_token = &mut self.next_watchdog_token;
        if let Some(connection) = self.connections.get_mut(&connection_id.value) {
            connection.orphan_watchdog.arm(
                timers.as_ref(),
                connection_id.value,
                (),
                timeout,
                next_token,
            );
        }
    }

    pub(crate) fn cancel_watchdog(&mut self, connection_id: ConnectionId) {
        let timers = self.timers.clone();
        if let Some(connection) = self.connections.get_mut(&connection_id.value) {
            connection
                .watchdog
                .disarm(timers.as_ref(), connection_id.value);
        }
    }

    pub(crate) fn active_resource_counts(&self) -> Vec<(String, u64)> {
        let pending_io: usize = self
            .connections
            .values()
            .map(|link| {
                link.io.len()
                    + usize::from(link.discovery.is_some())
                    + usize::from(link.orphan_discovery.is_some())
                    + usize::from(link.orphan.is_some())
            })
            .sum();
        bleng_backend_kit::resource_counts(
            u64::from(self.manager.is_some()),
            self.connections.len() as u64,
            self.peripherals.len() as u64,
            pending_io as u64,
        )
    }
}

/// The enable mode CoreBluetooth can actually deliver for one request.
pub(crate) fn select_notification_mode(
    request: NotificationModeRequest,
    properties: CharacteristicProperties,
) -> Result<NotificationMode, &'static str> {
    bleng_backend_kit::notifications::select_notification_mode(request, properties, true)
}

pub(crate) fn write_type_is_without_response(command: &WriteCharacteristicCommand) -> bool {
    command.write_type == WriteType::WithoutResponse
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
