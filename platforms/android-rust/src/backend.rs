//! The canonical [`blehub::BleBackend`] implementation for Android.

use std::sync::Arc;
use std::time::Duration;

use blehub::{
    AdapterState, AdoptPlatformCommand, AssociateCompanionDeviceCommand, BackendCapabilities,
    BackendEventIngressHandle, BleBackend, BleErrorCategory, BleEvent, BleHubError, BondState,
    CancelOperationRequest, CancelOutcome, CommandDispatchError, CommandId, ConnectCommand,
    ConnectionId, CreateBondCommand, DeviceQueryKind, DeviceRecord, DisconnectCommand,
    DiscoverGattCommand, InitializeCommand, MtuCommand, NotificationAction, NotificationMode,
    Platform, QueryDevicesCommand, ReadCharacteristicCommand, ReadDescriptorCommand,
    ReadRssiCommand, RefreshGattCacheCommand, RemoveBondCommand, SetAdapterEnabledCommand,
    SetConnectionPriorityCommand, SetNotificationsCommand, StartScanCommand, StopScanCommand,
    WriteCharacteristicCommand, WriteDescriptorCommand,
};

use crate::gatt::{self, Io, Link, LinkPhase};
use crate::jni_bridge::{self, BridgeError};
use crate::mapper;
use crate::model::{BondRequestKind, PendingBond, ScanSession, Shared, State, event_error};
use blehub_backend::notifications::is_client_configuration;
use blehub_backend::timer::TimerService;
use blehub_backend::{command_completed, invalid_state, not_supported};

/// The default GATT/discovery watchdog, shared with the Apple backend so expiry means one thing.
const DEFAULT_IO_TIMEOUT: Duration = blehub_backend::DEFAULT_IO_TIMEOUT;

/// The Rust Android backend: one per process, over the app's own `Context`.
///
/// Construction requires the seam to be initialized (`Java BleHubSeam.initialize(context)`) —
/// the app owns the context, this backend only borrows it. A second construction fails with
/// [`BleHubError::ResourceBusy`] rather than competing for the one radio scanner.
pub struct AndroidBackend {
    shared: Arc<Shared>,
    timers: TimerService,
}

impl AndroidBackend {
    pub fn new() -> Result<Self, BleHubError> {
        let shared = Arc::new(Shared::new(State::default()));
        jni_bridge::register_backend(Arc::downgrade(&shared)).map_err(|()| {
            BleHubError::ResourceBusy {
                detail: "another Android backend already owns this process's scan seam".to_owned(),
            }
        })?;
        // Fail at assembly, not at the first scan: without a context nothing can be asked of the
        // framework, and a backend that exists but cannot answer would look initialized.
        let snapshot = jni_bridge::adapter_snapshot().map_err(BridgeError::into_hub_error)?;
        shared.act(|state, _events| state.adapter = Some(snapshot));
        let timers = TimerService::start({
            let shared = shared.clone();
            move |connection, token| crate::model::expire(&shared, connection, token)
        })
        .map_err(|error| BleHubError::BackendAssembly {
            detail: format!("cannot start the Android watchdog thread: {error}"),
        })?;
        {
            let handle = timers.handle();
            shared.act(|state, _events| {
                state.timers = Some(handle);
                state.io_timeout = DEFAULT_IO_TIMEOUT;
            });
        }
        Ok(Self { shared, timers })
    }
}

impl BleBackend for AndroidBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BleHubError> {
        let mut capabilities = BackendCapabilities::new(Platform::Android);
        // The scanner reports duplicates when asked, and `ScanResult.isConnectable` is the
        // platform's own answer on API 26+. Both are facts about this backend, not about the
        // operations that are still unimplemented.
        capabilities.supports_duplicate_scan_results = true;
        capabilities.supports_connectable_flag = true;
        Ok(capabilities)
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BleHubError> {
        self.shared.act(|state, _events| {
            state.ingress = Some(ingress);
        });
        Ok(())
    }

