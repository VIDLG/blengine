//! The canonical [`bleng_core::BleBackend`] implementation for Apple platforms.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bleng_backend_kit::lease::ProcessLease;
use bleng_backend_kit::scan::StopScanCheck;
use bleng_backend_kit::timer::TimerService;
use bleng_backend_kit::{invalid_state, not_supported};
use bleng_core::{
    AdoptPlatformCommand, BackendCapabilities, BackendError, BackendEventIngressHandle, BleBackend,
    BleCommand, BleEvent, CancelOperationRequest, CancelOutcome, CharacteristicProperties,
    CommandDispatchError, ConnectCommand, ConnectionId, ConnectionState, ConnectionStateResult,
    CreateBondCommand, DeviceQueryKind, DeviceRecord, DisconnectCommand, DiscoverGattCommand,
    GattCharacteristicId, GattDescriptorId, GattSessionId, InitializeCommand, MtuCommand, MtuInfo,
    NotificationAction, PhyCommand, Platform, QueryDevicesCommand, ReadCharacteristicCommand,
    ReadDescriptorCommand, ReadRssiCommand, RefreshGattCacheCommand, RemoveBondCommand,
    SetConnectionPriorityCommand, SetNotificationsCommand, StartScanCommand, StopScanCommand,
    WriteCharacteristicCommand, WriteDescriptorCommand,
};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_core_bluetooth::{
    CBCentralManager, CBCentralManagerOptionRestoreIdentifierKey,
    CBCentralManagerOptionShowPowerAlertKey, CBCentralManagerScanOptionAllowDuplicatesKey,
    CBCharacteristic, CBCharacteristicWriteType, CBDescriptor, CBManager, CBUUID,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};

use crate::delegate::Delegate;
use crate::gatt::{cancel_operation, drive_io};
use crate::mapper;
use crate::model::{
    Connection, ConnectionPhase, DEFAULT_IO_TIMEOUT, IoOperation, PendingReconnect, Recovery,
    State, select_notification_mode,
};
use crate::native::{NativeQueue, NativeRetained, serial_queue};
use crate::shared::{Shared, command_completed, identifier_of};

static LEASE: AtomicBool = AtomicBool::new(false);

/// The Rust CoreBluetooth backend.
///
/// One instance owns the process's CoreBluetooth controller lease; a second `new` fails with
/// [`BackendError::ResourceBusy`] instead of competing for the same controller.
pub struct AppleBackend {
    shared: Arc<Shared>,
    controller: Arc<Controller>,
    timers: TimerService,
    dispose_gate: Mutex<()>,
}

pub(crate) struct Controller {
    pub(crate) shared: Arc<Shared>,
    queue: NativeQueue,
    lease: Mutex<Option<ProcessLease>>,
    /// The iOS restore identity, when this process may request state restoration.
    restore_identifier: Option<String>,
}

impl AppleBackend {
    pub fn new() -> Result<Self, BackendError> {
        Self::with_io_timeout(DEFAULT_IO_TIMEOUT)
    }

    /// Builds the backend with an explicit GATT/discovery watchdog.
    pub fn with_io_timeout(io_timeout: Duration) -> Result<Self, BackendError> {
        bleng_backend_kit::timer::validate_io_timeout(io_timeout)?;
        let lease = ProcessLease::acquire(
            &LEASE,
            "another Apple backend owns the process CoreBluetooth controller lease",
        )?;
        let shared = Arc::new(crate::shared::shared(io_timeout));
        let timers = TimerService::start({
            let shared = shared.clone();
            move |connection, token| crate::shared::expire(&shared, connection, token)
        })
        .map_err(|error| BackendError::BackendAssembly {
            detail: format!("cannot start the Apple watchdog thread: {error}"),
        })?;
        {
            let handle = timers.handle();
            shared.act(|state, _events| state.timers = Some(handle));
        }
        let controller = Arc::new(Controller {
            shared: shared.clone(),
            queue: serial_queue("dev.blengine.bleng.apple"),
            lease: Mutex::new(Some(lease)),
            // iOS only, and only when this app declared `bluetooth-central`: see `restore`.
            restore_identifier: crate::restore::identifier(),
        });
        Ok(Self {
            shared,
            controller,
            timers,
            dispose_gate: Mutex::new(()),
        })
    }

