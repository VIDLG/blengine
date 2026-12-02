//! The canonical [`blehub::BleBackend`] implementation for Apple platforms.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use blehub::{
    AdoptPlatformCommand, AssociateCompanionDeviceCommand, BLEHUB_CONTRACT_VERSION,
    BackendCapabilities, BackendEventIngressHandle, BleBackend, BleEvent, BleHubError,
    CancelOperationRequest, CancelOutcome, CharacteristicProperties, CommandDispatchError,
    ConnectCommand, ConnectionId, ConnectionState, ConnectionStateResult, CreateBondCommand,
    DeviceQueryKind, DeviceRecord, DisconnectCommand, DiscoverGattCommand, GattCharacteristicId,
    GattDescriptorId, GattSessionId, InitializeCommand, MtuCommand, MtuInfo, NotificationAction,
    NotificationMode, Platform, QueryDevicesCommand, ReadCharacteristicCommand,
    ReadDescriptorCommand, ReadRssiCommand, RefreshGattCacheCommand, RemoveBondCommand,
    SetAdapterEnabledCommand, SetConnectionPriorityCommand, SetNotificationsCommand,
    StartScanCommand, StopScanCommand, WriteCharacteristicCommand, WriteDescriptorCommand,
    WriteType,
};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::runtime::ProtocolObject;
use objc2_core_bluetooth::{
    CBCentralManager, CBCentralManagerOptionRestoreIdentifierKey,
    CBCentralManagerOptionShowPowerAlertKey, CBCentralManagerScanOptionAllowDuplicatesKey,
    CBCharacteristic, CBCharacteristicWriteType, CBDescriptor, CBManager, CBUUID,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};

use crate::lease::AppleBackendLease;
use crate::mapper;
use crate::model::{
    Connection, ConnectionPhase, DEFAULT_IO_TIMEOUT, IoOperation, ScanSession, State, Subscription,
    WatchdogKind, select_notification_mode,
};
use crate::native::{NativeQueue, NativeRetained, serial_queue};
use crate::shared::{Delegate, Shared, command_completed, drive_io, identifier_of};
use blehub_backend::timer::TimerService;
use blehub_backend::{invalid_state, not_supported};

/// The Rust CoreBluetooth backend.
///
/// One instance owns the process's CoreBluetooth controller lease; a second `new` fails with
/// [`BleHubError::ResourceBusy`] instead of competing for the same controller.
pub struct AppleBackend {
    shared: Arc<Shared>,
    delegate: NativeRetained<Delegate>,
    queue: NativeQueue,
    lease: Mutex<Option<AppleBackendLease>>,
    timers: TimerService,
    /// The iOS restore identity, when this process may request state restoration.
    restore_identifier: Option<String>,
}

impl AppleBackend {
    pub fn new() -> Result<Self, BleHubError> {
        Self::with_io_timeout(DEFAULT_IO_TIMEOUT)
    }

    /// Builds the backend with an explicit GATT/discovery watchdog.
    pub fn with_io_timeout(io_timeout: Duration) -> Result<Self, BleHubError> {
        if io_timeout.is_zero() {
            return Err(BleHubError::InvalidConfiguration {
                field: "io_timeout".to_owned(),
                detail: "the GATT watchdog must be positive".to_owned(),
            });
        }
        let lease = AppleBackendLease::acquire().ok_or_else(|| BleHubError::ResourceBusy {
            detail: "another Apple backend owns the process CoreBluetooth controller lease"
                .to_owned(),
        })?;
        let shared = Arc::new(crate::shared::shared(io_timeout));
        let timers = TimerService::start({
            let shared = shared.clone();
            move |connection, token| crate::shared::expire(&shared, connection, token)
        })
        .map_err(|error| BleHubError::BackendAssembly {
            detail: format!("cannot start the Apple watchdog thread: {error}"),
        })?;
        {
            let handle = timers.handle();
            shared.act(|state, _events| state.timers = Some(handle));
        }
        let delegate = Delegate::new(shared.clone());
        Ok(Self {
            shared,
            delegate: NativeRetained(delegate),
            queue: serial_queue("dev.blengine.blehub.apple"),
            lease: Mutex::new(Some(lease)),
            timers,
            // iOS only, and only when this app declared `bluetooth-central`: see `restore`.
            restore_identifier: crate::restore::identifier(),
        })
    }

