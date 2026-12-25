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

use std::sync::Arc;

use bleng_backend_kit::notifications::{self, PendingAccess};
use bleng_backend_kit::shared::Shared;
use bleng_core::{
    AdoptPlatformCommand, AdvertisementObservation, BackendCapabilities, BackendError,
    BackendEventIngressHandle, BleBackend, BleCommand, BleErrorCategory, BleEvent, BlePhy,
    BondState, CancelOperationRequest, CancelOutcome, CommandDispatchError, ConnectCommand,
    ConnectionState, ConnectionStateResult, CreateBondCommand, DeviceQueryKind, DisconnectCommand,
    DiscoverGattCommand, InitializeCommand, MtuCommand, MtuInfo, NotificationAction,
    NotificationMode, NotificationModeRequest, NotificationState, PeripheralId, PhyCommand,
    PhyInfo, PhyMask, Platform, QueryDevicesCommand, ReadCharacteristicCommand,
    ReadDescriptorCommand, ReadRssiCommand, RefreshGattCacheCommand, RemoveBondCommand,
    ScanStopReason, ScanStopResult, SetConnectionPriorityCommand, SetNotificationsCommand,
    StartScanCommand, StopScanCommand, WriteCharacteristicCommand, WriteDescriptorCommand,
};

pub use crate::model::{BLOCKED_PERIPHERAL_ID, REFUSING_PERIPHERAL_ID, SECOND_PERIPHERAL_ID};
use crate::model::{
    BLOCKED_SERVICE_UUID, BlockedOp, CCCD_NONE, FAKE_FLAKY_PERIPHERAL_ID, FAKE_MAX_MTU,
    FAKE_SERVICE_UUID, FLAKY_SERVICE_UUID, FakeLinkState, FakeState, REFUSING_SERVICE_UUID,
    SECOND_SERVICE_UUID, gatt_database, uuid,
};
#[cfg(test)]
use crate::model::{
    FAKE_CHARACTERISTIC_ID, FAKE_DESCRIPTOR_ID, FAKE_INITIAL_VALUE, FAKE_PERIPHERAL_ID,
};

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

    /// Parks the next `read_characteristic` command in `blocked` until `cancel_operation`,
    /// GATT invalidation, disconnection, or disposal releases it.
    pub fn hold_next_read(&self) {
        self.shared.act(|state, _events| {
            state.hold_next_read = true;
        });
    }
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn unsupported(operation: &str) -> CommandDispatchError {
    bleng_backend_kit::not_supported(&format!("the fake backend does not implement {operation}"))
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
                events.push(bleng_backend_kit::command_completed(
                    command.command_id,
                    None,
                ));
            } else {
                events.push(bleng_backend_kit::command_completed(
                    command.command_id,
                    Some(bleng_backend_kit::event_error(
                        BleErrorCategory::NotFound,
                        "the fake backend never allocated this platform identity",
                    )),
                ));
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
                    value: crate::model::FAKE_PERIPHERAL_ID,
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn connect(&self, command: ConnectCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            if command.auto_connect {
                return Err(bleng_backend_kit::not_supported(
                    "the dev fake cannot model a standing auto-connect link",
                ));
            }
            if state.links.contains_key(&command.connection_id.value)
                || state
                    .blocked
                    .values()
                    .any(|op| matches!(op, BlockedOp::Connect(id) if *id == command.connection_id))
            {
                return Err(bleng_backend_kit::invalid_state(
                    "connection id is already active",
                ));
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
                bleng_backend_kit::push_connect_failed(
                    events,
                    command.command_id,
                    command.connection_id,
                    bleng_backend_kit::event_error(
                        BleErrorCategory::Connection,
                        "the peer refused the connection",
                    ),
                );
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
                let (category, message) = match op {
                    BlockedOp::Connect(_) => (
                        BleErrorCategory::Cancelled,
                        "the pending connect was cancelled by disconnect",
                    ),
                    BlockedOp::Read(_) => (
                        BleErrorCategory::OperationAborted,
                        "the held read was aborted by disconnect",
                    ),
                };
                events.push(bleng_backend_kit::command_completed(
                    bleng_core::CommandId { value: cmd },
                    Some(bleng_backend_kit::event_error(category, message)),
                ));
            }
            bleng_backend_kit::push_disconnect_succeeded(
                events,
                command.command_id,
                command.connection_id,
            );
            Ok(())
        })
    }

    fn discover_gatt(&self, command: DiscoverGattCommand) -> Result<(), CommandDispatchError> {
        let database = gatt_database(command.connection_id.value, command.gatt_session_id.value);
        self.shared.act(|state, events| {
            state.require_open()?;
            let prev_session = {
                let link = state.require_link_mut(command.connection_id)?;
                link.clear_subscription();
                link.gatt_session.replace(command.gatt_session_id)
            };
            if let Some(prev) = prev_session {
                state.retire_held_reads(
                    command.connection_id,
                    Some(prev),
                    "the held read was aborted by GATT rediscovery",
                    events,
                );
            }
            events.push(BleEvent::GattDiscovered {
                command_id: command.command_id,
                database,
            });
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
                .unwrap_or_else(|| crate::model::FAKE_INITIAL_VALUE.to_vec());
            events.push(BleEvent::CharacteristicRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                gatt_session_id: command.gatt_session_id,
                characteristic_id: command.characteristic_id,
                value,
            });
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn read_descriptor(&self, command: ReadDescriptorCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let link = state.require_descriptor(
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                command.descriptor_id,
                "read descriptor",
            )?;
            let value = link
                .descriptor_values
                .get(&command.descriptor_id.value)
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn write_descriptor(
        &self,
        command: WriteDescriptorCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            state.require_descriptor(
                command.connection_id,
                command.gatt_session_id,
                command.characteristic_id,
                command.descriptor_id,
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
                        NotificationMode::Notification => crate::model::CCCD_NOTIFICATION,
                        NotificationMode::Indication => crate::model::CCCD_INDICATION,
                    };
                    link.subscription = Some(command.subscription_id);
                    link.descriptor_values
                        .insert(crate::model::FAKE_DESCRIPTOR_ID, value.to_vec());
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
                    events.push(bleng_backend_kit::command_completed(
                        command.command_id,
                        None,
                    ));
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn read_rssi(&self, command: ReadRssiCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            state.require_link(command.connection_id)?;
            events.push(BleEvent::RssiRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                rssi: crate::model::FAKE_RSSI,
            });
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn mtu(&self, command: MtuCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let link = state.require_link_mut(command.connection_id)?;
            let mtu = match command.request {
                Some(requested) => {
                    let negotiated = requested.min(FAKE_MAX_MTU);
                    link.mtu = negotiated;
                    negotiated
                }
                None => link.mtu,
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
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
            let link = state.require_link_mut(command.connection_id)?;
            let info = match command.request {
                Some(pref) => {
                    let negotiated = PhyInfo {
                        tx_phy: negotiate(pref.tx),
                        rx_phy: negotiate(pref.rx),
                    };
                    link.phy = negotiated;
                    negotiated
                }
                None => link.phy,
            };
            events.push(BleEvent::PhyRead {
                command_id: command.command_id,
                connection_id: command.connection_id,
                info,
            });
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn set_connection_priority(
        &self,
        command: SetConnectionPriorityCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            state.require_link(command.connection_id)?;
            let _ = command.priority;
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn create_bond(&self, command: CreateBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let peripheral_id = state.require_link(command.connection_id)?.peripheral_id;
            state.bonded.insert(peripheral_id);
            for bond_state in [BondState::Bonding, BondState::Bonded] {
                events.push(BleEvent::BondStateChanged {
                    command_id: Some(command.command_id),
                    connection_id: command.connection_id,
                    state: bond_state,
                });
            }
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn remove_bond(&self, command: RemoveBondCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let peripheral_id = state.require_link(command.connection_id)?.peripheral_id;
            state.bonded.remove(&peripheral_id);
            events.push(BleEvent::BondStateChanged {
                command_id: Some(command.command_id),
                connection_id: command.connection_id,
                state: BondState::None,
            });
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
            Ok(())
        })
    }

    fn refresh_gatt_cache(
        &self,
        command: RefreshGattCacheCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, events| {
            state.require_open()?;
            let session = {
                let link = state.require_link_mut(command.connection_id)?;
                link.clear_subscription();
                link.gatt_session.take()
            };
            if let Some(session) = session {
                state.retire_held_reads(
                    command.connection_id,
                    Some(session),
                    "the held read was aborted by GATT cache refresh",
                    events,
                );
                events.push(BleEvent::GattInvalidated {
                    connection_id: command.connection_id,
                    gatt_session_id: session,
                });
            }
            events.push(bleng_backend_kit::command_completed(
                command.command_id,
                None,
            ));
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
            let error = bleng_backend_kit::event_error(BleErrorCategory::Cancelled, message);
            match op {
                BlockedOp::Connect(connection_id) => bleng_backend_kit::push_connect_failed(
                    events,
                    request.target_command_id,
                    connection_id,
                    error,
                ),
                BlockedOp::Read(_) => events.push(bleng_backend_kit::command_completed(
                    request.target_command_id,
                    Some(error),
                )),
            }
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