    fn dispose_inner(&self) -> Result<(), BackendError> {
        // Serialize concurrent `dispose()` / `Drop` callers so no caller returns `Ok(())`
        // (and attempts to acquire the process lease again) before timers, ObjC objects, and the
        // serial CoreBluetooth delegate queue have completely drained. When re-entered from this
        // backend's own delegate queue or watchdog thread while another thread holds `dispose_gate`
        // to join/drain us, bail via `try_lock` to avoid an AB-BA self-deadlock.
        let reentrant_worker = crate::delegate::in_delegate_queue_for(&self.controller)
            || self.timers.is_current_thread();
        let _dispose_gate = if reentrant_worker {
            match self.dispose_gate.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
            }
        } else {
            self.dispose_gate.lock().unwrap_or_else(|e| e.into_inner())
        };
        // The native teardown is sent inside the same lock section that retires the state, like
        // every other CoreBluetooth message (see the crate's threading rule): a delegate callback
        // queued behind it observes `disposed` and an empty state, never a half-torn one. The
        // retained handles leave the section only to be released after unlocking, so a final
        // `dealloc` never runs while the lock is held.
        let Some(retired) = self.shared.act(|state, _events| {
            if state.disposed {
                return None;
            }
            state.disposed = true;
            // Release the backend's sole long-lived ingress root before returning, and disconnect
            // the timer channel so its thread can stop.
            state.ingress = None;
            let _ = state.scans.reset();
            state.timers = None;
            let manager = state.manager.take();
            let connections = state.remove_all_connections();
            let peripherals = state.take_peripherals();
            if let Some(manager) = &manager {
                let manager = manager.as_ref();
                if unsafe { manager.state() } == objc2_core_bluetooth::CBManagerState::PoweredOn {
                    unsafe { manager.stopScan() };
                    for connection in &connections {
                        if let Some(peripheral) = peripherals
                            .iter()
                            .find(|entry| entry.id == connection.peripheral_id)
                        {
                            unsafe {
                                manager.cancelPeripheralConnection(peripheral.native.as_ref())
                            };
                        }
                    }
                }
                unsafe { manager.setDelegate(None) };
            }
            for peripheral in &peripherals {
                unsafe { peripheral.native.as_ref().setDelegate(None) };
            }
            Some((manager, state.delegate.take(), connections, peripherals))
        }) else {
            return Ok(());
        };
        // Never join the watchdog thread under the lock: an expiry may be waiting for it.
        self.timers.shutdown();
        drop(retired);
        // Wait for any in-flight `initialize()` or `replace_if_needed()` holding `lease_guard`,
        // extract the process lease locally, and keep it held until the serial CoreBluetooth
        // delegate queue has drained every callback queued before `setDelegate(None)`.
        let lease = self
            .controller
            .lease
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if !crate::delegate::in_delegate_queue_for(&self.controller) {
            self.controller.queue.0.exec_sync(|| {});
        }
        drop(lease);
        Ok(())
    }
}

impl Drop for AppleBackend {
    fn drop(&mut self) {
        let _ = self.dispose_inner();
    }
}

fn require_owner(state: &State) -> Result<(), CommandDispatchError> {
    if state.disposed {
        return Err(CommandDispatchError::Closed);
    }
    if state.manager.is_none() && state.recovery == Recovery::Idle {
        return Err(invalid_state("the Apple backend is not initialized"));
    }
    Ok(())
}

fn require_ready(state: &State) -> Result<(), CommandDispatchError> {
    require_owner(state)?;
    if state.recovery != Recovery::Idle {
        return Err(unavailable());
    }
    Ok(())
}

fn manager(state: &State) -> Result<NativeRetained<CBCentralManager>, CommandDispatchError> {
    state
        .manager
        .as_ref()
        .cloned()
        .ok_or_else(|| invalid_state("the Apple backend is not initialized"))
}

fn availability_error(
    manager: &CBCentralManager,
    operation: &str,
) -> Option<bleng_core::BleEventError> {
    let authorization = unsafe { CBManager::authorization_class() };
    let adapter = unsafe { manager.state() };
    mapper::availability_error(adapter, authorization, operation)
}

fn require_connection_not_supported(
    state: &State,
    connection_id: ConnectionId,
    detail: &str,
) -> Result<(), CommandDispatchError> {
    require_ready(state)?;
    if state.connection(connection_id).is_none() {
        return Err(invalid_state("connection lifecycle is not connected"));
    }
    Err(not_supported(detail))
}

fn unavailable() -> CommandDispatchError {
    CommandDispatchError::BackendUnavailable {
        detail: "Apple CoreBluetooth manager is unavailable".to_owned(),
        platform_details: None,
    }
}

fn not_found(detail: &str) -> bleng_core::BleEventError {
    bleng_backend_kit::event_error(bleng_core::BleErrorCategory::NotFound, detail)
}

fn manager_options(
    restore_identifier: Option<&str>,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let show_power_key = unsafe { CBCentralManagerOptionShowPowerAlertKey };
    let show_power: Retained<AnyObject> = Retained::into_super(Retained::into_super(
        Retained::into_super(NSNumber::new_bool(false)),
    ));
    let Some(identifier) = restore_identifier else {
        return NSDictionary::from_retained_objects(&[show_power_key], &[show_power]);
    };
    // The option is what makes iOS hand a preserved central back after relaunching the app; the
    // delegate already keeps those peers native without claiming them (see `restore`).
    let restore_key = unsafe { CBCentralManagerOptionRestoreIdentifierKey };
    let restore: Retained<AnyObject> =
        Retained::into_super(Retained::into_super(NSString::from_str(identifier)));
    NSDictionary::from_retained_objects(&[show_power_key, restore_key], &[show_power, restore])
}

/// One resolved characteristic plus the native object the queued operation needs.
struct CharacteristicTarget {
    characteristic: NativeRetained<CBCharacteristic>,
    properties: CharacteristicProperties,
}