    fn dispose_inner(&self) -> Result<(), BleHubError> {
        let (manager, connections, peripherals) = self.shared.act(|state, _events| {
            if state.disposed {
                return (None, Vec::new(), Vec::new());
            }
            state.disposed = true;
            // Release the backend's sole long-lived ingress root before returning, and disconnect
            // the timer channel so its thread can stop.
            state.ingress = None;
            state.scan = None;
            state.discovery = None;
            state.timers = None;
            let manager = state.manager.take();
            let connections = state.remove_all_connections();
            let peripherals = state.take_peripherals();
            (manager, connections, peripherals)
        });
        self.timers.shutdown();

        if let Some(manager) = &manager {
            let manager = manager.as_ref();
            unsafe { manager.stopScan() };
            for connection in &connections {
                if let Some(peripheral) = peripherals
                    .iter()
                    .find(|entry| entry.id == connection.peripheral_id)
                {
                    unsafe {
                        peripheral.native.as_ref().setDelegate(None);
                        manager.cancelPeripheralConnection(peripheral.native.as_ref());
                    }
                }
            }
            unsafe { manager.setDelegate(None) };
        }
        for peripheral in &peripherals {
            unsafe { peripheral.native.as_ref().setDelegate(None) };
        }
        if let Ok(mut lease) = self.lease.lock()
            && let Some(mut lease) = lease.take()
        {
            lease.release();
        }
        Ok(())
    }
}

impl Drop for AppleBackend {
    fn drop(&mut self) {
        let _ = self.dispose_inner();
    }
}

