//! The canonical [`bleng_core::BleBackend`] implementation for Android.
//!
//! Every JNI call runs outside the `Shared<State>` mutex so framework callbacks arriving on Binder
//! threads can never deadlock against in-flight commands.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bleng_backend_kit::lease::ProcessLease;
use bleng_backend_kit::notifications::{self, PendingAccess, is_client_configuration};
use bleng_backend_kit::scan::StopScanCheck;
use bleng_backend_kit::timer::TimerService;
use bleng_backend_kit::{command_completed, event_error, invalid_state, not_supported};
use bleng_core::{
    AdapterSnapshot, AdapterState, AdoptPlatformCommand, AuthorizationState, BackendCapabilities,
    BackendError, BackendEventIngressHandle, BleBackend, BleCommand, BleErrorCategory, BleEvent,
    BondState, CancelOperationRequest, CancelOutcome, CharacteristicProperties,
    CommandDispatchError, CommandId, ConnectCommand, ConnectionId, ConnectionState,
    ConnectionStateResult, CreateBondCommand, DeviceQueryKind, DeviceRecord, DisconnectCommand,
    DiscoverGattCommand, InitializeCommand, MtuCommand, NotificationAction, NotificationMode,
    PhyCommand, Platform, QueryDevicesCommand, ReadCharacteristicCommand, ReadDescriptorCommand,
    ReadRssiCommand, RefreshGattCacheCommand, RemoveBondCommand, ScanStopResult,
    SetConnectionPriorityCommand, SetNotificationsCommand, StartScanCommand, StopScanCommand,
    WriteCharacteristicCommand, WriteDescriptorCommand, WriteType,
};

use crate::bond::BondRequestKind;
use crate::io::{Io, select_notification_mode};
use crate::jni_bridge::{self, BridgeError};
use crate::link::{ClientId, Link, LinkPhase, WatchdogKind};
use crate::mapper;
use crate::model::{Shared, State};
use crate::topology::DescriptorTarget;

const DEFAULT_IO_TIMEOUT: Duration = bleng_backend_kit::DEFAULT_IO_TIMEOUT;

static LEASE: AtomicBool = AtomicBool::new(false);

/// The Rust Android backend: one per process, over the app's own `Context`.
pub struct AndroidBackend {
    shared: Arc<Shared>,
    lease: Mutex<Option<ProcessLease>>,
    timers: TimerService,
    /// Serializes scan start, stop and disposal *across* their framework calls (never held with the
    /// state lock, never taken by a framework callback), so a stop cannot run between a start's
    /// registration and its framework call and leave a platform scan with no session to own it.
    /// Events delivered while it is held cannot re-enter a scan command synchronously: the ingress
    /// holds its own mutex across the sink, so a sink must hand events off before acting on them.
    scan_gate: Mutex<()>,
}

impl AndroidBackend {
    pub fn new() -> Result<Self, BackendError> {
        Self::with_io_timeout(DEFAULT_IO_TIMEOUT)
    }

    /// Builds the backend with an explicit GATT/discovery watchdog.
    pub fn with_io_timeout(io_timeout: Duration) -> Result<Self, BackendError> {
        bleng_backend_kit::timer::validate_io_timeout(io_timeout)?;
        let lease = ProcessLease::acquire(
            &LEASE,
            "another Android backend already owns this process's BLE seam",
        )?;
        let api = jni_bridge::sdk_int().map_err(BridgeError::into_backend_error)?;
        let shared = Arc::new(Shared::new(State::default()));
        jni_bridge::register_backend(Arc::downgrade(&shared)).map_err(|()| {
            BackendError::ResourceBusy {
                detail: "another Android backend already owns this process's scan seam".to_owned(),
            }
        })?;
        // Fail at assembly if the Java context was never installed.
        let snapshot = match jni_bridge::adapter_snapshot() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                jni_bridge::unregister_backend(&shared);
                return Err(error.into_backend_error());
            }
        };
        shared.act(|state, _events| {
            state.adapter = Some(snapshot);
            state.value_callbacks = value_callback_mode(api);
        });
        let timers = TimerService::start({
            let shared = shared.clone();
            move |connection, token| crate::model::expire(&shared, connection, token)
        })
        .map_err(|error| {
            jni_bridge::unregister_backend(&shared);
            BackendError::BackendAssembly {
                detail: format!("cannot start the Android watchdog thread: {error}"),
            }
        })?;
        {
            let handle = timers.handle();
            shared.act(|state, _events| {
                state.timers = Some(handle);
                state.io_timeout = io_timeout;
                state.bond_timeout = io_timeout.max(crate::model::DEFAULT_BOND_TIMEOUT);
            });
        }
        Ok(Self {
            shared,
            lease: Mutex::new(Some(lease)),
            timers,
            scan_gate: Mutex::new(()),
        })
    }

    fn scan_gate(&self) -> std::sync::MutexGuard<'_, ()> {
        self.scan_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn dispose_inner(&self) -> Result<(), BackendError> {
        let _scan = if self.timers.is_current_thread() {
            match self.scan_gate.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
            }
        } else {
            self.scan_gate()
        };
        let Some(cleanup) = self.shared.lock().take_disposal() else {
            return Ok(());
        };
        jni_bridge::unregister_backend(&self.shared);
        for client in cleanup.clients {
            jni_bridge::release_client(client);
        }
        self.timers.shutdown();
        if let Err(error) = jni_bridge::sync_adapter_watch(&self.shared) {
            tracing::warn!(
                target: "bleng_backend_android::adapter",
                detail = ?error,
                "cannot release the adapter-state receiver"
            );
        }
        for (address, token) in cleanup.bond_pins {
            jni_bridge::clear_pending_pin(&address, token);
        }
        if let Err(error) = jni_bridge::sync_bond_watch(&self.shared) {
            tracing::warn!(
                target: "bleng_backend_android::bond",
                detail = ?error,
                "cannot release the bond-state receiver"
            );
        }
        if let Some(client) = cleanup.scan_client {
            let _ = jni_bridge::stop_scan(client);
        }
        // Sweep any native handles left by concurrent commands racing disposal and wait for any
        // in-flight callback on `bleng-android-gatt-cb` before releasing the process lease.
        jni_bridge::close_all_gatts();
        jni_bridge::stop_any_scan();
        jni_bridge::drain_gatt_callbacks();
        if let Ok(mut lease) = self.lease.lock()
            && let Some(mut lease) = lease.take()
        {
            lease.release();
        }
        Ok(())
    }

    /// Reads the live adapter snapshot outside the state lock and folds any transition into state.
    fn refresh_adapter(&self) -> Option<AdapterSnapshot> {
        Self::refresh_adapter_with(&self.shared, jni_bridge::adapter_snapshot)
    }

    fn refresh_adapter_with(
        shared: &Shared,
        read: impl FnOnce() -> Result<AdapterSnapshot, BridgeError>,
    ) -> Option<AdapterSnapshot> {
        // JNI may re-enter through the adapter receiver. Never hold the state lock across it.
        let revision = shared.lock().adapter_revision;
        let read = match read() {
            Ok(snapshot) => Some(snapshot),
            Err(error) => {
                tracing::warn!(
                    target: "bleng_backend_android::adapter",
                    detail = ?error,
                    "cannot read the adapter snapshot"
                );
                None
            }
        };
        let (adapter, actions) = shared.act(|state, events| {
            if state.adapter_revision != revision || state.disposed {
                return (state.adapter.clone(), Vec::new());
            }
            adopt_adapter_with_actions(state, events, read)
        });
        jni_bridge::execute_actions(shared, &actions);
        adapter
    }
}