fn resolve_characteristic<'a>(
    state: &'a mut State,
    connection_id: ConnectionId,
    gatt_session: GattSessionId,
    characteristic_id: GattCharacteristicId,
    operation: &str,
) -> Result<(&'a Connection, CharacteristicTarget), CommandDispatchError> {
    let connection = state
        .connected_connection_mut(connection_id)
        .ok_or_else(|| invalid_state("connection lifecycle is not connected"))?;
    if connection.gatt_session != Some(gatt_session) {
        return Err(invalid_state(&format!(
            "the GATT session is not the current one for {operation}"
        )));
    }
    let characteristic = connection
        .characteristics
        .get(&characteristic_id)
        .cloned()
        .ok_or_else(|| {
            invalid_state(&format!(
                "the characteristic was not discovered for {operation}"
            ))
        })?;
    let properties = mapper::properties(unsafe { characteristic.as_ref().properties() });
    Ok((
        connection,
        CharacteristicTarget {
            characteristic,
            properties,
        },
    ))
}

struct DescriptorTarget {
    descriptor: NativeRetained<CBDescriptor>,
    uuid: bleng_core::BluetoothUuid,
}

fn resolve_descriptor(
    state: &mut State,
    connection_id: ConnectionId,
    gatt_session: GattSessionId,
    characteristic_id: GattCharacteristicId,
    descriptor_id: GattDescriptorId,
    operation: &str,
) -> Result<DescriptorTarget, CommandDispatchError> {
    let connection = state
        .connected_connection_mut(connection_id)
        .ok_or_else(|| invalid_state("connection lifecycle is not connected"))?;
    if connection.gatt_session != Some(gatt_session) {
        return Err(invalid_state(&format!(
            "the GATT session is not the current one for {operation}"
        )));
    }
    let entry = connection
        .descriptors
        .get(&descriptor_id)
        .filter(|entry| entry.characteristic == characteristic_id)
        .cloned()
        .ok_or_else(|| {
            invalid_state(&format!(
                "the descriptor was not discovered for {operation}"
            ))
        })?;
    Ok(DescriptorTarget {
        descriptor: entry.native,
        uuid: entry.uuid,
    })
}

fn enqueue(
    state: &mut State,
    connection_id: ConnectionId,
    operation: IoOperation,
) -> Result<(), CommandDispatchError> {
    let connection = state
        .connected_connection_mut(connection_id)
        .ok_or_else(|| invalid_state("connection lifecycle is not connected"))?;
    if connection.orphan.is_some() || connection.orphan_discovery.is_some() {
        return Err(invalid_state(
            "the Apple link is draining a native callback",
        ));
    }
    // RSSI can wait in the FIFO while discovery owns the dispatch slot and deadline.
    if connection.discovery.is_some() && operation.is_session_scoped() {
        return Err(invalid_state("an Apple GATT discovery is already active"));
    }
    connection.io.try_push_back(operation)
}