fn require_ready(state: &State) -> Result<(), CommandDispatchError> {
    if state.disposed {
        return Err(CommandDispatchError::Closed);
    }
    if state.manager.is_none() {
        return Err(invalid_state("the Apple backend is not initialized"));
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

fn unavailable() -> CommandDispatchError {
    CommandDispatchError::BackendUnavailable {
        detail: "Apple CoreBluetooth manager is unavailable".to_owned(),
        platform_details: None,
    }
}

fn not_found(detail: &str) -> blehub::BleEventError {
    mapper::event_error(blehub::BleErrorCategory::NotFound, None, detail)
}

fn manager_options(
    restore_identifier: Option<&str>,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let show_power_key = unsafe { CBCentralManagerOptionShowPowerAlertKey };
    let show_power: Retained<AnyObject> =
        unsafe { Retained::cast_unchecked(NSNumber::new_bool(false)) };
    let Some(identifier) = restore_identifier else {
        return NSDictionary::from_retained_objects(&[show_power_key], &[show_power]);
    };
    // The option is what makes iOS hand a preserved central back after relaunching the app; the
    // delegate already keeps those peers native without claiming them (see `restore`).
    let restore_key = unsafe { CBCentralManagerOptionRestoreIdentifierKey };
    let restore: Retained<AnyObject> =
        unsafe { Retained::cast_unchecked(NSString::from_str(identifier)) };
    NSDictionary::from_retained_objects(&[show_power_key, restore_key], &[show_power, restore])
}

/// One resolved characteristic plus the native object the queued operation needs.
struct CharacteristicTarget {
    characteristic: NativeRetained<CBCharacteristic>,
    properties: CharacteristicProperties,
}

fn resolve_characteristic(
    state: &mut State,
    connection_id: ConnectionId,
    gatt_session: GattSessionId,
    characteristic_id: GattCharacteristicId,
    operation: &str,
) -> Result<CharacteristicTarget, CommandDispatchError> {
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
    Ok(CharacteristicTarget {
        characteristic,
        properties,
    })
}

struct DescriptorTarget {
    descriptor: NativeRetained<CBDescriptor>,
    uuid: blehub::BluetoothUuid,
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
    connection.queue.push_back(operation);
    Ok(())
}

impl BleBackend for AppleBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BleHubError> {
        Ok(BackendCapabilities {
            platform: Platform::Apple,
            contract_version: BLEHUB_CONTRACT_VERSION,
            supports_duplicate_scan_results: true,
            supports_connectable_flag: true,
            supports_read_rssi: true,
            supports_required_notification: true,
            supports_required_indication: true,
            reports_actual_notification_mode: true,
        })
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BleHubError> {
        self.shared.act(|state, _events| {
            if state.disposed {
                return Err(BleHubError::BackendAssembly {
                    detail: "the Apple backend is already disposed".to_owned(),
                });
            }
            if state.ingress.is_some() || state.manager.is_some() {
                return Err(BleHubError::BackendAssembly {
                    detail: "Apple backend event ingress may only be bound once while inert"
                        .to_owned(),
                });
            }
            state.ingress = Some(ingress);
            Ok(())
        })
    }

    fn initialize(&self, command: InitializeCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            if state.disposed {
                return Err(CommandDispatchError::Closed);
            }
            if state.ingress.is_none() {
                return Err(invalid_state(
                    "the Apple backend event ingress is not bound",
                ));
            }
            if state.manager.is_some() || state.init_command.is_some() {
                return Err(invalid_state("the Apple backend is already initialized"));
            }
            state.init_command = Some(command.command_id);
            Ok(())
        })?;

        let options = manager_options(self.restore_identifier.as_deref());
        let manager = unsafe {
            CBCentralManager::initWithDelegate_queue_options(
                CBCentralManager::alloc(),
                Some(ProtocolObject::from_ref(&*self.delegate.0)),
                Some(&*self.queue.0),
                Some(&*options),
            )
        };
        let inserted = self.shared.act(|state, _events| {
            if state.disposed {
                false
            } else {
                state.manager = Some(NativeRetained(manager));
                true
            }
        });
        if !inserted {
            return Err(CommandDispatchError::Closed);
        }
        Ok(())
    }

    fn set_adapter_enabled(
        &self,
        _command: SetAdapterEnabledCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            Err(not_supported(
                "CoreBluetooth cannot change the radio power state",
            ))
        })
    }

    fn query_devices(&self, command: QueryDevicesCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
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
            let authorization = unsafe { CBManager::authorization_class() };
            let adapter = unsafe { manager.as_ref().state() };
            if let Some(error) = mapper::availability_error(adapter, authorization, "scan") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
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
            for peripheral in &*peripherals {
                let identifier = identifier_of(&peripheral);
                let Some(id) = state.retain_peripheral(&identifier, &peripheral) else {
                    continue;
                };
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
            Ok(())
        })
    }

    fn adopt_platform(&self, command: AdoptPlatformCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let manager = manager(state)?;
            let authorization = unsafe { CBManager::authorization_class() };
            let adapter = unsafe { manager.as_ref().state() };
            if let Some(error) = mapper::availability_error(adapter, authorization, "scan") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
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
                return Ok(());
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
                return Ok(());
            };
            let identifier = identifier_of(&peripheral);
            let Some(id) = state.retain_peripheral(&identifier, &peripheral) else {
                events.push(command_completed(
                    command.command_id,
                    Some(mapper::internal_error(
                        "Apple peripheral id space is exhausted",
                    )),
                ));
                return Ok(());
            };
            events.push(BleEvent::PlatformPeerAdopted {
                command_id: command.command_id,
                peripheral_id: id,
            });
            events.push(command_completed(command.command_id, None));
            Ok(())
        })
    }

    fn associate_companion_device(
        &self,
        _command: AssociateCompanionDeviceCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            Err(not_supported(
                "companion-device association is an Android platform feature; CoreBluetooth exposes no equivalent",
            ))
        })
    }

    fn start_scan(&self, command: StartScanCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            if command.options.android.is_some() {
                return Err(not_supported("CoreBluetooth has no Android scan tuning"));
            }
            let manager = manager(state)?;
            let authorization = unsafe { CBManager::authorization_class() };
            let adapter = unsafe { manager.as_ref().state() };
            if let Some(error) = mapper::availability_error(adapter, authorization, "scan") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
            }
            if state.scan.is_some() {
                return Err(invalid_state("an Apple scan is already active"));
            }
            state.scan = Some(ScanSession {
                id: command.scan_session_id,
                options: command.options.clone(),
            });
            let uuids: Vec<Retained<CBUUID>> = command
                .options
                .service_uuids
                .iter()
                .map(mapper::cb_uuid)
                .collect();
            let services = (!uuids.is_empty()).then(|| NSArray::from_retained_slice(&uuids));
            let key = unsafe { CBCentralManagerScanOptionAllowDuplicatesKey };
            let value: Retained<AnyObject> = unsafe {
                Retained::cast_unchecked(NSNumber::new_bool(command.options.allow_duplicates))
            };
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
            require_ready(state)?;
            let manager = manager(state)?;
            match state.scan.as_ref() {
                None if state.last_stopped_scan == Some(command.scan_session_id) => {
                    events.push(command_completed(command.command_id, None));
                    return Ok(());
                }
                None => {
                    return Err(invalid_state(
                        "the requested Apple scan session is not active",
                    ));
                }
                Some(scan) if scan.id != command.scan_session_id => {
                    return Err(invalid_state(
                        "the requested Apple scan session is not active",
                    ));
                }
                Some(_) => {}
            }
            state.scan = None;
            state.last_stopped_scan = Some(command.scan_session_id);
            unsafe { manager.as_ref().stopScan() };
            events.push(BleEvent::ScanStopped {
                scan_id: command.scan_session_id,
                result: blehub::ScanStopResult::Ok {
                    reason: blehub::ScanStopReason::Requested {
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
            let authorization = unsafe { CBManager::authorization_class() };
            let adapter = unsafe { manager.as_ref().state() };
            if let Some(error) = mapper::availability_error(adapter, authorization, "connection") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
            }
            if state.connection_by_identifier.contains_key(&identifier) {
                return Err(invalid_state(
                    "the peripheral already has an active connection lifecycle",
                ));
            }
            if state.connections.contains_key(&command.connection_id.value) {
                return Err(CommandDispatchError::InvalidRequest {
                    detail: "the connection ID is already in use by this Apple backend".to_owned(),
                });
            }
            state.connections.insert(
                command.connection_id.value,
                Connection::new(
                    command.connection_id,
                    command.peripheral_id,
                    identifier.clone(),
                    command.command_id,
                ),
            );
            state
                .connection_by_identifier
                .insert(identifier, command.connection_id);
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
            let (pending_connect, peripheral_id) = {
                let connection = state
                    .connection(command.connection_id)
                    .ok_or_else(|| invalid_state("connection lifecycle is not active"))?;
                let pending_connect = match connection.phase {
                    ConnectionPhase::Connecting => true,
                    ConnectionPhase::Connected => false,
                    ConnectionPhase::Disconnecting { .. } | ConnectionPhase::Retiring => {
                        return Err(invalid_state("connection lifecycle is not active"));
                    }
                };
                (pending_connect, connection.peripheral_id)
            };
            let retirement = mapper::connection_error(
                None,
                "the connection was retired during CoreBluetooth GATT activity",
            );
            if let Some(connection) = state.connection_mut(command.connection_id) {
                connection.phase = ConnectionPhase::Disconnecting {
                    command: command.command_id,
                    pending_connect,
                };
                crate::model::retire_io(connection, &retirement, &retirement, events);
                connection.subscriptions.clear();
            }
            if let Some(discovery) = state
                .discovery
                .take()
                .filter(|discovery| discovery.connection == command.connection_id)
            {
                events.push(command_completed(
                    discovery.command,
                    Some(retirement.clone()),
                ));
            }
            let peripheral = state
                .peripheral_owned(peripheral_id)
                .ok_or_else(unavailable)?;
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
            let peripheral_id = {
                let connection = state
                    .connected_connection_mut(command.connection_id)
                    .ok_or_else(|| invalid_state("connection lifecycle is not connected"))?;
                if connection.has_pending_io() {
                    return Err(invalid_state(
                        "Apple GATT discovery cannot replace a database while I/O is pending",
                    ));
                }
                connection.gatt_session = Some(command.gatt_session_id);
                connection.peripheral_id
            };
            if state
                .discovery
                .as_ref()
                .is_some_and(|discovery| discovery.connection == command.connection_id)
            {
                return Err(invalid_state("an Apple GATT discovery is already active"));
            }
            let peripheral = state
                .peripheral_owned(peripheral_id)
                .ok_or_else(unavailable)?;
            let authorization = unsafe { CBManager::authorization_class() };
            let adapter = unsafe { manager.as_ref().state() };
            if let Some(error) = mapper::availability_error(adapter, authorization, "connection") {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
            }
            state.discovery = Some(crate::model::Discovery {
                connection: command.connection_id,
                gatt_session: command.gatt_session_id,
                command: command.command_id,
                services: Vec::new(),
                stage: crate::model::DiscoveryStage::Services,
                characteristic_count: 0,
                descriptor_count: 0,
            });
            state.arm_watchdog(command.connection_id, WatchdogKind::Discovery);
            unsafe {
                peripheral
                    .as_ref()
                    .setDelegate(Some(ProtocolObject::from_ref(&*self.delegate.0)));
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
            let target = resolve_characteristic(
                state,
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "read characteristic",
            )?;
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
            let target = resolve_characteristic(
                state,
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "write characteristic",
            )?;
            match command.write_type {
                WriteType::WithResponse if !target.properties.writable_with_response => {
                    return Err(CommandDispatchError::InvalidRequest {
                        detail: "characteristic does not advertise the Write property".to_owned(),
                    });
                }
                WriteType::WithoutResponse if !target.properties.writable_without_response => {
                    return Err(CommandDispatchError::InvalidRequest {
                        detail:
                            "characteristic does not advertise the WriteWithoutResponse property"
                                .to_owned(),
                    });
                }
                _ => {}
            }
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
            if crate::shared::is_client_configuration(&target.uuid) {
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
            let target = resolve_characteristic(
                state,
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                "set notifications",
            )?;
            let (enable, mode) = match command.action {
                NotificationAction::Enable { mode: requested } => {
                    match select_notification_mode(requested, target.properties) {
                        Ok(mode) => (true, Some(mode)),
                        Err(detail) => return Err(not_supported(detail)),
                    }
                }
                NotificationAction::Disable => (false, None),
            };
            let is_notifying = unsafe { target.characteristic.as_ref().isNotifying() };
            if enable
                && mode.is_some()
                && is_notifying
                && state
                    .connection(command.connection_id)
                    .and_then(|connection| connection.subscriptions.get(&command.characteristic_id))
                    .is_some_and(|subscription| Some(subscription.mode) == mode)
            {
                let mode = mode.unwrap_or(NotificationMode::Notification);
                if let Some(connection) = state.connection_mut(command.connection_id) {
                    connection.subscriptions.insert(
                        command.characteristic_id,
                        Subscription {
                            id: command.subscription_id,
                            mode,
                        },
                    );
                }
                events.push(BleEvent::NotificationStateChanged {
                    command_id: command.command_id,
                    connection_id: command.connection_id,
                    gatt_session_id: command.gatt_session_id,
                    subscription_id: command.subscription_id,
                    characteristic_id: command.characteristic_id,
                    state: blehub::NotificationState::Enabled {
                        actual_mode: Some(mode),
                    },
                });
                events.push(command_completed(command.command_id, None));
                return Ok(());
            }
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

    fn set_connection_priority(
        &self,
        command: SetConnectionPriorityCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            if state.connection(command.connection_id).is_none() {
                return Err(invalid_state("connection lifecycle is not connected"));
            }
            Err(not_supported(
                "CoreBluetooth does not expose connection priority",
            ))
        })
    }

    fn create_bond(&self, command: CreateBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            if state.connection(command.connection_id).is_none() {
                return Err(invalid_state("connection lifecycle is not connected"));
            }
            Err(not_supported(
                "CoreBluetooth does not expose bonding initiation",
            ))
        })
    }

    fn remove_bond(&self, command: RemoveBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            if state.connection(command.connection_id).is_none() {
                return Err(invalid_state("connection lifecycle is not connected"));
            }
            Err(not_supported("CoreBluetooth does not expose bond removal"))
        })
    }

    fn refresh_gatt_cache(
        &self,
        command: RefreshGattCacheCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            if state.connection(command.connection_id).is_none() {
                return Err(invalid_state("connection lifecycle is not connected"));
            }
            Err(not_supported(
                "CoreBluetooth has no GATT-cache invalidation API",
            ))
        })
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let target = request.target_command_id;
            if let Some(discovery) = &state.discovery
                && discovery.command == target
            {
                return Ok(CancelOutcome::NotCancellable);
            }
            // An active native request or a pending connect is already at the controller; its
            // callback is the only terminal CoreBluetooth offers.
            for connection in state.connections.values() {
                if connection
                    .active
                    .as_ref()
                    .is_some_and(|operation| operation.command() == target)
                    || connection.connect_command == target
                {
                    return Ok(CancelOutcome::NotCancellable);
                }
            }
            let withdrawal = state.connections.values().find_map(|connection| {
                connection
                    .queue
                    .iter()
                    .position(|operation| operation.command() == target)
                    .map(|index| (connection.id, index))
            });
            let Some((connection_id, index)) = withdrawal else {
                return Ok(CancelOutcome::NotInFlight);
            };
            let mut release_capacity_watchdog = false;
            if let Some(connection) = state.connection_mut(connection_id) {
                release_capacity_watchdog = connection.waiting_for_capacity && index == 0;
                connection.queue.remove(index);
                if release_capacity_watchdog {
                    connection.waiting_for_capacity = false;
                }
            }
            if release_capacity_watchdog {
                state.cancel_watchdog(connection_id);
            }
            events.push(command_completed(
                target,
                Some(mapper::cancelled_error(
                    "the Apple GATT operation was withdrawn before native dispatch",
                )),
            ));
            drive_io(state, connection_id, events);
            Ok(CancelOutcome::Requested)
        })
    }

    fn dispose(&self) -> Result<(), BleHubError> {
        self.dispose_inner()
    }
}
