//! The canonical [`bleng_core::BleBackend`] implementation for Android.
//!
//! Every JNI call runs outside the `Shared<State>` mutex so framework callbacks arriving on Binder
//! threads can never deadlock against in-flight commands.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use bleng_backend_kit::lease::ProcessLease;
use bleng_backend_kit::scan::StopScanCheck;
use bleng_backend_kit::timer::TimerService;
use bleng_backend_kit::{command_completed, event_error, invalid_state};
use bleng_core::{
    AdapterSnapshot, AdoptPlatformCommand, AuthorizationState, BackendCapabilities, BackendError,
    BackendEventIngressHandle, BleBackend, BleCommand, BleErrorCategory, BleEvent, BondState,
    CancelOperationRequest, CancelOutcome, CommandDispatchError, CommandId, ConnectCommand,
    ConnectionId, ConnectionState, ConnectionStateResult, CreateBondCommand, DeviceQueryKind,
    DeviceRecord, DisconnectCommand, InitializeCommand, Platform, QueryDevicesCommand,
    RemoveBondCommand, StartScanCommand, StopScanCommand,
};

use crate::bond::BondRequestKind;
use crate::jni_bridge::{self, BridgeError};
use crate::lifetime::SeamLifetime;
use crate::link::{ClientId, Link, LinkPhase, WatchdogKind};
use crate::mapper;
use crate::model::{Shared, State};

mod adapter;
mod gatt;

#[cfg(test)]
pub(crate) use adapter::adopt_adapter_with_actions;
pub(crate) use adapter::{on_adapter_state_changed, wants_adapter_watch};
#[cfg(test)]
use gatt::enqueue_io;
#[cfg(test)]
pub(crate) use gatt::resolve_characteristic;

const DEFAULT_IO_TIMEOUT: Duration = bleng_backend_kit::DEFAULT_IO_TIMEOUT;

static LEASE: AtomicBool = AtomicBool::new(false);

/// The Rust Android backend: one per process, over the app's own `Context`.
pub struct AndroidBackend {
    shared: Arc<Shared>,
    timers: TimerService,
    lifetime: SeamLifetime,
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
            timers,
            lifetime: SeamLifetime::new(Some(lease)),
        })
    }

    /// Reads the live adapter snapshot outside the state lock and folds any transition into state.
    fn refresh_adapter(&self) -> Option<AdapterSnapshot> {
        adapter::refresh_adapter_with(&self.shared, jni_bridge::adapter_snapshot)
    }

    #[cfg(test)]
    fn refresh_adapter_with(
        shared: &Shared,
        read: impl FnOnce() -> Result<AdapterSnapshot, BridgeError>,
    ) -> Option<AdapterSnapshot> {
        adapter::refresh_adapter_with(shared, read)
    }
}