impl Controller {
    /// Wait for the old manager callback to return on `self.queue` before retiring its native
    /// objects, then run replacement off `self.queue` so iOS state-restoration
    /// `initWithDelegate:queue:options:` can never self-deadlock on `self.queue`.
    pub(crate) fn schedule_replacement(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.queue.0.exec_async(move || {
            let Some(controller) = weak.upgrade() else {
                return;
            };
            let _queue_guard = crate::delegate::DelegateQueueGuard::enter(&controller);
            let weak_worker = Arc::downgrade(&controller);
            let run = move || {
                let Some(controller) = weak_worker.upgrade() else {
                    return;
                };
                if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    controller.replace_if_needed();
                })) {
                    std::mem::forget(payload);
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        controller.shared.act(|state, events| {
                            crate::shared::fail_closed_after_panic(
                                state,
                                "manager replacement",
                                None,
                                events,
                            );
                        });
                    }));
                }
            };
            if std::thread::Builder::new()
                .name("bleng-apple-recovery".to_owned())
                .spawn(run)
                .is_err()
            {
                let invalidated = controller.shared.act(|state, events| {
                    if !state.disposed && state.recovery == Recovery::Queued {
                        if let Some(manager) = state.manager.as_ref() {
                            let code = unsafe { manager.as_ref().state() };
                            let auth = unsafe { CBManager::authorization_class() };
                            return crate::connection::handle_adapter_state_change(
                                state, code, auth, events,
                            );
                        }
                        state.recovery = Recovery::Idle;
                    }
                    Vec::new()
                });
                drop(invalidated);
            }
        });
    }

    fn replace_if_needed(self: &Arc<Self>) {
        let Ok(lease) = self.lease_guard() else {
            return;
        };
        let mut lease = Some(lease);
        let mut released = Vec::new();
        let retired = self.shared.act(|state, events| {
            if state.disposed || state.recovery != Recovery::Queued {
                return None;
            }
            let manager = state.manager.as_ref()?;
            let code = unsafe { manager.as_ref().state() };
            let auth = unsafe { CBManager::authorization_class() };
            // A late terminal or a new loss may have arrived before this recovery turn.
            if !state.queue_recovery(code, auth) {
                drop(lease.take());
                released =
                    crate::connection::handle_adapter_state_change(state, code, auth, events);
                return None;
            }
            let manager = state.manager.take()?;
            unsafe { manager.as_ref().setDelegate(None) };
            state.recovery = Recovery::AwaitingState;
            state.initializing = true;
            Some((manager, state.delegate.take()))
        });
        drop(released);
        let Some((old, delegate)) = retired else {
            return;
        };
        // Never register an iOS restoration identifier twice. If CoreBluetooth
        // still retains the old manager, keep the original quarantine and peripheral cache intact.
        let previous = objc2::rc::Weak::from_retained(&old.0);
        drop(old);
        if let Some(manager) = previous.load() {
            let mut manager = Some(manager);
            let mut delegate = delegate;
            let invalidated = self.shared.act(|state, events| {
                if state.disposed {
                    return Vec::new();
                }
                state.initializing = false;
                state.delegate = delegate.take();
                let restored_manager = manager.take().expect("checked above");
                unsafe {
                    restored_manager.setDelegate(
                        state
                            .delegate
                            .as_ref()
                            .map(|d| ProtocolObject::from_ref(d.as_ref())),
                    )
                };
                let code = unsafe { restored_manager.state() };
                let auth = unsafe { CBManager::authorization_class() };
                state.manager = Some(NativeRetained(restored_manager));
                // We kept the old manager rather than installing a replacement, so restore
                // `Recovery::Queued` before folding its state: leaving `Recovery::AwaitingState`
                // would suppress `was_known` and `recovering` checks on rollback.
                state.recovery = Recovery::Queued;
                drop(lease.take());
                crate::connection::handle_adapter_state_change(state, code, auth, events)
            });
            // Drop any retained ObjC handles outside the state lock when disposal won the race.
            drop(delegate);
            drop(manager);
            drop(invalidated);
            return;
        }
        drop(delegate);
        let invalidated = self
            .shared
            .act(|state, _| state.clear_invalidated_peripherals());
        drop(invalidated);
        if let Some(lease) = lease
            && let Err(error) = self.install(lease)
        {
            tracing::debug!(?error, "Apple manager replacement interrupted");
        }
    }

    fn initialize(
        self: &Arc<Self>,
        command: InitializeCommand,
    ) -> Result<(), CommandDispatchError> {
        let lease = self.lease_guard()?;
        self.shared.act(|state, _events| {
            if state.disposed {
                return Err(CommandDispatchError::Closed);
            }
            if state.ingress.is_none() {
                return Err(invalid_state(
                    "the Apple backend event ingress is not bound",
                ));
            }
            if state.manager.is_some()
                || state.init_command.is_some()
                || state.initializing
                || state.recovery != Recovery::Idle
            {
                return Err(invalid_state("the Apple backend is already initialized"));
            }
            state.initializing = true;
            state.init_command = Some(command.command_id);
            Ok(())
        })?;
        self.install(lease)
    }

    // Disposal waits outside the state lock for construction to finish. Release
    // before delivering events so a sink can request shutdown without deadlock.
    fn lease_guard(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<ProcessLease>>, CommandDispatchError> {
        let guard = self.lease.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            return Err(CommandDispatchError::Closed);
        }
        Ok(guard)
    }

    fn install(
        self: &Arc<Self>,
        lease: std::sync::MutexGuard<'_, Option<ProcessLease>>,
    ) -> Result<(), CommandDispatchError> {
        struct InitGuard<'a> {
            shared: &'a Shared,
            active: bool,
        }
        impl Drop for InitGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let old_delegate = self.shared.act(|state, _events| {
                        state.initializing = false;
                        state.init_command = None;
                        state.deferred_init_state = None;
                        state.delegate.take()
                    });
                    drop(old_delegate);
                }
            }
        }
        let mut init_guard = InitGuard {
            shared: &self.shared,
            active: true,
        };
        let delegate = NativeRetained(Delegate::new(Arc::downgrade(self)));
        self.shared.act(|state, _| {
            if state.disposed {
                return Err(CommandDispatchError::Closed);
            }
            state.delegate = Some(delegate.clone());
            Ok(())
        })?;
        let mut released = Vec::new();
        // Create `CBCentralManager` outside the state mutex: on iOS background state restoration,
        // `initWithDelegate:queue:options:` can synchronously invoke `centralManager:willRestoreState:`
        // on our delegate queue before returning, which acquires the same state mutex.
        let options = manager_options(self.restore_identifier.as_deref());
        let manager = unsafe {
            CBCentralManager::initWithDelegate_queue_options(
                CBCentralManager::alloc(),
                Some(ProtocolObject::from_ref(delegate.as_ref())),
                Some(&*self.queue.0),
                Some(&*options),
            )
        };
        let mut lease = Some(lease);
        let discarded = self.shared.act(|state, events| {
            state.initializing = false;
            init_guard.active = false;
            if state.disposed {
                state.deferred_init_state = None;
                unsafe { manager.setDelegate(None) };
                return Some(manager);
            }
            state.manager = Some(NativeRetained(manager));
            drop(lease.take());
            if state.recovery == Recovery::AwaitingState {
                state.manager_replaced();
            }
            if let Some((code, authorization)) = state.deferred_init_state.take() {
                released = crate::connection::handle_adapter_state_change(
                    state,
                    code,
                    authorization,
                    events,
                );
                if crate::connection::take_restored_scan_stop(state, code)
                    && let Some(manager) = state.manager.as_ref()
                {
                    unsafe { manager.as_ref().stopScan() };
                }
            }
            None
        });
        let was_disposed = discarded.is_some();
        drop(released);
        drop(discarded);
        if was_disposed {
            Err(CommandDispatchError::Closed)
        } else {
            Ok(())
        }
    }
}