    fn initialize(&self, command: InitializeCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            if state.disposed {
                return Err(CommandDispatchError::Closed);
            }
            if state.ingress.is_none() {
                return Err(invalid_state(
                    "the Android backend event ingress is not bound",
                ));
            }
            match jni_bridge::adapter_snapshot() {
                Ok(snapshot) => {
                    state.adapter = Some(snapshot.clone());
                    events.push(BleEvent::AdapterSnapshotChanged {
                        command_id: Some(command.command_id),
                        snapshot,
                    });
                    events.push(command_completed(command.command_id, None));
                    Ok(())
                }
                Err(error) => Err(CommandDispatchError::BackendUnavailable {
                    detail: error.into_event_error().message,
                    platform_details: None,
                }),
            }
        })
    }

    fn set_adapter_enabled(
        &self,
        _command: SetAdapterEnabledCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            Err(not_supported(
                "an app cannot change Android's BluetoothAdapter power state",
            ))
        })
    }

    fn query_devices(&self, command: QueryDevicesCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            if command.kind == DeviceQueryKind::Companion {
                return Err(not_supported(
                    "this backend does not implement companion-device associations yet",
                ));
            }
            // One crossing for the whole table: `connected` and `bonded` are per-record facts,
            // and a key the caller adopts must be the same one both queries report.
            let records = match jni_bridge::device_records() {
                Ok(records) => records,
                Err(error) => {
                    events.push(command_completed(
                        command.command_id,
                        Some(error.into_event_error()),
                    ));
                    return Ok(());
                }
            };
            let wanted = |entry: &mapper::DeviceEntry| match command.kind {
                DeviceQueryKind::Connected => entry.connected,
                DeviceQueryKind::Bonded => entry.bonded,
                DeviceQueryKind::Companion => false,
            };
            let mut devices = Vec::new();
            for entry in records.into_iter().filter(wanted) {
                let Some(id) = state.peripheral_id(&entry.address) else {
                    events.push(command_completed(
                        command.command_id,
                        Some(event_error(
                            BleErrorCategory::Internal,
                            "the Android identity space is exhausted",
                        )),
                    ));
                    return Ok(());
                };
                devices.push(DeviceRecord {
                    // The key is this backend's own id, so it equals `peripheral.key()` for the same
                    // peer; the address stays a `platform_id` hint.
                    key: id.value.to_string(),
                    platform_id: Some(entry.address),
                    local_name: entry.local_name,
                    connected: entry.connected,
                    bonded: entry.bonded,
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
            let address = command.platform_id.clone();
            // An identity this backend already handed out is known without asking; otherwise the
            // platform must already hold it (a connected or bonded peer). `getRemoteDevice` only
            // validates the format, so it is not an answer to this question.
            let known = state.known_peripheral(&address).is_some()
                || jni_bridge::knows_address(&address).unwrap_or(false);
            if !known {
                events.push(command_completed(
                    command.command_id,
                    Some(event_error(
                        BleErrorCategory::NotFound,
                        "Android does not know this platform identity",
                    )),
                ));
                return Ok(());
            }
            let Some(id) = state.peripheral_id(&address) else {
                events.push(command_completed(
                    command.command_id,
                    Some(event_error(
                        BleErrorCategory::Internal,
                        "the Android identity space is exhausted",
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
            Err(pending("companion-device association"))
        })
    }

    fn start_scan(&self, command: StartScanCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            if let Some(adapter) = state.adapter.as_ref() {
                if adapter.scan_authorization != blehub::AuthorizationState::Authorized {
                    events.push(command_completed(
                        command.command_id,
                        Some(event_error(
                            BleErrorCategory::Permission,
                            "the scan permission is not granted to this app",
                        )),
                    ));
                    return Ok(());
                }
                if adapter.state != AdapterState::PoweredOn {
                    events.push(command_completed(
                        command.command_id,
                        Some(event_error(
                            BleErrorCategory::AdapterUnavailable,
                            "the Bluetooth adapter is not powered on",
                        )),
                    ));
                    return Ok(());
                }
            }
            if state.scan.is_some() {
                return Err(invalid_state("an Android scan is already active"));
            }
            let options = &command.options;
            let services: Vec<String> = options
                .service_uuids
                .iter()
                .map(|uuid| uuid.value.clone())
                .collect();
            // Scanner tuning changes how the scanner behaves, never what counts as a match: the
            // predicates stay in Rust, so a platform that ignores a hint reports the same peers,
            // only later.
            let android = options.android;
            let scan_mode = android
                .and_then(|options| options.scan_mode)
                .map(mapper::scan_mode)
                .unwrap_or(-1);
            let phy = android
                .and_then(|options| options.phy)
                .map(mapper::scan_phy)
                .unwrap_or(-1);
            let report_delay_ms = android
                .and_then(|options| options.report_delay_ms)
                .and_then(|delay| i32::try_from(delay).ok())
                .unwrap_or(0);
            let legacy = android
                .and_then(|options| options.legacy)
                .map(|legacy| if legacy { 1 } else { 0 })
                .unwrap_or(-1);
            if let Err(error) =
                jni_bridge::start_scan(&services, scan_mode, phy, report_delay_ms, legacy)
            {
                events.push(command_completed(
                    command.command_id,
                    Some(error.into_event_error()),
                ));
                return Ok(());
            }
            state.scan = Some(ScanSession::new(
                command.scan_session_id,
                command.options.clone(),
            ));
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
            match state.scan.as_ref() {
                None if state.last_stopped_scan == Some(command.scan_session_id) => {
                    events.push(command_completed(command.command_id, None));
                    return Ok(());
                }
                None => {
                    return Err(invalid_state(
                        "the requested Android scan session is not active",
                    ));
                }
                Some(scan) if scan.id != command.scan_session_id => {
                    return Err(invalid_state(
                        "the requested Android scan session is not active",
                    ));
                }
                Some(_) => {}
            }
            state.scan = None;
            state.last_stopped_scan = Some(command.scan_session_id);
            match jni_bridge::stop_scan() {
                Ok(()) => {
                    events.push(BleEvent::ScanStopped {
                        scan_id: command.scan_session_id,
                        result: blehub::ScanStopResult::Ok {
                            reason: blehub::ScanStopReason::Requested {
                                command_id: command.command_id,
                            },
                        },
                    });
                    events.push(command_completed(command.command_id, None));
                }
                Err(error) => {
                    let error = error.into_event_error();
                    events.push(BleEvent::ScanStopped {
                        scan_id: command.scan_session_id,
                        result: blehub::ScanStopResult::Err {
                            error: error.clone(),
                        },
                    });
                    events.push(command_completed(command.command_id, Some(error)));
                }
            }
            Ok(())
        })
    }

    fn connect(&self, command: ConnectCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let Some(address) = state.address_of(command.peripheral_id).map(str::to_owned) else {
                return Err(CommandDispatchError::InvalidRequest {
                    detail: "the peripheral ID was not discovered by this Android backend"
                        .to_owned(),
                });
            };
            if let Some(adapter) = state.adapter.as_ref()
                && adapter.connection_authorization != blehub::AuthorizationState::Authorized
            {
                let error = event_error(
                    BleErrorCategory::Permission,
                    "the connect permission is not granted to this app",
                );
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command.command_id),
                    connection_id: command.connection_id,
                    result: blehub::ConnectionStateResult::Err {
                        error: error.clone(),
                    },
                });
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
            }
            if state.links.contains_key(&command.connection_id.value) {
                return Err(invalid_state("the Android connection id is already in use"));
            }
            // The link exists before the framework is asked to connect: the callback can arrive on
            // any thread and must find the phase it belongs to.
            state.links.insert(
                command.connection_id.value,
                Link::new(command.command_id, address.clone()),
            );
            match jni_bridge::connect_gatt(
                &address,
                command.connection_id.value,
                command.auto_connect,
            ) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let error = error.into_event_error();
                    if let Some(mut link) = state.links.remove(&command.connection_id.value) {
                        gatt::retire_io(&mut link, &error, &error, events);
                    }
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: Some(command.command_id),
                        connection_id: command.connection_id,
                        result: blehub::ConnectionStateResult::Err {
                            error: error.clone(),
                        },
                    });
                    events.push(command_completed(command.command_id, Some(error)));
                    Ok(())
                }
            }
        })
    }

    fn disconnect(&self, command: DisconnectCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let retirement = event_error(
                BleErrorCategory::Connection,
                "the connection was retired during Android GATT activity",
            );
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase == LinkPhase::Disconnecting {
                return Err(invalid_state("the Android link is already disconnecting"));
            }
            link.phase = LinkPhase::Disconnecting;
            link.disconnect_command = Some(command.command_id);
            // Nothing the link owns survives its end: an operation cannot outlive its link, and
            // the framework's late answer for one has nothing left to complete.
            gatt::retire_io(link, &retirement, &retirement, events);
            let _ = state.arm_watchdog(command.connection_id.value);
            // The client stays registered on purpose: only the framework's own
            // `STATE_DISCONNECTED` may publish this link's terminal. Releasing it here would
            // unregister the client before the callback and the link would look alive until its
            // watchdog expired, turning a requested disconnect into a timeout.
            match jni_bridge::disconnect_gatt(command.connection_id.value) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let error = error.into_event_error();
                    if let Some(mut link) = state.links.remove(&command.connection_id.value) {
                        gatt::retire_io(&mut link, &error, &error, events);
                    }
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: Some(command.command_id),
                        connection_id: command.connection_id,
                        result: blehub::ConnectionStateResult::Err {
                            error: error.clone(),
                        },
                    });
                    events.push(command_completed(command.command_id, Some(error)));
                    Ok(())
                }
            }
        })
    }

    fn discover_gatt(&self, command: DiscoverGattCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase != LinkPhase::Connected {
                return Err(invalid_state("the Android link is not connected"));
            }
            if link.discovery.is_some() {
                return Err(invalid_state("a GATT discovery is pending on this link"));
            }
            link.gatt_session = Some(command.gatt_session_id);
            link.discovery = Some(command.command_id);
            let _ = state.arm_watchdog(command.connection_id.value);
            match jni_bridge::discover_services(command.connection_id.value) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let error = error.into_event_error();
                    if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                        link.discovery = None;
                    }
                    state.cancel_watchdog(command.connection_id.value);
                    events.push(command_completed(command.command_id, Some(error)));
                    Ok(())
                }
            }
        })
    }

    fn read_characteristic(
        &self,
        command: ReadCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let instance = resolve_instance(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                "read characteristic",
            )?;
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.queue.push_back(Io::Read {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    instance,
                });
            }
            gatt::drive_io(state, command.connection_id.value, events);
            Ok(())
        })
    }

    fn write_characteristic(
        &self,
        command: WriteCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let instance = resolve_instance(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                "write characteristic",
            )?;
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.queue.push_back(Io::Write {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    instance,
                    value: command.value.clone(),
                    without_response: matches!(
                        command.write_type,
                        blehub::WriteType::WithoutResponse
                    ),
                });
            }
            gatt::drive_io(state, command.connection_id.value, events);
            Ok(())
        })
    }

    fn read_descriptor(&self, command: ReadDescriptorCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let target = resolve_descriptor(state, &command, "read descriptor")?;
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.queue.push_back(Io::ReadDescriptor {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    descriptor: command.descriptor_id,
                    target,
                });
            }
            gatt::drive_io(state, command.connection_id.value, events);
            Ok(())
        })
    }

    fn write_descriptor(
        &self,
        command: WriteDescriptorCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let (target, uuid) = resolve_descriptor_with_uuid(state, &command, "write descriptor")?;
            if is_client_configuration(&uuid) {
                return Err(not_supported(
                    "Android configures a client characteristic configuration descriptor through a subscription; use set_notifications instead of a direct descriptor write",
                ));
            }
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.queue.push_back(Io::WriteDescriptor {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    descriptor: command.descriptor_id,
                    target,
                    value: command.value.clone(),
                });
            }
            gatt::drive_io(state, command.connection_id.value, events);
            Ok(())
        })
    }

    fn set_notifications(
        &self,
        command: SetNotificationsCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let link = state
                .links
                .get(&command.connection_id.value)
                .ok_or_else(|| {
                    invalid_state("the Android connection id does not name a live link")
                })?;
            if link.phase != LinkPhase::Connected {
                return Err(invalid_state("the Android link is not connected"));
            }
            if link.gatt_session != Some(command.gatt_session_id) {
                return Err(invalid_state(
                    "the GATT session is not the current one for set notifications",
                ));
            }
            let Some(topology) = link.topology.as_ref() else {
                return Err(invalid_state(
                    "GATT was not discovered for set notifications",
                ));
            };
            let Some(characteristic) = topology.characteristic(command.characteristic_id) else {
                return Err(invalid_state(
                    "the characteristic id is not part of this GATT session",
                ));
            };
            // A subscription is the client-characteristic-configuration write, so the peer must
            // have discovered one; without it there is nothing to acknowledge the subscription.
            let Some(index) = characteristic
                .descriptors
                .iter()
                .position(|descriptor| is_client_configuration(&descriptor.uuid))
            else {
                return Err(not_supported(
                    "the characteristic has no client characteristic configuration descriptor",
                ));
            };
            let target = gatt::DescriptorTarget {
                characteristic_instance: characteristic.instance,
                descriptor_index: i32::try_from(index).unwrap_or(0),
            };
            let properties = characteristic.properties;
            let (mode, value) = match command.action {
                NotificationAction::Disable => (None, vec![0x00, 0x00]),
                NotificationAction::Enable { mode: requested } => {
                    let mode = gatt::select_notification_mode(requested, properties)
                        .map_err(not_supported)?;
                    let value = match mode {
                        NotificationMode::Notification => vec![0x01, 0x00],
                        NotificationMode::Indication => vec![0x02, 0x00],
                    };
                    (Some(mode), value)
                }
            };
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.queue.push_back(Io::Subscribe {
                    command: command.command_id,
                    subscription: command.subscription_id,
                    characteristic: command.characteristic_id,
                    target,
                    mode,
                    value,
                });
            }
            gatt::drive_io(state, command.connection_id.value, events);
            Ok(())
        })
    }

    fn read_rssi(&self, command: ReadRssiCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            require_connected(state, command.connection_id.value, "read rssi")?;
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.queue.push_back(Io::Rssi {
                    command: command.command_id,
                });
            }
            gatt::drive_io(state, command.connection_id.value, events);
            Ok(())
        })
    }

    fn mtu(&self, command: MtuCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            let mtu = {
                let link = state
                    .links
                    .get(&command.connection_id.value)
                    .ok_or_else(|| {
                        invalid_state("the Android connection id does not name a live link")
                    })?;
                if link.phase != LinkPhase::Connected {
                    return Err(invalid_state("the Android link is not connected"));
                }
                link.mtu
            };
            let Some(request) = command.request else {
                // A query never negotiates: it reports what the platform last said, and the ATT
                // payload ceiling that follows from it.
                let payload = mtu.saturating_sub(3);
                events.push(BleEvent::MtuRead {
                    command_id: command.command_id,
                    connection_id: command.connection_id,
                    info: blehub::MtuInfo {
                        mtu: Some(mtu),
                        maximum_write_with_response: Some(payload),
                        maximum_write_without_response: Some(payload),
                    },
                });
                events.push(command_completed(command.command_id, None));
                return Ok(());
            };
            if let Some(link) = state.links.get_mut(&command.connection_id.value) {
                link.queue.push_back(Io::Mtu {
                    command: command.command_id,
                    request,
                });
            }
            gatt::drive_io(state, command.connection_id.value, events);
            Ok(())
        })
    }

    fn set_connection_priority(
        &self,
        command: SetConnectionPriorityCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            require_connected(state, command.connection_id.value, "connection priority")?;
            // `BluetoothGatt.CONNECTION_PRIORITY_*`: 0 balanced, 1 high, 2 low power.
            let priority = match command.priority {
                blehub::ConnectionPriority::Balanced => 0,
                blehub::ConnectionPriority::High => 1,
                blehub::ConnectionPriority::LowPower => 2,
            };
            // Android has no callback for scheduling: the framework's boolean is the whole receipt,
            // and the effective mode is never reported back to the app.
            let terminal =
                jni_bridge::request_connection_priority(command.connection_id.value, priority)
                    .err()
                    .map(BridgeError::into_event_error);
            events.push(command_completed(command.command_id, terminal));
            Ok(())
        })
    }

    fn create_bond(&self, command: CreateBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            if command.pin.is_some() {
                return Err(not_supported(
                    "this backend does not implement programmatic PIN entry yet; the system pairing dialog stays in charge",
                ));
            }
            start_bond(state, events, command.connection_id, command.command_id, BondRequestKind::Create)
        })
    }

    fn remove_bond(&self, command: RemoveBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            start_bond(
                state,
                events,
                command.connection_id,
                command.command_id,
                BondRequestKind::Remove,
            )
        })
    }

    fn refresh_gatt_cache(
        &self,
        command: RefreshGattCacheCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            require_connected(state, command.connection_id.value, "GATT cache refresh")?;
            // `BluetoothGatt.refresh()` is a hidden API: a platform that refuses it is a typed
            // failure at the operation terminal, never a silent "refreshed".
            let terminal = jni_bridge::refresh_gatt(command.connection_id.value)
                .err()
                .map(BridgeError::into_event_error);
            events.push(command_completed(command.command_id, terminal));
            Ok(())
        })
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.shared.act(|state, events| {
            require_ready(state)?;
            Ok(gatt::cancel_queued(
                state,
                request.target_command_id,
                events,
            ))
        })
    }

    fn dispose(&self) -> Result<(), BleHubError> {
        // The state's sender clone must go *before* the join: while it is live the timer channel
        // stays connected, so the watchdog thread waits out its next deadline (up to an hour when
        // no link is armed) instead of observing the disconnect, and `shutdown` blocks the whole
        // disposal. The Apple backend clears it inside the same closure for this reason.
        let scanning = self.shared.act(|state, _events| {
            if state.disposed {
                return false;
            }
            state.disposed = true;
            state.ingress = None;
            state.timers = None;
            state.pending_bonds.clear();
            state.last_stopped_scan = state.scan.as_ref().map(|scan| scan.id);
            state.scan.take().is_some()
        });
        self.timers.shutdown();
        // The bond receiver is a platform resource too, so releasing it here is what makes "the
        // owner retired" true even when a pairing was still in flight.
        jni_bridge::unwatch_bonds();
        if scanning {
            // The seam's own stop is best-effort during teardown; a failure there is logged by the
            // seam and must not turn a completed disposal into an error.
            let _ = jni_bridge::stop_scan();
        }
        Ok(())
    }
}