impl Drop for AndroidBackend {
    fn drop(&mut self) {
        let _ = self.dispose_inner();
    }
}

impl AndroidBackend {
    fn initialize(&self, command: InitializeCommand) -> Result<(), CommandDispatchError> {
        struct InitGuard<'a> {
            shared: &'a Shared,
            active: bool,
        }
        impl Drop for InitGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    self.shared.act(|state, _events| {
                        state.initializing = false;
                        state.init_command = None;
                        state.adapter_changed_during_init = false;
                    });
                    let _ = jni_bridge::sync_adapter_watch(self.shared);
                }
            }
        }
        self.shared.act(|state, _events| {
            if state.disposed {
                return Err(CommandDispatchError::Closed);
            }
            if state.ingress.is_none() {
                return Err(invalid_state(
                    "the Android backend event ingress is not bound",
                ));
            }
            if state.initialized || state.initializing {
                return Err(invalid_state("the Android backend is already initialized"));
            }
            state.initializing = true;
            state.init_command = Some(command.command_id);
            state.adapter_changed_during_init = false;
            Ok(())
        })?;
        let mut init_guard = InitGuard {
            shared: &self.shared,
            active: true,
        };
        // Register the adapter-state receiver BEFORE reading the initial snapshot so no
        // `ACTION_STATE_CHANGED` transition can slip between snapshot and watch, and reconcile
        // through `ADAPTER_WATCH` so concurrent `dispose_inner()` can never leak the receiver.
        if let Err(error) = jni_bridge::sync_adapter_watch(&self.shared) {
            tracing::warn!(
                target: "bleng_backend_android::adapter",
                detail = ?error,
                "cannot register the Android adapter-state receiver"
            );
        }
        let snapshot = match jni_bridge::adapter_snapshot() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return Err(CommandDispatchError::BackendUnavailable {
                    detail: error.into_event_error().message,
                    platform_details: None,
                });
            }
        };
        let result = self.shared.act(|state, events| {
            state.initializing = false;
            state.init_command = None;
            init_guard.active = false;
            if state.disposed {
                state.adapter_changed_during_init = false;
                return Err(CommandDispatchError::Closed);
            }
            if state.initialized {
                return Err(invalid_state("the Android backend is already initialized"));
            }
            state.initialized = true;
            state.adapter = Some(snapshot.clone());
            events.push(BleEvent::AdapterSnapshotChanged {
                command_id: Some(command.command_id),
                snapshot,
            });
            events.push(command_completed(command.command_id, None));
            Ok(std::mem::take(&mut state.adapter_changed_during_init))
        });
        match result {
            Ok(changed_during_init) => {
                if changed_during_init {
                    let _ = self.refresh_adapter();
                }
                Ok(())
            }
            Err(error) => {
                let _ = jni_bridge::sync_adapter_watch(&self.shared);
                Err(error)
            }
        }
    }

    fn query_devices(&self, command: QueryDevicesCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| require_ready(state))?;
        if command.kind != DeviceQueryKind::Companion
            && let Some(adapter) = self.refresh_adapter()
            && adapter.connection_authorization != AuthorizationState::Authorized
        {
            self.shared.act(|_state, events| {
                events.push(command_completed(
                    command.command_id,
                    Some(event_error(
                        BleErrorCategory::Permission,
                        "the connect permission is not granted to this app",
                    )),
                ));
            });
            return Ok(());
        }
        let records = jni_bridge::device_records();
        self.shared.act(|state, events| {
            if state.disposed {
                return Ok(());
            }
            let records = match records {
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
                DeviceQueryKind::Companion => entry.companion,
            };
            let mut devices = Vec::new();
            for entry in records.into_iter().filter(wanted) {
                let normalized = entry.address.trim().to_uppercase();
                let Some(id) = state.peripheral_id(&normalized) else {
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
                    key: id.value.to_string(),
                    platform_id: Some(normalized),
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
        let normalized = command.platform_id.trim().to_uppercase();
        let already_known = self.shared.act(|state, _events| {
            require_ready(state)?;
            Ok::<bool, CommandDispatchError>(
                !normalized.is_empty() && state.known_peripheral(&normalized).is_some(),
            )
        })?;
        let known_result = if already_known {
            Ok(true)
        } else if normalized.is_empty() {
            Ok(false)
        } else {
            jni_bridge::knows_address(&normalized)
        };
        let missing_connect_permission =
            if matches!(known_result, Ok(false)) && !normalized.is_empty() {
                self.refresh_adapter().is_some_and(|adapter| {
                    adapter.connection_authorization != AuthorizationState::Authorized
                })
            } else {
                false
            };
        self.shared.act(|state, events| {
            if state.disposed {
                return Ok(());
            }
            let known = match known_result {
                Ok(known) => known,
                Err(error) => {
                    events.push(command_completed(
                        command.command_id,
                        Some(error.into_event_error()),
                    ));
                    return Ok(());
                }
            };
            if !known {
                let error = if missing_connect_permission {
                    event_error(
                        BleErrorCategory::Permission,
                        "the connect permission is not granted to this app",
                    )
                } else {
                    event_error(
                        BleErrorCategory::NotFound,
                        "Android does not know this platform identity",
                    )
                };
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(());
            }
            let Some(id) = state.peripheral_id(&normalized) else {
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

    fn start_scan(&self, command: StartScanCommand) -> Result<(), CommandDispatchError> {
        let _scan = self.scan_gate();
        self.shared.act(|state, _events| {
            require_ready(state)?;
            if state.scans.is_active() {
                return Err(invalid_state("an Android scan is already active"));
            }
            Ok(())
        })?;
        if let Some(adapter) = self.refresh_adapter() {
            if adapter.scan_authorization != AuthorizationState::Authorized {
                self.shared.act(|_state, events| {
                    events.push(command_completed(
                        command.command_id,
                        Some(event_error(
                            BleErrorCategory::Permission,
                            "the scan permission is not granted to this app",
                        )),
                    ));
                });
                return Ok(());
            }
            if adapter.state != AdapterState::PoweredOn {
                self.shared.act(|_state, events| {
                    events.push(command_completed(
                        command.command_id,
                        Some(event_error(
                            BleErrorCategory::AdapterUnavailable,
                            "the Bluetooth adapter is not powered on",
                        )),
                    ));
                });
                return Ok(());
            }
        }
        let options = &command.options;
        let services: Vec<String> = options
            .service_uuids
            .iter()
            .map(|uuid| uuid.value.clone())
            .collect();
        let android = options.android;
        let scan_mode = android
            .and_then(|options| options.scan_mode)
            .map(mapper::scan_mode)
            .unwrap_or(i32::MIN);
        let requested_phy = android.and_then(|options| options.phy);
        let phy = match requested_phy {
            None => -1,
            Some(requested) => mapper::scan_phy(requested).ok_or_else(|| {
                CommandDispatchError::NotSupported {
                    detail: "Android ScanSettings.Builder.setPhy() only supports primary advertising PHYs (LE 1M and LE Coded), not LE 2M".to_owned(),
                }
            })?,
        };
        let report_delay_ms = android
            .and_then(|options| options.report_delay_ms)
            .unwrap_or(0);
        if requested_phy == Some(bleng_core::AndroidScanPhy::LeCoded)
            && android.and_then(|options| options.legacy) == Some(true)
        {
            return Err(CommandDispatchError::InvalidRequest {
                detail: "Android LE Coded scanning requires legacy=false (extended advertising)"
                    .to_owned(),
            });
        }
        let legacy = match android.and_then(|options| options.legacy) {
            Some(true) => 1,
            Some(false) => 0,
            None if requested_phy == Some(bleng_core::AndroidScanPhy::LeCoded) => 0,
            None => -1,
        };

        // Register the scan before JNI so fast scan callbacks cannot be dropped.
        let client = self.shared.act(|state, _events| {
            require_ready(state)?;
            crate::scan::begin_start(state, &command, Instant::now())
        })?;

        let started =
            jni_bridge::start_scan(client, &services, scan_mode, phy, report_delay_ms, legacy)
                .map_err(BridgeError::into_event_error);
        let orphaned = self.shared.act(|state, events| {
            crate::scan::finish_start(
                state,
                command.command_id,
                command.scan_session_id,
                started,
                Instant::now(),
                events,
            )
        });
        if orphaned {
            let _ = jni_bridge::stop_scan(client);
        }
        Ok(())
    }

    fn stop_scan(&self, command: StopScanCommand) -> Result<(), CommandDispatchError> {
        let _scan = self.scan_gate();
        let client = self.shared.act(|state, events| {
            require_ready(state)?;
            match state.scans.stop_check(command.scan_session_id) {
                StopScanCheck::AlreadyStopped => {
                    events.push(command_completed(command.command_id, None));
                    Ok(None)
                }
                StopScanCheck::NotActive => Err(invalid_state(
                    "the requested Android scan session is not active",
                )),
                StopScanCheck::Active => {
                    let client = state.scan_client.take().ok_or_else(|| {
                        invalid_state("the Android scan has no native callback owner")
                    })?;
                    state.scans.finish_stop(command.scan_session_id);
                    Ok(Some(client))
                }
            }
        })?;
        let Some(client) = client else {
            return Ok(());
        };
        let stopped = jni_bridge::stop_scan(client);
        self.shared.act(|_state, events| {
            match stopped {
                Ok(()) => {
                    events.push(BleEvent::ScanStopped {
                        scan_id: command.scan_session_id,
                        result: bleng_core::ScanStopResult::Ok {
                            reason: bleng_core::ScanStopReason::Requested {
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
                        result: bleng_core::ScanStopResult::Err {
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
        let address = self.shared.act(|state, _events| {
            require_ready(state)?;
            state
                .address_of(command.peripheral_id)
                .map(str::to_owned)
                .ok_or_else(|| CommandDispatchError::InvalidRequest {
                    detail: "the peripheral ID was not discovered by this Android backend"
                        .to_owned(),
                })
        })?;
        if let Some(adapter) = self.refresh_adapter() {
            if adapter.connection_authorization != AuthorizationState::Authorized {
                let error = event_error(
                    BleErrorCategory::Permission,
                    "the connect permission is not granted to this app",
                );
                self.shared.act(|_state, events| {
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: Some(command.command_id),
                        connection_id: command.connection_id,
                        result: ConnectionStateResult::Err {
                            error: error.clone(),
                        },
                    });
                    events.push(command_completed(command.command_id, Some(error)));
                });
                return Ok(());
            }
            if adapter.state != AdapterState::PoweredOn {
                let error = event_error(
                    BleErrorCategory::AdapterUnavailable,
                    "the Bluetooth adapter is not powered on",
                );
                self.shared.act(|_state, events| {
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: Some(command.command_id),
                        connection_id: command.connection_id,
                        result: ConnectionStateResult::Err {
                            error: error.clone(),
                        },
                    });
                    events.push(command_completed(command.command_id, Some(error)));
                });
                return Ok(());
            }
        }
        let client = self.shared.act(|state, events| {
            require_ready(state)?;
            // The adapter callback can retire the preflight snapshot before registration.
            if state.adapter.as_ref().is_some_and(|snapshot| {
                snapshot.state != AdapterState::PoweredOn
                    || snapshot.connection_authorization != AuthorizationState::Authorized
            }) {
                return Err(invalid_state(
                    "Android connection availability changed during connect",
                ));
            }
            if state.links.values().any(|link| link.address == address) {
                return Err(invalid_state(
                    "the peripheral already has an active connection lifecycle",
                ));
            }
            if state.links.contains_key(&command.connection_id.value) {
                return Err(CommandDispatchError::InvalidRequest {
                    detail: "the connection ID is already in use by this Android backend"
                        .to_owned(),
                });
            }
            let client =
                ClientId::allocate().ok_or_else(|| CommandDispatchError::ResourceExhausted {
                    detail: "Android GATT client ids exhausted".to_owned(),
                })?;
            state.insert_link(
                command.connection_id.value,
                Link::new(
                    client,
                    command.peripheral_id,
                    command.command_id,
                    address.clone(),
                ),
            );
            events.push(BleEvent::ConnectionStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connecting,
                },
            });
            Ok(client)
        })?;
        match jni_bridge::connect_gatt(&address, client, command.auto_connect) {
            Ok(()) => {
                // Re-check ownership after the unlocked JNI call so a concurrent cancel, dispose,
                // or disconnect cannot leave a live `BluetoothGatt` leaked in `BlengSeam.gatts`.
                enum PostConnectAction {
                    None,
                    Release,
                    Disconnect,
                }
                let action = self.shared.act(|state, _events| {
                    if state.disposed {
                        return PostConnectAction::Release;
                    }
                    match state.links.get(&command.connection_id.value) {
                        Some(link) if link.client == client => {
                            if matches!(link.phase, LinkPhase::Disconnecting { .. }) {
                                PostConnectAction::Disconnect
                            } else {
                                PostConnectAction::None
                            }
                        }
                        _ => PostConnectAction::Release,
                    }
                });
                match action {
                    PostConnectAction::None => {}
                    PostConnectAction::Release => jni_bridge::release_client(client),
                    PostConnectAction::Disconnect => {
                        jni_bridge::disconnect_gatt(&self.shared, client);
                    }
                }
            }
            Err(error) => {
                let error = error.into_event_error();
                self.shared.act(|state, events| {
                    crate::link::on_connect_dispatch_failed(
                        state,
                        command.connection_id.value,
                        client,
                        command.command_id,
                        &error,
                        events,
                    );
                });
            }
        }
        Ok(())
    }

    fn disconnect(&self, command: DisconnectCommand) -> Result<(), CommandDispatchError> {
        let client = self.shared.act(|state, events| {
            require_ready(state)?;
            let retirement = event_error(
                BleErrorCategory::Connection,
                "the connection was retired during Android GATT activity",
            );
            let timers = state.timers.clone();
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            match link.phase {
                LinkPhase::Connecting => {
                    // Android frequently omits `onConnectionStateChange` when cancelling a pending
                    // `connectGatt` (especially `autoConnect = true`). Close the client directly
                    // and settle both connect and disconnect instead of stalling for 30s.
                    //
                    // Note: on Android 15 OEM Fluoride stacks (verified on OPLUS/ColorOS),
                    // `GATT_CancelConnect(direct=true)` removes the client from GATT's direct list
                    // without calling `IgnoreLeConnectionFrom`, so a cancelled direct connect can
                    // leave the controller Filter Accept List armed until the 30s direct-connect
                    // timer expires. Cancelling `autoConnect = true` routes through
                    // `connection_manager::background_connect_remove` -> `IgnoreLeConnectionFrom`
                    // -> `LE_REMOVE_DEVICE_FROM_FILTER_ACCEPT_LIST` immediately.
                    let mut link = state
                        .remove_link(command.connection_id.value)
                        .expect("validated connecting link");
                    if let Some(connect_cmd) = link.connect_command {
                        events.push(command_completed(
                            connect_cmd,
                            Some(bleng_backend_kit::event_error(
                                BleErrorCategory::Cancelled,
                                "the pending Android connect was cancelled by disconnect",
                            )),
                        ));
                    }
                    link.retire_all(
                        command.connection_id.value,
                        timers.as_ref(),
                        &retirement,
                        &retirement,
                        events,
                    );
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: Some(command.command_id),
                        connection_id: command.connection_id,
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Disconnected,
                        },
                    });
                    events.push(command_completed(command.command_id, None));
                    let (clear_pin, unwatch) = if state
                        .pending_bonds
                        .get(&link.address)
                        .is_some_and(|pending| {
                            pending.kind == BondRequestKind::Create
                                && pending.connection == command.connection_id.value
                        })
                        && let Some(pending) = state.remove_pending_bond(&link.address)
                    {
                        events.push(command_completed(pending.command, Some(retirement)));
                        (
                            Some((link.address.clone(), pending.pin_token)),
                            state.pending_bonds.is_empty(),
                        )
                    } else {
                        (None, false)
                    };
                    return Ok((link.client, true, clear_pin, unwatch));
                }
                LinkPhase::Connected => {}
                LinkPhase::Disconnecting { .. } => {
                    return Err(invalid_state("the Android link is already disconnecting"));
                }
            }
            link.phase = LinkPhase::Disconnecting {
                command: command.command_id,
                pending_connect: false,
            };
            link.retire_all(
                command.connection_id.value,
                timers.as_ref(),
                &retirement,
                &retirement,
                events,
            );
            let client = link.client;
            let _ = state.arm_watchdog(command.connection_id.value, WatchdogKind::Disconnect);
            Ok((client, false, None, false))
        })?;
        let (client, closed_immediately, clear_pin, unwatch_bonds) = client;
        if closed_immediately {
            if let Some((address, token)) = clear_pin {
                jni_bridge::clear_pending_pin(&address, token);
            }
            if unwatch_bonds {
                let _ = jni_bridge::sync_bond_watch(&self.shared);
            }
            jni_bridge::release_client(client);
            return Ok(());
        }
        jni_bridge::disconnect_gatt(&self.shared, client);
        Ok(())
    }

    fn discover_gatt(&self, command: DiscoverGattCommand) -> Result<(), CommandDispatchError> {
        let dispatch = self.shared.act(|state, _events| {
            require_ready(state)?;
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase != LinkPhase::Connected {
                return Err(invalid_state("the Android link is not connected"));
            }
            if link.refreshing_gatt {
                return Err(invalid_state(
                    "an Android GATT cache refresh is in flight on this link",
                ));
            }
            if link.discovery_blocks_io() {
                return Err(invalid_state("a GATT discovery is pending on this link"));
            }
            if !link.subscriptions.is_empty() {
                return Err(invalid_state(
                    "disable active Android subscriptions before rediscovering GATT",
                ));
            }
            if link.io.has_pending() || link.orphan.is_some() {
                return Err(invalid_state(
                    "Android GATT discovery cannot replace a database while I/O is pending",
                ));
            }
            let dispatched = link.notification_work.is_empty();
            // Keep the previous `gatt_session` and `topology` intact until discovery succeeds.
            // If local `ClearNotification` cleanup is still draining (e.g. immediately after
            // `GattInvalidated`), defer JNI `discoverServices()` until cleanup completes.
            link.pending_discovery = Some(if dispatched {
                crate::link::PendingDiscovery::dispatched(
                    command.command_id,
                    command.gatt_session_id,
                )
            } else {
                crate::link::PendingDiscovery::waiting_for_cleanup(
                    command.command_id,
                    command.gatt_session_id,
                )
            });
            let client = link.client;
            let _ = state.arm_watchdog(command.connection_id.value, WatchdogKind::Discovery);
            Ok(dispatched.then_some(client))
        })?;
        if let Some(client) = dispatch
            && let Err(error) = jni_bridge::discover_services(client)
        {
            let actions = self.shared.act(|state, events| {
                crate::link::on_discovery_dispatch_failed(
                    state,
                    command.connection_id.value,
                    client,
                    command.command_id,
                    error.into_event_error(),
                    events,
                )
            });
            jni_bridge::execute_actions(&self.shared, &actions);
        }
        Ok(())
    }

    fn read_characteristic(
        &self,
        command: ReadCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (instance, _properties) = resolve_characteristic(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                "read characteristic",
            )?;
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Read {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    instance,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    fn write_characteristic(
        &self,
        command: WriteCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (instance, properties) = resolve_characteristic(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                "write characteristic",
            )?;
            bleng_backend_kit::notifications::validate_write_type(command.write_type, properties)?;
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Write {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    instance,
                    value: command.value,
                    without_response: matches!(command.write_type, WriteType::WithoutResponse),
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    fn read_descriptor(&self, command: ReadDescriptorCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (target, _uuid) = resolve_descriptor_target(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                command.descriptor_id,
                "read descriptor",
            )?;
            enqueue_io(
                state,
                command.connection_id.value,
                Io::ReadDescriptor {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    descriptor: command.descriptor_id,
                    target,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    fn write_descriptor(
        &self,
        command: WriteDescriptorCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (target, uuid) = resolve_descriptor_target(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                command.descriptor_id,
                "write descriptor",
            )?;
            if is_client_configuration(&uuid) {
                return Err(not_supported(
                    "Android configures a client characteristic configuration descriptor through a subscription; use set_notifications instead of a direct descriptor write",
                ));
            }
            enqueue_io(
                state,
                command.connection_id.value,
                Io::WriteDescriptor {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    descriptor: command.descriptor_id,
                    target,
                    value: command.value,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    fn set_notifications(
        &self,
        command: SetNotificationsCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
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
            if link.refreshing_gatt {
                return Err(invalid_state(
                    "an Android GATT cache refresh is in flight on this link",
                ));
            }
            if link.discovery_blocks_io() {
                return Err(invalid_state("a GATT discovery is pending on this link"));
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
            notifications::validate_subscription(
                &command,
                link.subscriptions.iter().map(|(&id, route)| (id, route.id)),
                pending_access(link),
            )?;
            let Some(index) = characteristic
                .descriptors
                .iter()
                .position(|descriptor| is_client_configuration(&descriptor.uuid))
            else {
                return Err(not_supported(
                    "the characteristic has no client characteristic configuration descriptor",
                ));
            };
            let descriptor_index = i32::try_from(index).map_err(|_| {
                invalid_state("the descriptor index overflows Android's 32-bit range")
            })?;
            let target = DescriptorTarget {
                characteristic_instance: characteristic.instance,
                descriptor_index,
            };
            let properties = characteristic.properties;
            let (mode, value) = match command.action {
                NotificationAction::Disable => (None, vec![0x00, 0x00]),
                NotificationAction::Enable { mode: requested } => {
                    let mode =
                        select_notification_mode(requested, properties).map_err(not_supported)?;
                    let value = match mode {
                        NotificationMode::Notification => vec![0x01, 0x00],
                        NotificationMode::Indication => vec![0x02, 0x00],
                    };
                    (Some(mode), value)
                }
            };
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Subscribe {
                    command: command.command_id,
                    subscription: command.subscription_id,
                    characteristic: command.characteristic_id,
                    target,
                    mode,
                    value,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    fn read_rssi(&self, command: ReadRssiCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let _ = require_connected(state, command.connection_id.value, "read rssi")?;
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Rssi {
                    command: command.command_id,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    fn mtu(&self, command: MtuCommand) -> Result<(), CommandDispatchError> {
        let queued = self.shared.act(|state, events| {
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
                let payload = mtu.saturating_sub(3);
                events.push(BleEvent::MtuRead {
                    command_id: command.command_id,
                    connection_id: command.connection_id,
                    info: bleng_core::MtuInfo {
                        mtu: Some(mtu),
                        maximum_write_with_response: Some(payload),
                        maximum_write_without_response: Some(payload),
                    },
                });
                events.push(command_completed(command.command_id, None));
                return Ok(false);
            };
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Mtu {
                    command: command.command_id,
                    request,
                },
            )?;
            Ok(true)
        })?;
        if queued {
            jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        }
        Ok(())
    }

    fn phy(&self, command: PhyCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let _ = require_connected(state, command.connection_id.value, "phy")?;
            let op = match command.request {
                None => Io::ReadPhy {
                    command: command.command_id,
                },
                Some(pref) => Io::SetPreferredPhy {
                    command: command.command_id,
                    tx_mask: mapper::phy_mask(pref.tx),
                    rx_mask: mapper::phy_mask(pref.rx),
                    phy_options: mapper::coded_phy_option(pref.coded_option),
                },
            };
            enqueue_io(state, command.connection_id.value, op)
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    fn set_connection_priority(
        &self,
        command: SetConnectionPriorityCommand,
    ) -> Result<(), CommandDispatchError> {
        let client = self.shared.act(|state, _events| {
            require_ready(state)?;
            require_connected(state, command.connection_id.value, "connection priority")
        })?;
        let priority = match command.priority {
            bleng_core::ConnectionPriority::Balanced => 0,
            bleng_core::ConnectionPriority::High => 1,
            bleng_core::ConnectionPriority::LowPower => 2,
        };
        let terminal = jni_bridge::request_connection_priority(client, priority)
            .err()
            .map(BridgeError::into_event_error);
        self.shared.act(|_state, events| {
            events.push(command_completed(command.command_id, terminal));
        });
        Ok(())
    }

    fn create_bond(&self, command: CreateBondCommand) -> Result<(), CommandDispatchError> {
        self.start_bond(
            command.connection_id,
            command.command_id,
            BondRequestKind::Create,
            command.pin,
        )
    }

    fn remove_bond(&self, command: RemoveBondCommand) -> Result<(), CommandDispatchError> {
        self.start_bond(
            command.connection_id,
            command.command_id,
            BondRequestKind::Remove,
            None,
        )
    }

    fn refresh_gatt_cache(
        &self,
        command: RefreshGattCacheCommand,
    ) -> Result<(), CommandDispatchError> {
        struct RefreshGuard<'a> {
            shared: &'a Shared,
            connection: u64,
            client: ClientId,
            active: bool,
        }
        impl Drop for RefreshGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let drive = self.shared.act(|state, _events| {
                        let Some(link) = state.links.get_mut(&self.connection) else {
                            return false;
                        };
                        if link.client != self.client {
                            return false;
                        }
                        link.refreshing_gatt = false;
                        link.phase == LinkPhase::Connected && link.has_undispatched_work()
                    });
                    if drive {
                        jni_bridge::drive_io_loop(self.shared, self.connection);
                    }
                }
            }
        }
        let client = self.shared.act(|state, _events| {
            require_ready(state)?;
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase != LinkPhase::Connected {
                return Err(invalid_state(
                    "the Android link is not connected for GATT cache refresh",
                ));
            }
            if link.refreshing_gatt {
                return Err(invalid_state(
                    "an Android GATT cache refresh is already in flight on this link",
                ));
            }
            link.refreshing_gatt = true;
            Ok(link.client)
        })?;
        let mut guard = RefreshGuard {
            shared: &self.shared,
            connection: command.connection_id.value,
            client,
            active: true,
        };
        let terminal = jni_bridge::refresh_gatt(client)
            .err()
            .map(BridgeError::into_event_error);
        let actions = self.shared.act(|state, events| {
            guard.active = false;
            if let Some(link) = state.links.get_mut(&command.connection_id.value)
                && link.client == client
            {
                link.refreshing_gatt = false;
            }
            let actions = if terminal.is_none() {
                crate::link::on_gatt_cache_refreshed(
                    state,
                    command.connection_id.value,
                    client,
                    events,
                )
            } else if state
                .links
                .get(&command.connection_id.value)
                .is_some_and(|link| {
                    link.client == client
                        && link.phase == LinkPhase::Connected
                        && link.has_undispatched_work()
                })
            {
                vec![crate::io::NativeAction::DriveIo(
                    command.connection_id.value,
                )]
            } else {
                Vec::new()
            };
            events.push(command_completed(command.command_id, terminal));
            actions
        });
        jni_bridge::execute_actions(&self.shared, &actions);
        Ok(())
    }
}

impl BleBackend for AndroidBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        Ok(BackendCapabilities {
            value_callbacks: self.shared.lock().value_callbacks,
            ..BackendCapabilities::new(Platform::Android)
        })
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.shared.act(|state, _events| {
            if state.disposed {
                return Err(BackendError::BackendAssembly {
                    detail: "the Android backend is already disposed".to_owned(),
                });
            }
            if state.ingress.is_some() || state.initialized {
                return Err(BackendError::BackendAssembly {
                    detail: "Android backend event ingress may only be bound once while inert"
                        .to_owned(),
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
        let (outcome, actions) = self.shared.act(|state, events| {
            if state.disposed {
                return Err(CommandDispatchError::Closed);
            }
            if !state.initialized && !state.initializing {
                return Err(invalid_state("the Android backend is not initialized"));
            }
            Ok(crate::io::cancel_queued(
                state,
                request.target_command_id,
                events,
            ))
        })?;
        jni_bridge::execute_actions(&self.shared, &actions);
        Ok(outcome)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.dispose_inner()
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        self.shared
            .act(|state, _events| state.active_resource_counts())
    }
}

impl AndroidBackend {
    fn start_bond(
        &self,
        connection: ConnectionId,
        command: CommandId,
        kind: BondRequestKind,
        pin: Option<String>,
    ) -> Result<(), CommandDispatchError> {
        let address = self.shared.act(|state, _events| {
            require_ready(state)?;
            let Some(link) = state.links.get(&connection.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase != LinkPhase::Connected {
                return Err(invalid_state("the Android link is not connected"));
            }
            if state.pending_bonds.contains_key(&link.address) {
                return Err(invalid_state(
                    "a bond request is already pending for this Android peer",
                ));
            }
            Ok(link.address.clone())
        })?;
        let current = jni_bridge::bond_state(&address).ok().flatten();
        let satisfied = match kind {
            BondRequestKind::Create => current == Some(BondState::Bonded),
            BondRequestKind::Remove => current == Some(BondState::None),
        };
        if satisfied {
            self.shared.act(|state, events| {
                if state.disposed {
                    return;
                }
                let still_connected = state.links.get(&connection.value).is_some_and(|link| {
                    link.phase == LinkPhase::Connected && link.address == address
                });
                if !still_connected {
                    events.push(command_completed(
                        command,
                        Some(event_error(
                            BleErrorCategory::Connection,
                            "the Android link ended before bond state verification completed",
                        )),
                    ));
                    return;
                }
                events.push(BleEvent::BondStateChanged {
                    command_id: Some(command),
                    connection_id: connection,
                    state: current.unwrap_or(BondState::None),
                });
                events.push(command_completed(command, None));
            });
            return Ok(());
        }
        // Record the request first, then reconcile the receiver against it: watching follows the
        // pending set (level-triggered, under one gate), so a concurrent completion that empties the
        // set cannot unregister the receiver after this request registered it.
        let started_token = self.shared.act(|state, _events| {
            require_ready(state)?;
            let Some(link) = state.links.get(&connection.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase != LinkPhase::Connected || link.address != address {
                return Err(invalid_state("the Android link is not connected"));
            }
            if state.pending_bonds.contains_key(&address) {
                return Err(invalid_state(
                    "a bond request is already pending for this Android peer",
                ));
            }
            let _ = state.insert_pending_bond(address.clone(), command, connection.value, kind);
            let pin_token = state
                .pending_bonds
                .get(&address)
                .map(|pending| pending.pin_token)
                .expect("inserted pending bond");
            Ok(pin_token)
        })?;
        let pin_token = started_token;
        let started = jni_bridge::sync_bond_watch(&self.shared).and_then(|()| {
            let still_active = self.shared.act(|state, _events| {
                !state.disposed
                    && state
                        .pending_bonds
                        .get(&address)
                        .is_some_and(|pending| pending.command == command)
            });
            if !still_active {
                return Ok(());
            }
            match kind {
                BondRequestKind::Create => {
                    jni_bridge::create_bond(&address, pin_token, pin.as_deref())
                }
                BondRequestKind::Remove => jni_bridge::remove_bond(&address, pin_token),
            }
        });
        if let Err(error) = started {
            jni_bridge::clear_pending_pin(&address, pin_token);
            self.shared.act(|state, events| {
                if state
                    .pending_bonds
                    .get(&address)
                    .is_some_and(|pending| pending.command == command)
                {
                    let _ = state.remove_pending_bond(&address);
                    events.push(command_completed(command, Some(error.into_event_error())));
                }
            });
            if let Err(error) = jni_bridge::sync_bond_watch(&self.shared) {
                tracing::warn!(
                    target: "bleng_backend_android::bond",
                    detail = ?error,
                    "cannot reconcile the bond-state receiver"
                );
            }
        } else if kind == BondRequestKind::Create && pin.is_some() {
            // Re-check ownership after the unlocked `create_bond` JNI call so a concurrent
            // disconnect, timeout, or disposal cannot leave a staged PIN orphaned in `BlengSeam`.
            let still_active = self.shared.act(|state, _events| {
                !state.disposed
                    && state
                        .pending_bonds
                        .get(&address)
                        .is_some_and(|pending| pending.command == command)
            });
            if !still_active {
                jni_bridge::clear_pending_pin(&address, pin_token);
            }
        }
        Ok(())
    }
}

// API 33 added byte[] snapshots to both callbacks. Older callbacks read a shared mutable value.
fn value_callback_mode(api: i32) -> bleng_core::ValueCallbackMode {
    if api >= 33 {
        bleng_core::ValueCallbackMode::IndependentSnapshots
    } else {
        bleng_core::ValueCallbackMode::Exclusive
    }
}

fn pending_access(link: &Link) -> impl Iterator<Item = PendingAccess> {
    link.io.pending().filter_map(|op| match op {
        Io::Read { characteristic, .. } => Some(PendingAccess::Read(*characteristic)),
        Io::Subscribe {
            characteristic,
            subscription,
            ..
        } => Some(PendingAccess::Transition(*characteristic, *subscription)),
        _ => None,
    })
}

fn enqueue_io(
    state: &mut State,
    connection: u64,
    operation: Io,
) -> Result<(), CommandDispatchError> {
    let link = state
        .links
        .get_mut(&connection)
        .ok_or_else(|| invalid_state("the Android connection id does not name a live link"))?;
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state("the Android link is not connected"));
    }
    if link.orphan.is_some() || link.orphan_discovery.is_some() {
        return Err(invalid_state(
            "the Android link is draining a native callback",
        ));
    }
    // Link-level work can wait in the FIFO. Discovery and cache refresh fence session-bound I/O.
    if (link.pending_discovery.is_some() || link.refreshing_gatt) && operation.is_session_bound() {
        return Err(invalid_state(if link.refreshing_gatt {
            "an Android GATT cache refresh is in flight on this link"
        } else {
            "a GATT discovery is pending on this link"
        }));
    }
    if let Io::Read { characteristic, .. } = &operation {
        notifications::validate_read(
            state.value_callbacks,
            *characteristic,
            link.subscriptions.contains_key(characteristic),
            pending_access(link),
        )?;
    }
    link.io.try_push_back(operation)
}

pub(crate) fn resolve_characteristic(
    state: &State,
    connection: u64,
    gatt_session: bleng_core::GattSessionId,
    characteristic: bleng_core::GattCharacteristicId,
    operation: &str,
) -> Result<(i32, CharacteristicProperties), CommandDispatchError> {
    let Some(link) = state.links.get(&connection) else {
        return Err(invalid_state(
            "the Android connection id does not name a live link",
        ));
    };
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state("the Android link is not connected"));
    }
    if link.refreshing_gatt {
        return Err(invalid_state(
            "an Android GATT cache refresh is in flight on this link",
        ));
    }
    if link.discovery_blocks_io() {
        return Err(invalid_state("a GATT discovery is pending on this link"));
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
    Ok((node.instance, node.properties))
}

fn resolve_descriptor_target(
    state: &State,
    connection: u64,
    gatt_session: bleng_core::GattSessionId,
    characteristic: bleng_core::GattCharacteristicId,
    descriptor: bleng_core::GattDescriptorId,
    operation: &str,
) -> Result<(DescriptorTarget, String), CommandDispatchError> {
    let Some(link) = state.links.get(&connection) else {
        return Err(invalid_state(
            "the Android connection id does not name a live link",
        ));
    };
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state("the Android link is not connected"));
    }
    if link.refreshing_gatt {
        return Err(invalid_state(
            "an Android GATT cache refresh is in flight on this link",
        ));
    }
    if link.discovery_blocks_io() {
        return Err(invalid_state("a GATT discovery is pending on this link"));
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
        DescriptorTarget {
            characteristic_instance: instance,
            descriptor_index: index,
        },
        node.uuid.clone(),
    ))
}

fn require_connected(
    state: &State,
    connection: u64,
    operation: &str,
) -> Result<ClientId, CommandDispatchError> {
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
    Ok(link.client)
}

/// Whether the adapter-state receiver should be registered: while initializing or initialized,
/// and never after disposal.
pub(crate) fn wants_adapter_watch(state: &State) -> bool {
    !state.disposed && (state.initializing || state.initialized)
}

fn require_ready(state: &State) -> Result<(), CommandDispatchError> {
    if state.disposed {
        return Err(CommandDispatchError::Closed);
    }
    if !state.initialized {
        return Err(invalid_state("the Android backend is not initialized"));
    }
    Ok(())
}

/// Folds one freshly read snapshot into the published state, answering what the gate reads.
#[cfg(test)]
pub(crate) fn adopt_adapter(
    state: &mut State,
    events: &mut Vec<BleEvent>,
    read: Option<AdapterSnapshot>,
) -> Option<AdapterSnapshot> {
    let (adapter, _actions) = adopt_adapter_with_actions(state, events, read);
    adapter
}

/// Handles an unsolicited `ACTION_STATE_CHANGED` broadcast from Android's `BluetoothAdapter`.
pub(crate) fn on_adapter_state_changed(
    state: &mut State,
    events: &mut Vec<BleEvent>,
    snapshot: AdapterSnapshot,
) -> Vec<crate::io::NativeAction> {
    let (_, actions) = adopt_adapter_with_actions(state, events, Some(snapshot));
    actions
}

/// Radio loss retires all work. While powered on, SCAN and CONNECT authorize independent work.
pub(crate) fn adopt_adapter_with_actions(
    state: &mut State,
    events: &mut Vec<BleEvent>,
    read: Option<AdapterSnapshot>,
) -> (Option<AdapterSnapshot>, Vec<crate::io::NativeAction>) {
    let mut actions = Vec::new();
    let Some(snapshot) = read else {
        return (state.adapter.clone(), actions);
    };
    state.adapter_revision = state.adapter_revision.wrapping_add(1);
    let changed = state.adapter.as_ref() != Some(&snapshot);
    if changed {
        state.adapter = Some(snapshot.clone());
        events.push(BleEvent::AdapterSnapshotChanged {
            command_id: None,
            snapshot: snapshot.clone(),
        });
    }
    let radio_lost = snapshot.state != AdapterState::PoweredOn;
    let denied = |authorization| {
        !matches!(
            authorization,
            AuthorizationState::Authorized | AuthorizationState::NotRequired
        )
    };
    if radio_lost || denied(snapshot.scan_authorization) {
        let scan_error = if radio_lost {
            event_error(
                BleErrorCategory::AdapterUnavailable,
                "the Android Bluetooth adapter became unavailable",
            )
        } else {
            event_error(BleErrorCategory::Permission, "Android scan permission lost")
        };
        if let Some(pending) = state.scan_start.as_mut()
            && state.scans.active().map(|scan| scan.session_id) == Some(pending.session)
        {
            let _ = state.scans.take_active();
            if pending.failure.is_none() {
                pending.failure = Some(crate::scan::PendingScanFailure::AdapterUnavailable(
                    scan_error.clone(),
                ));
            }
        } else if let Some(scan) = state.scans.take_active() {
            state.scans.finish_stop(scan.session_id);
            events.push(BleEvent::ScanStopped {
                scan_id: scan.session_id,
                result: ScanStopResult::Err {
                    error: scan_error.clone(),
                },
            });
            if let Some(client) = state.scan_client.take() {
                actions.push(crate::io::NativeAction::StopScan(client));
            }
        }
    }
    if radio_lost || denied(snapshot.connection_authorization) {
        let link_error = if radio_lost {
            event_error(
                BleErrorCategory::Connection,
                "the Android Bluetooth adapter became unavailable during the link",
            )
        } else {
            event_error(
                BleErrorCategory::Permission,
                "Android connection permission lost",
            )
        };
        let timers = state.timers.clone();
        let link_ids: Vec<u64> = state.links.keys().copied().collect();
        for id in link_ids {
            let connection_id = ConnectionId { value: id };
            let Some(mut link) = state.remove_link(id) else {
                continue;
            };
            link.retire_all(id, timers.as_ref(), &link_error, &link_error, events);
            match link.phase {
                LinkPhase::Connecting => {
                    if let Some(connect_command) = link.connect_command {
                        events.push(BleEvent::ConnectionStateChanged {
                            command_id: Some(connect_command),
                            connection_id,
                            result: ConnectionStateResult::Err {
                                error: link_error.clone(),
                            },
                        });
                        events.push(command_completed(connect_command, Some(link_error.clone())));
                    }
                }
                LinkPhase::Disconnecting {
                    command,
                    pending_connect: false,
                } => {
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: Some(command),
                        connection_id,
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Disconnected,
                        },
                    });
                    events.push(command_completed(command, None));
                }
                LinkPhase::Disconnecting {
                    command,
                    pending_connect: true,
                } => {
                    if let Some(connect_command) = link.connect_command {
                        events.push(BleEvent::ConnectionStateChanged {
                            command_id: Some(connect_command),
                            connection_id,
                            result: ConnectionStateResult::Err {
                                error: link_error.clone(),
                            },
                        });
                        events.push(command_completed(connect_command, Some(link_error.clone())));
                    }
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: Some(command),
                        connection_id,
                        result: ConnectionStateResult::Ok {
                            state: ConnectionState::Disconnected,
                        },
                    });
                    events.push(command_completed(command, None));
                }
                LinkPhase::Connected => {
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: None,
                        connection_id,
                        result: ConnectionStateResult::Err {
                            error: link_error.clone(),
                        },
                    });
                }
            }
            actions.push(crate::io::NativeAction::ReleaseClient(link.client));
        }
        if !state.pending_bonds.is_empty() {
            for (address, mut pending) in state.pending_bonds.drain() {
                pending.watchdog.disarm(timers.as_ref(), pending.connection);
                events.push(command_completed(pending.command, Some(link_error.clone())));
                actions.push(crate::io::NativeAction::ClearPendingPin {
                    address,
                    token: pending.pin_token,
                });
            }
            actions.push(crate::io::NativeAction::UnwatchBonds);
        }
    }
    (state.adapter.clone(), actions)
}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