impl AppleBackend {
    fn query_devices(&self, command: QueryDevicesCommand) -> Result<(), CommandDispatchError> {
        let result = self.shared.act(|state, events| {
            require_ready(state)?;
            let manager = manager(state)?;
            match command.kind {
                DeviceQueryKind::Connected => {}
                DeviceQueryKind::Companion => {
                    return Err(not_supported(
                        "CoreBluetooth has no companion-device associations; companion pairing is an Android platform feature",
                    ));
                }
                DeviceQueryKind::Bonded => {
                    return Err(not_supported(
                        "CoreBluetooth exposes no bonded-device inventory",
                    ));
                }
            }
            if command.service_uuids.is_empty() {
                return Err(CommandDispatchError::InvalidRequest {
                    detail: "a connected-device query on Apple requires at least one service UUID"
                        .to_owned(),
                });
            }
            if let Some(error) = availability_error(manager.as_ref(), "scan") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(Vec::new());
            }
            let uuids: Vec<Retained<CBUUID>> = command
                .service_uuids
                .iter()
                .map(mapper::cb_uuid)
                .collect();
            let filters = NSArray::from_retained_slice(&uuids);
            let peripherals = unsafe {
                manager
                    .as_ref()
                    .retrieveConnectedPeripheralsWithServices(&filters)
            };
            let mut devices = Vec::new();
            let mut released = Vec::new();
            for peripheral in &*peripherals {
                let identifier = identifier_of(&peripheral);
                let Some((id, evicted)) = state.retain_peripheral(&identifier, &peripheral) else {
                    continue;
                };
                released.extend(evicted);
                let local_name = unsafe { peripheral.name() }.map(|name| name.to_string());
                devices.push(DeviceRecord {
                    key: id.value.to_string(),
                    platform_id: Some(identifier),
                    local_name,
                    connected: true,
                    bonded: false,
                });
            }
            events.push(BleEvent::DevicesListed {
                command_id: command.command_id,
                devices,
            });
            events.push(command_completed(command.command_id, None));
            Ok(released)
        });
        match result {
            Ok(released) => {
                drop(released);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn adopt_platform(&self, command: AdoptPlatformCommand) -> Result<(), CommandDispatchError> {
        let result = self.shared.act(|state, events| {
            require_ready(state)?;
            let manager = manager(state)?;
            if let Some(error) = availability_error(manager.as_ref(), "scan") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(Vec::new());
            }
            let Some(uuid) = NSUUID::initWithUUIDString(
                NSUUID::alloc(),
                &NSString::from_str(&command.platform_id),
            ) else {
                events.push(command_completed(
                    command.command_id,
                    Some(not_found(
                        "CoreBluetooth does not know this platform identity",
                    )),
                ));
                return Ok(Vec::new());
            };
            let identifiers = NSArray::from_retained_slice(&[uuid]);
            let found = unsafe {
                manager
                    .as_ref()
                    .retrievePeripheralsWithIdentifiers(&identifiers)
            };
            let Some(peripheral) = found.iter().next() else {
                events.push(command_completed(
                    command.command_id,
                    Some(not_found(
                        "CoreBluetooth does not know this platform identity",
                    )),
                ));
                return Ok(Vec::new());
            };
            let identifier = identifier_of(&peripheral);
            let Some((id, released)) = state.retain_peripheral(&identifier, &peripheral) else {
                events.push(command_completed(
                    command.command_id,
                    Some(mapper::internal_error(
                        "Apple peripheral id space is exhausted",
                    )),
                ));
                return Ok(Vec::new());
            };
            events.push(BleEvent::PlatformPeerAdopted {
                command_id: command.command_id,
                peripheral_id: id,
            });
            events.push(command_completed(command.command_id, None));
            Ok(released)
        });
        match result {
            Ok(released) => {
                drop(released);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn start_scan(&self, command: StartScanCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            if command.options.android.is_some() {
                return Err(not_supported("CoreBluetooth has no Android scan tuning"));
            }
            let manager = manager(state)?;
            if let Some(error) = availability_error(manager.as_ref(), "scan") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
            }
            if state.scans.is_active() {
                return Err(invalid_state("an Apple scan is already active"));
            }
            state
                .scans
                .start(command.scan_session_id, command.options.clone());
            let uuids: Vec<Retained<CBUUID>> = command
                .options
                .service_uuids
                .iter()
                .map(mapper::cb_uuid)
                .collect();
            let services = (!uuids.is_empty()).then(|| NSArray::from_retained_slice(&uuids));
            let key = unsafe { CBCentralManagerScanOptionAllowDuplicatesKey };
            // When software predicates (name, RSSI, manufacturer data) are present, CoreBluetooth
            // must deliver duplicate packets so an early packet that fails a software predicate
            // (for example, missing local name before scan response, or RSSI below threshold) does
            // not coalesce away a later matching packet. `allow_duplicates == false` is then
            // enforced post-predicate in `Delegate::central_manager_did_discover` via
            // `ActiveScan::should_deliver_advertisement`.
            let request_duplicates = command.options.allow_duplicates
                || bleng_backend_kit::scan::has_software_predicates(&command.options);
            let value: Retained<AnyObject> = Retained::into_super(Retained::into_super(
                Retained::into_super(NSNumber::new_bool(request_duplicates)),
            ));
            let options = NSDictionary::from_retained_objects(&[key], &[value]);
            unsafe {
                manager
                    .as_ref()
                    .scanForPeripheralsWithServices_options(services.as_deref(), Some(&options))
            };
            events.push(BleEvent::ScanStarted {
                command_id: command.command_id,
                scan_id: command.scan_session_id,
            });
            events.push(command_completed(command.command_id, None));
            Ok(())
        })
    }

    fn stop_scan(&self, command: StopScanCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_owner(state)?;
            match state.scans.stop_check(command.scan_session_id) {
                StopScanCheck::AlreadyStopped => {
                    events.push(command_completed(command.command_id, None));
                    return Ok(());
                }
                StopScanCheck::NotActive => {
                    return Err(invalid_state(
                        "the requested Apple scan session is not active",
                    ));
                }
                StopScanCheck::Active => {}
            }
            let manager = manager(state)?;
            state.scans.finish_stop(command.scan_session_id);
            if unsafe { manager.as_ref().state() }
                == objc2_core_bluetooth::CBManagerState::PoweredOn
            {
                unsafe { manager.as_ref().stopScan() };
            }
            events.push(BleEvent::ScanStopped {
                scan_id: command.scan_session_id,
                result: bleng_core::ScanStopResult::Ok {
                    reason: bleng_core::ScanStopReason::Requested {
                        command_id: command.command_id,
                    },
                },
            });
            events.push(command_completed(command.command_id, None));
            Ok(())
        })
    }

    fn connect(&self, command: ConnectCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let manager = manager(state)?;
            let peripheral = state
                .peripheral_owned(command.peripheral_id)
                .ok_or_else(|| CommandDispatchError::InvalidRequest {
                    detail: "the peripheral ID was not discovered by this Apple backend".to_owned(),
                })?;
            let identifier = identifier_of(peripheral.as_ref());
            if let Some(error) = availability_error(manager.as_ref(), "connection") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
            }
            if state.connection_id_in_use(command.connection_id) {
                return Err(CommandDispatchError::InvalidRequest {
                    detail: "the connection ID is already in use by this Apple backend".to_owned(),
                });
            }
            if let Some(&existing_id) = state.connection_by_identifier.get(&identifier) {
                let queued = state.connection_mut(existing_id).is_some_and(|connection| {
                    if let ConnectionPhase::CancellingConnect { pending_reconnect } =
                        &mut connection.phase
                        && pending_reconnect.is_none()
                    {
                        *pending_reconnect = Some(PendingReconnect {
                            connection_id: command.connection_id,
                            peripheral_id: command.peripheral_id,
                            connect_command: command.command_id,
                        });
                        true
                    } else {
                        false
                    }
                });
                if queued {
                    // Park behind the cancelling connect until CoreBluetooth's stale
                    // `didDisconnectPeripheral:` / `didFailToConnectPeripheral:` drains. A drain
                    // timeout fails this command instead of reusing the same native identity.
                    let _ = command.auto_connect;
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: Some(command.command_id),
                        connection_id: command.connection_id,
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Connecting,
                        },
                    });
                    return Ok(());
                }
                return Err(invalid_state(
                    "the peripheral already has an active connection lifecycle",
                ));
            }
            state.admit_new_link(&identifier)?;
            state.insert_connection(Connection::new(
                command.connection_id,
                command.peripheral_id,
                identifier,
                command.command_id,
            ));
            state.clear_restored(command.peripheral_id);
            // CoreBluetooth's `connectPeripheral:options:` never times out and stays pending until
            // the peer advertises or the request is cancelled, so `command.auto_connect` is
            // satisfied natively without a separate option key.
            let _ = command.auto_connect;
            unsafe {
                manager
                    .as_ref()
                    .connectPeripheral_options(peripheral.as_ref(), None)
            };
            events.push(BleEvent::ConnectionStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connecting,
                },
            });
            Ok(())
        })
    }

    fn disconnect(&self, command: DisconnectCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let manager = manager(state)?;
            if let Some(pending) = state.take_pending_reconnect_by_connection(command.connection_id)
            {
                events.push(command_completed(
                    pending.connect_command,
                    Some(mapper::cancelled_error(
                        "the pending CoreBluetooth connect was cancelled by disconnect",
                    )),
                ));
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command.command_id),
                    connection_id: command.connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                });
                events.push(command_completed(command.command_id, None));
                return Ok(());
            }
            let (pending_connect, peripheral_id) = {
                let connection = state
                    .connection(command.connection_id)
                    .ok_or_else(|| invalid_state("connection lifecycle is not active"))?;
                let pending_connect = match connection.phase {
                    ConnectionPhase::Connecting => true,
                    ConnectionPhase::Connected => false,
                    ConnectionPhase::CancellingConnect { .. }
                    | ConnectionPhase::Disconnecting { .. }
                    | ConnectionPhase::Retiring => {
                        return Err(invalid_state("connection lifecycle is not active"));
                    }
                };
                (pending_connect, connection.peripheral_id)
            };
            let peripheral = state
                .peripheral_owned(peripheral_id)
                .ok_or_else(unavailable)?;
            let timers = state.timers.clone();
            let retirement = mapper::connection_error(
                None,
                "the connection was retired during CoreBluetooth GATT activity",
            );
            let powered_on = unsafe { manager.as_ref().state() }
                == objc2_core_bluetooth::CBManagerState::PoweredOn;
            if !powered_on {
                // CoreBluetooth rejects `cancelPeripheralConnection:` when the manager is not
                // powered on. Retire the link locally and quarantine the peer until a native
                // terminal or manager replacement clears it, instead of arming a 30s watchdog.
                unsafe { peripheral.as_ref().setDelegate(None) };
                if let Some(mut connection) = state.quarantine_connection(command.connection_id) {
                    if pending_connect && let Some(connect_cmd) = connection.connect_command {
                        events.push(command_completed(
                            connect_cmd,
                            Some(mapper::cancelled_error(
                                "the pending CoreBluetooth connect was cancelled by disconnect",
                            )),
                        ));
                    }
                    connection.retire_discovery(timers.as_ref(), &retirement, events);
                    connection.retire_io(timers.as_ref(), &retirement, &retirement, events);
                    connection.subscriptions.clear();
                }
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command.command_id),
                    connection_id: command.connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                });
                events.push(command_completed(command.command_id, None));
                return Ok(());
            }
            if let Some(connection) = state.connection_mut(command.connection_id) {
                connection.phase = ConnectionPhase::Disconnecting {
                    command: command.command_id,
                    pending_connect,
                };
                connection.retire_discovery(timers.as_ref(), &retirement, events);
                connection.retire_io(timers.as_ref(), &retirement, &retirement, events);
                connection.clear_orphan(timers.as_ref());
                connection.subscriptions.clear();
            }
            state.arm_watchdog(
                command.connection_id,
                crate::model::WatchdogKind::Disconnect,
            );
            unsafe {
                manager
                    .as_ref()
                    .cancelPeripheralConnection(peripheral.as_ref())
            };
            Ok(())
        })
    }

    fn discover_gatt(&self, command: DiscoverGattCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let manager = manager(state)?;
            let peripheral_id = state
                .connected_connection_mut(command.connection_id)
                .ok_or_else(|| invalid_state("connection lifecycle is not connected"))?
                .peripheral_id;
            let peripheral = state
                .peripheral_owned(peripheral_id)
                .ok_or_else(unavailable)?;
            if let Some(error) = availability_error(manager.as_ref(), "connection") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
            }
            let delegate = state.delegate.clone().ok_or_else(unavailable)?;
            state.begin_discovery(command)?;
            unsafe {
                peripheral
                    .as_ref()
                    .setDelegate(Some(ProtocolObject::from_ref(delegate.as_ref())));
                peripheral.as_ref().discoverServices(None);
            }
            Ok(())
        })
    }

    fn read_characteristic(
        &self,
        command: ReadCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let (connection, target) = resolve_characteristic(
                state,
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "read characteristic",
            )?;
            connection.validate_read(command.characteristic_id)?;
            // A surviving native registration can outlive the previous GATT database.
            if unsafe { target.characteristic.as_ref().isNotifying() } {
                return Err(invalid_state(
                    "CoreBluetooth is still notifying on this characteristic",
                ));
            }
            enqueue(
                state,
                command.connection_id,
                IoOperation::Read {
                    command,
                    characteristic_id: command.characteristic_id,
                    characteristic: target.characteristic,
                },
            )?;
            drive_io(state, command.connection_id, events);
            Ok(())
        })
    }

    fn write_characteristic(
        &self,
        command: WriteCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let (_, target) = resolve_characteristic(
                state,
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "write characteristic",
            )?;
            bleng_backend_kit::notifications::validate_write_type(
                command.write_type,
                target.properties,
            )?;
            let connection_id = command.connection_id;
            enqueue(
                state,
                connection_id,
                IoOperation::Write {
                    characteristic_id: command.characteristic_id,
                    characteristic: target.characteristic,
                    command,
                },
            )?;
            drive_io(state, connection_id, events);
            Ok(())
        })
    }

    fn read_descriptor(&self, command: ReadDescriptorCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let target = resolve_descriptor(
                state,
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                command.descriptor_id,
                "read descriptor",
            )?;
            enqueue(
                state,
                command.connection_id,
                IoOperation::ReadDescriptor {
                    command,
                    descriptor_id: command.descriptor_id,
                    descriptor: target.descriptor,
                },
            )?;
            drive_io(state, command.connection_id, events);
            Ok(())
        })
    }

    fn write_descriptor(
        &self,
        command: WriteDescriptorCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let target = resolve_descriptor(
                state,
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                command.descriptor_id,
                "write descriptor",
            )?;
            if bleng_backend_kit::notifications::is_client_configuration(&target.uuid.value) {
                return Err(not_supported(
                    "CoreBluetooth configures a client characteristic configuration descriptor through setNotifyValue(_:for:); a direct descriptor write is not permitted",
                ));
            }
            let connection_id = command.connection_id;
            let descriptor_id = command.descriptor_id;
            enqueue(
                state,
                connection_id,
                IoOperation::WriteDescriptor {
                    command,
                    descriptor_id,
                    descriptor: target.descriptor,
                },
            )?;
            drive_io(state, connection_id, events);
            Ok(())
        })
    }

    fn set_notifications(
        &self,
        command: SetNotificationsCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let (connection, target) = resolve_characteristic(
                state,
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "set notifications",
            )?;
            connection.validate_subscription(&command)?;
            let (enable, mode) = match command.action {
                NotificationAction::Enable { mode: requested } => {
                    match select_notification_mode(requested, target.properties) {
                        Ok(mode) => (true, Some(mode)),
                        Err(detail) => return Err(not_supported(detail)),
                    }
                }
                NotificationAction::Disable => (false, None),
            };

            enqueue(
                state,
                command.connection_id,
                IoOperation::SetNotifications {
                    command,
                    characteristic_id: command.characteristic_id,
                    characteristic: target.characteristic,
                    enable,
                    mode,
                },
            )?;
            drive_io(state, command.connection_id, events);
            Ok(())
        })
    }

    fn read_rssi(&self, command: ReadRssiCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            enqueue(state, command.connection_id, IoOperation::Rssi { command })?;
            drive_io(state, command.connection_id, events);
            Ok(())
        })
    }

    fn mtu(&self, command: MtuCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            if command.request.is_some() {
                return Err(not_supported(
                    "CoreBluetooth does not support explicit MTU requests",
                ));
            }
            let peripheral_id = {
                let connection = state
                    .connected_connection_mut(command.connection_id)
                    .ok_or_else(|| invalid_state("connection lifecycle is not connected"))?;
                connection.peripheral_id
            };
            let peripheral = state
                .peripheral_owned(peripheral_id)
                .ok_or_else(unavailable)?;
            let with_response = unsafe {
                peripheral
                    .as_ref()
                    .maximumWriteValueLengthForType(CBCharacteristicWriteType::WithResponse)
            };
            let without_response = unsafe {
                peripheral
                    .as_ref()
                    .maximumWriteValueLengthForType(CBCharacteristicWriteType::WithoutResponse)
            };
            events.push(BleEvent::MtuRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                info: MtuInfo {
                    mtu: None,
                    maximum_write_with_response: u16::try_from(with_response).ok(),
                    maximum_write_without_response: u16::try_from(without_response).ok(),
                },
            });
            events.push(command_completed(command.command_id, None));
            Ok(())
        })
    }

    fn phy(&self, command: PhyCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_connection_not_supported(
                state,
                command.connection_id,
                "CoreBluetooth does not expose connection PHY negotiation or readback",
            )
        })
    }

    fn set_connection_priority(
        &self,
        command: SetConnectionPriorityCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_connection_not_supported(
                state,
                command.connection_id,
                "CoreBluetooth does not expose connection priority",
            )
        })
    }

    fn create_bond(&self, command: CreateBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_connection_not_supported(
                state,
                command.connection_id,
                "CoreBluetooth does not expose bonding initiation",
            )
        })
    }

    fn remove_bond(&self, command: RemoveBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_connection_not_supported(
                state,
                command.connection_id,
                "CoreBluetooth does not expose bond removal",
            )
        })
    }

    fn refresh_gatt_cache(
        &self,
        command: RefreshGattCacheCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_connection_not_supported(
                state,
                command.connection_id,
                "CoreBluetooth has no GATT-cache invalidation API",
            )
        })
    }
}

impl BleBackend for AppleBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        Ok(BackendCapabilities::new(Platform::Apple))
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.shared.act(|state, _events| {
            if state.disposed {
                return Err(BackendError::BackendAssembly {
                    detail: "the Apple backend is already disposed".to_owned(),
                });
            }
            if state.ingress.is_some() || state.manager.is_some() {
                return Err(BackendError::BackendAssembly {
                    detail: "Apple backend event ingress may only be bound once while inert"
                        .to_owned(),
                });
            }
            state.ingress = Some(ingress);
            Ok(())
        })
    }

    fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
        match command {
            BleCommand::Initialize(command) => self.controller.initialize(command),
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
            require_owner(state)?;
            Ok(cancel_operation(state, request.target_command_id, events))
        })
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.dispose_inner()
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        self.shared
            .act(|state, _events| state.active_resource_counts())
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "recovery_rf_tests.rs"]
mod recovery_rf_tests;

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod recovery_tests;