/// The framework's instance id for one discovered characteristic.
///
/// The GATT session is checked first: attribute ids are only meaningful inside the session that
/// published them, so a stale id from an earlier discovery is refused instead of being sent to the
/// framework as a different attribute.
fn resolve_instance(
    state: &crate::model::State,
    connection: u64,
    gatt_session: blehub::GattSessionId,
    characteristic: blehub::GattCharacteristicId,
    operation: &str,
) -> Result<i32, CommandDispatchError> {
    let Some(link) = state.links.get(&connection) else {
        return Err(invalid_state(
            "the Android connection id does not name a live link",
        ));
    };
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state("the Android link is not connected"));
    }
    if link.gatt_session != Some(gatt_session) {
        return Err(invalid_state(&format!(
            "the GATT session is not the current one for {operation}"
        )));
    }
    let Some(topology) = link.topology.as_ref() else {
        return Err(invalid_state(&format!(
            "GATT was not discovered for {operation}"
        )));
    };
    let Some(node) = topology.characteristic(characteristic) else {
        return Err(invalid_state(&format!(
            "the characteristic was not discovered for {operation}"
        )));
    };
    Ok(node.instance)
}

/// The framework addressing for the descriptor a command named, resolved against the current
/// topology. Descriptors are addressed through their characteristic, so a stale topology cannot
/// silently reach a replacement attribute by bare index.
fn resolve_descriptor_target(
    state: &crate::model::State,
    connection: u64,
    gatt_session: blehub::GattSessionId,
    characteristic: blehub::GattCharacteristicId,
    descriptor: blehub::GattDescriptorId,
    operation: &str,
) -> Result<(gatt::DescriptorTarget, String), CommandDispatchError> {
    let Some(link) = state.links.get(&connection) else {
        return Err(invalid_state(
            "the Android connection id does not name a live link",
        ));
    };
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state("the Android link is not connected"));
    }
    if link.gatt_session != Some(gatt_session) {
        return Err(invalid_state(&format!(
            "the GATT session is not the current one for {operation}"
        )));
    }
    let Some(topology) = link.topology.as_ref() else {
        return Err(invalid_state(&format!(
            "GATT was not discovered for {operation}"
        )));
    };
    let Some((instance, index, node)) = topology.descriptor(characteristic, descriptor) else {
        return Err(invalid_state(&format!(
            "the descriptor was not discovered for {operation}"
        )));
    };
    Ok((
        gatt::DescriptorTarget {
            characteristic_instance: instance,
            descriptor_index: index,
        },
        node.uuid.clone(),
    ))
}