impl Drop for AndroidBackend {
    fn drop(&mut self) {
        let _ = self.lifetime.dispose(&self.shared, &self.timers);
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
                if changed_during_init && !self.shared.lock().disposed {
                    let _ = self.refresh_adapter();
                }
                Ok(())
            }
            Err(error) => {
                if !self.shared.lock().disposed {
                    let _ = jni_bridge::sync_adapter_watch(&self.shared);
                }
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
            self.shared.act(|state, events| {
                if state.disposed {
                    return;
                }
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
        if self.shared.lock().disposed {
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
        let _scan = self.lifetime.scan_guard(&self.shared);
        self.shared.act(|state, _events| {
            require_ready(state)?;
            if state.scans.is_active() {
                return Err(invalid_state("an Android scan is already active"));
            }
            Ok(())
        })?;
        // Validate request parameters synchronously before probing adapter availability so
        // unsupported/invalid options always fail with typed dispatch errors regardless of radio state.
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
        if let Some(adapter) = self.refresh_adapter()
            && let Some(error) = adapter::scan_availability_error(&adapter)
        {
            self.shared.act(|_state, events| {
                events.push(command_completed(command.command_id, Some(error)));
            });
            return Ok(());
        }

        // Register the scan before JNI so fast scan callbacks cannot be dropped.
        let Some(client) = self.shared.act(|state, events| {
            require_ready(state)?;
            if let Some(error) = state
                .adapter
                .as_ref()
                .and_then(adapter::scan_availability_error)
            {
                events.push(command_completed(command.command_id, Some(error)));
                return Ok(None);
            }
            crate::scan::begin_start(state, &command, Instant::now()).map(Some)
        })?
        else {
            return Ok(());
        };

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
        let _scan = self.lifetime.scan_guard(&self.shared);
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
        if let Some(adapter) = self.refresh_adapter()
            && let Some(error) = adapter::connection_availability_error(&adapter)
        {
            self.shared.act(|_state, events| {
                bleng_backend_kit::push_connect_failed(
                    events,
                    command.command_id,
                    command.connection_id,
                    error,
                );
            });
            return Ok(());
        }
        let Some(client) = self.shared.act(|state, events| {
            require_ready(state)?;
            // Re-verify that the identity was not evicted while `refresh_adapter()` ran unlocked.
            if state.address_of(command.peripheral_id) != Some(address.as_str()) {
                return Err(CommandDispatchError::InvalidRequest {
                    detail: "the peripheral ID was evicted before connect registered".to_owned(),
                });
            }
            // The adapter callback can retire the preflight snapshot before registration; surface
            // the same typed Permission / AdapterUnavailable terminal instead of InvalidState.
            if let Some(error) = state
                .adapter
                .as_ref()
                .and_then(adapter::connection_availability_error)
            {
                bleng_backend_kit::push_connect_failed(
                    events,
                    command.command_id,
                    command.connection_id,
                    error,
                );
                return Ok(None);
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
            Ok(Some(client))
        })?
        else {
            return Ok(());
        };
        let still_connecting = self.shared.act(|state, _events| {
            !state.disposed
                && state
                    .links
                    .get(&command.connection_id.value)
                    .is_some_and(|link| {
                        link.client == client && link.phase == LinkPhase::Connecting
                    })
        });
        if !still_connecting {
            return Ok(());
        }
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
                            Some(event_error(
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
                    bleng_backend_kit::push_disconnect_succeeded(
                        events,
                        command.command_id,
                        command.connection_id,
                    );
                    let mut actions = Vec::new();
                    state.retire_create_bond_for_link(
                        &link.address,
                        command.connection_id.value,
                        retirement,
                        events,
                        &mut actions,
                    );
                    return Ok((link.client, true, actions));
                }
                LinkPhase::Connected => {}
                LinkPhase::Disconnecting { .. } => {
                    return Err(invalid_state("the Android link is already disconnecting"));
                }
            }
            link.phase = LinkPhase::Disconnecting {
                command: command.command_id,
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
            Ok((client, false, Vec::new()))
        })?;
        let (client, closed_immediately, bond_actions) = client;
        if self.shared.lock().disposed {
            return Ok(());
        }
        if closed_immediately {
            jni_bridge::execute_actions(&self.shared, &bond_actions);
            jni_bridge::release_client(client);
            return Ok(());
        }
        jni_bridge::disconnect_gatt(&self.shared, client);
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
            return self.shared.act(|state, events| {
                if state.disposed {
                    return Ok(());
                }
                if state.pending_bonds.contains_key(&address) {
                    return Err(invalid_state(
                        "a bond request is already pending for this Android peer",
                    ));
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
                    return Ok(());
                }
                events.push(BleEvent::BondStateChanged {
                    command_id: Some(command),
                    connection_id: connection,
                    state: current.unwrap_or(BondState::None),
                });
                events.push(command_completed(command, None));
                Ok(())
            });
        }
        // Record the request first, then reconcile the receiver against it: watching follows the
        // pending set (level-triggered, under one gate), so a concurrent completion that empties the
        // set cannot unregister the receiver after this request registered it.
        let pin_token = self.shared.act(|state, _events| {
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
            BleCommand::StartScan(command) => self.start_scan(command),
            BleCommand::StopScan(command) => self.stop_scan(command),
            other => {
                let _cmd = self.lifetime.command_guard(&self.shared);
                match other {
                    BleCommand::Initialize(command) => self.initialize(command),
                    BleCommand::QueryDevices(command) => self.query_devices(command),
                    BleCommand::AdoptPlatform(command) => self.adopt_platform(command),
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
                    BleCommand::SetConnectionPriority(command) => {
                        self.set_connection_priority(command)
                    }
                    BleCommand::CreateBond(command) => self.create_bond(command),
                    BleCommand::RemoveBond(command) => self.remove_bond(command),
                    BleCommand::RefreshGattCache(command) => self.refresh_gatt_cache(command),
                    BleCommand::StartScan(_) | BleCommand::StopScan(_) => unreachable!(),
                }
            }
        }
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        let _cmd = self.lifetime.command_guard(&self.shared);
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
        if !self.shared.lock().disposed {
            jni_bridge::execute_actions(&self.shared, &actions);
        }
        Ok(outcome)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.lifetime.dispose(&self.shared, &self.timers)
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        self.shared
            .act(|state, _events| state.active_resource_counts())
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

pub(super) fn require_ready(state: &State) -> Result<(), CommandDispatchError> {
    if state.disposed {
        return Err(CommandDispatchError::Closed);
    }
    if !state.initialized {
        return Err(invalid_state("the Android backend is not initialized"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