fn resolve_descriptor(
    state: &crate::model::State,
    command: &ReadDescriptorCommand,
    operation: &str,
) -> Result<gatt::DescriptorTarget, CommandDispatchError> {
    resolve_descriptor_target(
        state,
        command.connection_id.value,
        command.gatt_session_id,
        command.characteristic_id,
        command.descriptor_id,
        operation,
    )
    .map(|(target, _uuid)| target)
}

fn resolve_descriptor_with_uuid(
    state: &crate::model::State,
    command: &WriteDescriptorCommand,
    operation: &str,
) -> Result<(gatt::DescriptorTarget, String), CommandDispatchError> {
    resolve_descriptor_target(
        state,
        command.connection_id.value,
        command.gatt_session_id,
        command.characteristic_id,
        command.descriptor_id,
        operation,
    )
}

fn require_connected(
    state: &crate::model::State,
    connection: u64,
    operation: &str,
) -> Result<(), CommandDispatchError> {
    let Some(link) = state.links.get(&connection) else {
        return Err(invalid_state(
            "the Android connection id does not name a live link",
        ));
    };
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state(&format!(
            "the Android link is not connected for {operation}"
        )));
    }
    Ok(())
}

/// Starts one bond request and records it as pending, so the platform's own broadcast finishes it.
///
/// Two states answer immediately, because they are exactly what the caller asked for and the
/// platform would only echo them back: already bonded for a create, already unbonded for a remove.
fn start_bond(
    state: &mut crate::model::State,
    events: &mut Vec<BleEvent>,
    connection: ConnectionId,
    command: CommandId,
    kind: BondRequestKind,
) -> Result<(), CommandDispatchError> {
    let Some(link) = state.links.get(&connection.value) else {
        return Err(invalid_state(
            "the Android connection id does not name a live link",
        ));
    };
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state("the Android link is not connected"));
    }
    let address = link.address.clone();
    let current = jni_bridge::bond_state(&address).ok().flatten();
    let satisfied = match kind {
        BondRequestKind::Create => current == Some(BondState::Bonded),
        BondRequestKind::Remove => current == Some(BondState::None),
    };
    if satisfied {
        events.push(BleEvent::BondStateChanged {
            command_id: Some(command),
            connection_id: connection,
            state: current.unwrap_or(BondState::None),
        });
        events.push(command_completed(command, None));
        return Ok(());
    }
    if state.pending_bonds.contains_key(&address) {
        return Err(invalid_state(
            "a bond request is already pending for this Android peer",
        ));
    }
    // Watch before asking: the platform may broadcast the answer before the request returns.
    if let Err(error) = jni_bridge::watch_bonds() {
        events.push(command_completed(command, Some(error.into_event_error())));
        return Ok(());
    }
    state.pending_bonds.insert(
        address.clone(),
        PendingBond {
            command,
            connection: connection.value,
            kind,
        },
    );
    let started = match kind {
        BondRequestKind::Create => jni_bridge::create_bond(&address),
        BondRequestKind::Remove => jni_bridge::remove_bond(&address),
    };
    match started {
        Ok(()) => Ok(()),
        Err(error) => {
            state.pending_bonds.remove(&address);
            if state.pending_bonds.is_empty() {
                jni_bridge::unwatch_bonds();
            }
            events.push(command_completed(command, Some(error.into_event_error())));
            Ok(())
        }
    }
}

fn require_ready(state: &crate::model::State) -> Result<(), CommandDispatchError> {
    if state.disposed {
        return Err(CommandDispatchError::Closed);
    }
    if state.adapter.is_none() {
        return Err(invalid_state("the Android backend is not initialized"));
    }
    Ok(())
}

/// A capability this backend does not implement yet, named as such.
///
/// `NotSupported` is the engine's word for "this backend cannot serve this", and the detail says
/// which capability it is so a receipt never reads as a platform refusal.
fn pending(capability: &str) -> CommandDispatchError {
    not_supported(&format!(
        "the Rust Android backend does not implement {capability} yet"
    ))
}
