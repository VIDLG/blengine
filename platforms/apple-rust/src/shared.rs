//! The shared state, the CoreBluetooth delegate and the serialized per-link I/O lane.
//!
//! Commands and delegate callbacks meet here: both take the same mutex, mutate the same state and
//! collect canonical events, which are pushed to the ingress only after the mutex is released.
//!
//! GATT work is queued per link and driven one operation at a time. A single native callback is the
//! only terminal for the active operation, so a lost callback is made visible by the connection's
//! watchdog instead of leaving a caller waiting forever.

use std::sync::Arc;
use std::time::Duration;

use blehub::{
    AdvertisementObservation, BleErrorCategory, BleEvent, BleEventError, BluetoothUuid,
    ConnectionId, ConnectionState, ConnectionStateResult, GattCharacteristic, GattDatabase,
    GattDescriptor, GattService, GattSessionId, NotificationState, PeripheralId, ScanStopResult,
};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_bluetooth::{
    CBCentralManager, CBCentralManagerDelegate, CBCentralManagerRestoredStatePeripheralsKey,
    CBCharacteristic, CBCharacteristicWriteType, CBDescriptor, CBManager, CBPeripheral,
    CBPeripheralDelegate, CBService,
};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString,
};

use crate::mapper;
use crate::model::{
    CharacteristicDraft, Connection, ConnectionPhase, DescriptorDraft, DescriptorEntry, Discovery,
    DiscoveryStage, IoOperation, MAXIMUM_DISCOVERED_CHARACTERISTICS,
    MAXIMUM_DISCOVERED_DESCRIPTORS, MAXIMUM_DISCOVERED_SERVICES, ServiceDraft, State, Subscription,
    WatchdogKind, characteristic_is_client_configuration, retire_io,
    write_type_is_without_response,
};
use crate::native::NativeRetained;

/// The backend's shared state: [`blehub_backend::shared::Shared`] over this platform's `State`,
/// which is where the "mutate under the lock, deliver after it" rule lives.
pub(crate) type Shared = blehub_backend::shared::Shared<State>;

impl blehub_backend::shared::EventSink for State {
    fn ingress(&self) -> Option<Arc<blehub::BackendEventIngressHandle>> {
        self.ingress.clone()
    }
}

/// One backend's state, ready to share.
pub(crate) fn shared(io_timeout: Duration) -> Shared {
    Shared::new(State::new(io_timeout))
}

/// Expires one armed watchdog, if its token is still current.
///
/// The expiry is fail-closed, mirroring the Swift orchestration: the active operation reports a
/// timeout, queued work and any discovery report an abort/timeout, and the link is retired before
/// CoreBluetooth is asked to drop it, so a late callback cannot complete a new operation.
pub(crate) fn expire(shared: &Shared, connection_value: u64, token: u64) {
    let (peripheral, manager) = shared.act(|state, events| {
        let connection_id = ConnectionId {
            value: connection_value,
        };
        let Some(watchdog) = state
            .connection(connection_id)
            .and_then(|link| link.watchdog)
        else {
            return (None, None);
        };
        if watchdog.token != token {
            return (None, None);
        }
        state.cancel_watchdog(connection_id);
        let timeout = mapper::event_error(
            BleErrorCategory::Timeout,
            None,
            "the Apple GATT operation watchdog expired",
        );
        let aborted = mapper::event_error(
            BleErrorCategory::OperationAborted,
            None,
            "the Apple link retired a queued operation after its watchdog expired",
        );
        if let Some(discovery) = state
            .discovery
            .take()
            .filter(|discovery| discovery.connection == connection_id)
        {
            let error = if matches!(watchdog.kind, WatchdogKind::Discovery) {
                timeout.clone()
            } else {
                aborted.clone()
            };
            events.push(command_completed(discovery.command, Some(error)));
        }
        let Some(connection) = state.connection_mut(connection_id) else {
            return (None, None);
        };
        if let WatchdogKind::WriteCapacity(command) = watchdog.kind
            && connection
                .queue
                .front()
                .is_some_and(|operation| operation.command() == command)
        {
            connection.queue.pop_front();
            events.push(command_completed(command, Some(timeout.clone())));
        }
        retire_io(connection, &timeout, &aborted, events);
        connection.subscriptions.clear();
        connection.phase = ConnectionPhase::Retiring;
        let peripheral_id = connection.peripheral_id;
        (state.peripheral_owned(peripheral_id), state.manager.clone())
    });
    if let (Some(manager), Some(peripheral)) = (manager, peripheral) {
        unsafe {
            peripheral.as_ref().setDelegate(None);
            manager
                .as_ref()
                .cancelPeripheralConnection(peripheral.as_ref());
        }
    }
}

pub(crate) use blehub_backend::command_completed;

pub(crate) fn identifier_of(peripheral: &CBPeripheral) -> String {
    let uuid = unsafe { peripheral.identifier() };
    mapper::ns_uuid_string(&uuid)
}

/// The Apple scan predicate.
///
/// CoreBluetooth already applied the native service filter, so a non-empty `service_uuids` is not
/// re-checked against the advertised payload: an overflow advertisement can omit the service even
/// though it matched. The predicates themselves live in `blehub-backend`, so this backend and the
/// Android one cannot disagree about a name prefix or an absent RSSI.
pub(crate) fn matches_options(
    options: &blehub::ScanOptions,
    observation: &AdvertisementObservation,
) -> bool {
    blehub_backend::scan::matches(
        options,
        blehub_backend::scan::Facts {
            local_name: observation.local_name.as_deref(),
            rssi: observation.rssi,
            manufacturer_data: &observation.manufacturer_data,
        },
    )
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = AnyThread]
    #[ivars = Arc<Shared>]
    pub(crate) struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl CBCentralManagerDelegate for Delegate {
        #[unsafe(method(centralManagerDidUpdateState:))]
        fn central_manager_did_update_state(&self, central: &CBCentralManager) {
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                if state.disposed {
                    return;
                }
                let code = unsafe { central.state() };
                let authorization = unsafe { CBManager::authorization_class() };
                let snapshot = mapper::adapter_snapshot(code, authorization);
                state.adapter = snapshot.clone();
                let init_command = state.init_command.take();
                events.push(BleEvent::AdapterSnapshotChanged {
                    command_id: init_command,
                    snapshot,
                });
                if let Some(command) = init_command {
                    events.push(command_completed(command, None));
                }
                let Some(error) = mapper::availability_error(code, authorization, "scan") else {
                    return;
                };
                if let Some(scan) = state.scan.take() {
                    state.last_stopped_scan = Some(scan.id);
                    events.push(BleEvent::ScanStopped {
                        scan_id: scan.id,
                        result: ScanStopResult::Err {
                            error: error.clone(),
                        },
                    });
                }
                let connection_ids: Vec<u64> = state.connections.keys().copied().collect();
                for id in connection_ids {
                    let connection_id = ConnectionId { value: id };
                    if let Some(discovery) = state
                        .discovery
                        .take()
                        .filter(|discovery| discovery.connection == connection_id)
                    {
                        events.push(command_completed(discovery.command, Some(error.clone())));
                    }
                    let Some(mut connection) = state.remove_connection(connection_id) else {
                        continue;
                    };
                    let link_error = mapper::connection_error(
                        None,
                        "the CoreBluetooth adapter became unavailable during the link",
                    );
                    retire_io(&mut connection, &link_error, &link_error, events);
                    events.push(BleEvent::ConnectionStateChanged {
                        command_id: None,
                        connection_id,
                        result: ConnectionStateResult::Err {
                            error: link_error,
                        },
                    });
                }
            });
        }

        #[unsafe(method(centralManager:willRestoreState:))]
        fn central_manager_will_restore_state(
            &self,
            _central: &CBCentralManager,
            dict: &NSDictionary<NSString, objc2::runtime::AnyObject>,
        ) {
            let Some(restored) =
                dict.objectForKey(unsafe { CBCentralManagerRestoredStatePeripheralsKey })
            else {
                return;
            };
            let restored: Retained<NSArray<CBPeripheral>> =
                unsafe { Retained::cast_unchecked(restored) };
            let shared = self.ivars().clone();
            shared.act(|state, _events| {
                for peripheral in restored {
                    let identifier = identifier_of(&peripheral);
                    let _ = state.retain_peripheral(&identifier, &peripheral);
                }
            });
        }

        #[unsafe(method(centralManager:didDiscoverPeripheral:advertisementData:RSSI:))]
        fn central_manager_did_discover(
            &self,
            _central: &CBCentralManager,
            peripheral: &CBPeripheral,
            advertisement_data: &NSDictionary<NSString, objc2::runtime::AnyObject>,
            rssi: &NSNumber,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(scan) = state.scan.as_ref() else {
                    return;
                };
                let scan_id = scan.id;
                let options = scan.options.clone();
                let provisional = mapper::advertisement(
                    scan_id,
                    PeripheralId { value: 0 },
                    advertisement_data,
                    rssi,
                );
                if !matches_options(&options, &provisional) {
                    return;
                }
                let Some(peripheral_id) = state.retain_peripheral(&identifier, peripheral) else {
                    return;
                };
                events.push(BleEvent::AdvertisementObserved {
                    advertisement: AdvertisementObservation {
                        peripheral_id,
                        ..provisional
                    },
                });
            });
        }

        #[unsafe(method(centralManager:didConnectPeripheral:))]
        fn central_manager_did_connect(
            &self,
            central: &CBCentralManager,
            peripheral: &CBPeripheral,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let Some(connection) = state.connection_mut(connection_id) else {
                    return;
                };
                match connection.phase {
                    ConnectionPhase::Connecting => {
                        connection.phase = ConnectionPhase::Connected;
                        let command = connection.connect_command;
                        unsafe {
                            peripheral.setDelegate(Some(ProtocolObject::from_ref(self)));
                        }
                        events.push(BleEvent::ConnectionStateChanged {
                            command_id: Some(command),
                            connection_id,
                            result: ConnectionStateResult::Ok {
                                state: ConnectionState::Connected,
                            },
                        });
                        events.push(command_completed(command, None));
                    }
                    ConnectionPhase::Disconnecting { .. } => {
                        // The link completed while it was being retired: cancel it again so the
                        // other side does not keep a link this backend already dropped.
                        unsafe { central.cancelPeripheralConnection(peripheral) };
                    }
                    ConnectionPhase::Retiring | ConnectionPhase::Connected => {}
                }
            });
        }

        #[unsafe(method(centralManager:didFailToConnectPeripheral:error:))]
        fn central_manager_did_fail_to_connect(
            &self,
            _central: &CBCentralManager,
            peripheral: &CBPeripheral,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let Some(mut connection) = state.remove_connection(connection_id) else {
                    return;
                };
                let failure = mapper::connection_error(
                    error,
                    "CoreBluetooth failed to connect to the peripheral",
                );
                retire_io(&mut connection, &failure, &failure, events);
                push_connect_failure(&connection, failure, events);
            });
        }

        #[unsafe(method(centralManager:didDisconnectPeripheral:error:))]
        fn central_manager_did_disconnect(
            &self,
            _central: &CBCentralManager,
            peripheral: &CBPeripheral,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            unsafe { peripheral.setDelegate(None) };
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                if let Some(discovery) = state
                    .discovery
                    .take()
                    .filter(|discovery| discovery.connection == connection_id)
                {
                    let discovery_error = mapper::gatt_error(
                        error,
                        "the CoreBluetooth connection ended during GATT discovery",
                    );
                    events.push(command_completed(discovery.command, Some(discovery_error)));
                }
                let Some(mut connection) = state.remove_connection(connection_id) else {
                    return;
                };
                let link_error = mapper::connection_error(
                    error,
                    "the CoreBluetooth connection ended during native activity",
                );
                let aborted = mapper::event_error(
                    BleErrorCategory::OperationAborted,
                    None,
                    "the CoreBluetooth connection ended and retired a pending operation",
                );
                retire_io(&mut connection, &link_error, &aborted, events);
                match connection.phase {
                    ConnectionPhase::Connecting => {
                        push_connect_failure(&connection, link_error, events);
                    }
                    ConnectionPhase::Connected | ConnectionPhase::Retiring => {
                        if error.is_some() && !matches!(connection.phase, ConnectionPhase::Retiring)
                        {
                            events.push(BleEvent::ConnectionStateChanged {
                                command_id: None,
                                connection_id,
                                result: ConnectionStateResult::Err {
                                    error: link_error,
                                },
                            });
                        } else {
                            events.push(BleEvent::ConnectionStateChanged {
                                command_id: None,
                                connection_id,
                                result: ConnectionStateResult::Ok {
                                    state: ConnectionState::Disconnected,
                                },
                            });
                        }
                    }
                    ConnectionPhase::Disconnecting {
                        command,
                        pending_connect,
                    } => {
                        if pending_connect {
                            events.push(command_completed(
                                connection.connect_command,
                                Some(mapper::cancelled_error(
                                    "the pending CoreBluetooth connect was cancelled by disconnect",
                                )),
                            ));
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
                }
            });
        }
    }

    unsafe impl CBPeripheralDelegate for Delegate {
        #[unsafe(method(peripheral:didDiscoverServices:))]
        fn peripheral_did_discover_services(
            &self,
            peripheral: &CBPeripheral,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let Some(discovery) = state.discovery.take() else {
                    return;
                };
                if discovery.connection != connection_id
                    || !matches!(discovery.stage, DiscoveryStage::Services)
                {
                    state.discovery = Some(discovery);
                    return;
                }
                let mut discovery = discovery;
                if let Some(error) = error {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::gatt_error(
                            Some(error),
                            "CoreBluetooth service discovery failed",
                        )),
                    ));
                    return;
                }
                let Some(services) = (unsafe { peripheral.services() }) else {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::internal_error(
                            "CoreBluetooth service discovery returned no service collection",
                        )),
                    ));
                    return;
                };
                if services.len() > MAXIMUM_DISCOVERED_SERVICES {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::internal_error(
                            "CoreBluetooth returned more services than this backend accepts",
                        )),
                    ));
                    return;
                }
                for service in &*services {
                    let Some(value) = state.allocate_attribute_id() else {
                        state.cancel_watchdog(connection_id);
                        events.push(command_completed(
                            discovery.command,
                            Some(mapper::internal_error("Apple attribute id space is exhausted")),
                        ));
                        return;
                    };
                    let native_uuid = unsafe { service.UUID() };
                    let uuid = mapper::canonical_uuid(&native_uuid);
                    let primary = unsafe { service.isPrimary() };
                    discovery.services.push(ServiceDraft {
                        id: blehub::GattServiceId { value },
                        uuid,
                        primary,
                        native: NativeRetained(service),
                        characteristics: Vec::new(),
                    });
                }
                if discovery.services.is_empty() {
                    finish_discovery(discovery, state, events);
                    return;
                }
                discovery.stage = DiscoveryStage::Characteristics { service: 0 };
                state.discovery = Some(discovery);
                drive_discovery(state, peripheral);
            });
        }

        #[unsafe(method(peripheral:didDiscoverCharacteristicsForService:error:))]
        fn peripheral_did_discover_characteristics(
            &self,
            peripheral: &CBPeripheral,
            service: &CBService,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let Some(mut discovery) = state.discovery.take() else {
                    return;
                };
                let DiscoveryStage::Characteristics { service: index } = discovery.stage else {
                    state.discovery = Some(discovery);
                    return;
                };
                if discovery.connection != connection_id {
                    state.discovery = Some(discovery);
                    return;
                }
                let Some(draft) = discovery.services.get(index) else {
                    state.discovery = Some(discovery);
                    return;
                };
                if !std::ptr::eq(draft.native.as_ref() as *const CBService, service) {
                    state.discovery = Some(discovery);
                    return;
                }
                if let Some(error) = error {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::gatt_error(
                            Some(error),
                            "CoreBluetooth characteristic discovery failed",
                        )),
                    ));
                    return;
                }
                let Some(characteristics) = (unsafe { service.characteristics() }) else {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::internal_error(
                            "CoreBluetooth characteristic discovery returned no collection",
                        )),
                    ));
                    return;
                };
                let total = discovery.characteristic_count + characteristics.len();
                if total > MAXIMUM_DISCOVERED_CHARACTERISTICS {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::internal_error(
                            "CoreBluetooth returned more characteristics than this backend accepts",
                        )),
                    ));
                    return;
                }
                discovery.characteristic_count = total;
                let mut drafts = Vec::with_capacity(characteristics.len());
                for characteristic in &*characteristics {
                    let Some(value) = state.allocate_attribute_id() else {
                        state.cancel_watchdog(connection_id);
                        events.push(command_completed(
                            discovery.command,
                            Some(mapper::internal_error("Apple attribute id space is exhausted")),
                        ));
                        return;
                    };
                    let native_uuid = unsafe { characteristic.UUID() };
                    let uuid = mapper::canonical_uuid(&native_uuid);
                    let properties = mapper::properties(unsafe { characteristic.properties() });
                    drafts.push(CharacteristicDraft {
                        id: blehub::GattCharacteristicId { value },
                        uuid,
                        properties,
                        native: NativeRetained(characteristic),
                        descriptors: Vec::new(),
                    });
                }
                let empty = drafts.is_empty();
                if let Some(service) = discovery.services.get_mut(index) {
                    service.characteristics = drafts;
                }
                if empty {
                    advance_after_characteristics(&mut discovery, index);
                } else {
                    discovery.stage = DiscoveryStage::Descriptors {
                        service: index,
                        characteristic: 0,
                    };
                }
                let complete = matches!(discovery.stage, DiscoveryStage::Services);
                state.discovery = Some(discovery);
                if complete {
                    if let Some(discovery) = state.discovery.take() {
                        finish_discovery(discovery, state, events);
                    }
                } else {
                    drive_discovery(state, peripheral);
                }
            });
        }

        #[unsafe(method(peripheral:didDiscoverDescriptorsForCharacteristic:error:))]
        fn peripheral_did_discover_descriptors(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let Some(mut discovery) = state.discovery.take() else {
                    return;
                };
                let DiscoveryStage::Descriptors {
                    service: service_index,
                    characteristic: characteristic_index,
                } = discovery.stage
                else {
                    state.discovery = Some(discovery);
                    return;
                };
                if discovery.connection != connection_id {
                    state.discovery = Some(discovery);
                    return;
                }
                let expected = discovery
                    .services
                    .get(service_index)
                    .and_then(|service| service.characteristics.get(characteristic_index));
                let Some(expected) = expected else {
                    state.discovery = Some(discovery);
                    return;
                };
                if !std::ptr::eq(
                    expected.native.as_ref() as *const CBCharacteristic,
                    characteristic,
                ) {
                    state.discovery = Some(discovery);
                    return;
                }
                if let Some(error) = error {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::gatt_error(
                            Some(error),
                            "CoreBluetooth descriptor discovery failed",
                        )),
                    ));
                    return;
                }
                let Some(descriptors) = (unsafe { characteristic.descriptors() }) else {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::internal_error(
                            "CoreBluetooth descriptor discovery returned no collection",
                        )),
                    ));
                    return;
                };
                let total = discovery.descriptor_count + descriptors.len();
                if total > MAXIMUM_DISCOVERED_DESCRIPTORS {
                    state.cancel_watchdog(connection_id);
                    events.push(command_completed(
                        discovery.command,
                        Some(mapper::internal_error(
                            "CoreBluetooth returned more descriptors than this backend accepts",
                        )),
                    ));
                    return;
                }
                discovery.descriptor_count = total;
                let mut drafts = Vec::with_capacity(descriptors.len());
                for descriptor in &*descriptors {
                    let Some(value) = state.allocate_attribute_id() else {
                        state.cancel_watchdog(connection_id);
                        events.push(command_completed(
                            discovery.command,
                            Some(mapper::internal_error("Apple attribute id space is exhausted")),
                        ));
                        return;
                    };
                    let native_uuid = unsafe { descriptor.UUID() };
                    let uuid = mapper::canonical_uuid(&native_uuid);
                    drafts.push(DescriptorDraft {
                        id: blehub::GattDescriptorId { value },
                        uuid,
                        native: NativeRetained(descriptor),
                    });
                }
                if let Some(service) = discovery.services.get_mut(service_index)
                    && let Some(characteristic) =
                        service.characteristics.get_mut(characteristic_index)
                {
                    characteristic.descriptors = drafts;
                }
                let next_characteristic = characteristic_index + 1;
                let has_more = discovery
                    .services
                    .get(service_index)
                    .is_some_and(|service| service.characteristics.len() > next_characteristic);
                if has_more {
                    discovery.stage = DiscoveryStage::Descriptors {
                        service: service_index,
                        characteristic: next_characteristic,
                    };
                    state.discovery = Some(discovery);
                    drive_discovery(state, peripheral);
                    return;
                }
                advance_after_characteristics(&mut discovery, service_index);
                let complete = matches!(discovery.stage, DiscoveryStage::Services);
                state.discovery = Some(discovery);
                if complete {
                    if let Some(discovery) = state.discovery.take() {
                        finish_discovery(discovery, state, events);
                    }
                } else {
                    drive_discovery(state, peripheral);
                }
            });
        }

        #[unsafe(method(peripheral:didUpdateValueForCharacteristic:error:))]
        fn peripheral_did_update_value(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let (characteristic_id, session) = {
                    let Some(connection) = state.connection(connection_id) else {
                        return;
                    };
                    let Some(characteristic_id) = connection.characteristic_id(characteristic) else {
                        return;
                    };
                    (characteristic_id, connection.gatt_session)
                };
                let read = take_active_for(state, connection_id, |operation| {
                    matches!(
                        operation,
                        IoOperation::Read {
                            characteristic_id: expected,
                            ..
                        } if *expected == characteristic_id
                    )
                });
                if let Some(operation) = read {
                    let command = operation.command();
                    if let Some(error) = error {
                        events.push(command_completed(
                            command,
                            Some(mapper::gatt_error(
                                Some(error),
                                "CoreBluetooth characteristic value update failed",
                            )),
                        ));
                    } else {
                        let value = unsafe { characteristic.value() }
                            .map(|data| data.to_vec())
                            .unwrap_or_default();
                        events.push(BleEvent::CharacteristicRead {
                            command_id: command,
                            connection_id,
                            gatt_session_id: session.unwrap_or(GattSessionId { value: 0 }),
                            characteristic_id,
                            value,
                        });
                        events.push(command_completed(command, None));
                    }
                    drive_io(state, connection_id, events);
                    return;
                }
                let Some(connection) = state.connection(connection_id) else {
                    return;
                };
                let Some(subscription) = connection.subscriptions.get(&characteristic_id) else {
                    return;
                };
                let Some(session) = connection.gatt_session else {
                    return;
                };
                let subscription = subscription.id;
                let value = unsafe { characteristic.value() }
                    .map(|data| data.to_vec())
                    .unwrap_or_default();
                events.push(BleEvent::NotificationReceived {
                    connection_id,
                    gatt_session_id: session,
                    subscription_id: subscription,
                    characteristic_id,
                    value,
                });
            });
        }

        #[unsafe(method(peripheral:didWriteValueForCharacteristic:error:))]
        fn peripheral_did_write_value(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let (characteristic_id, session) = {
                    let Some(connection) = state.connection(connection_id) else {
                        return;
                    };
                    let Some(characteristic_id) = connection.characteristic_id(characteristic) else {
                        return;
                    };
                    (characteristic_id, connection.gatt_session)
                };
                let write = take_active_for(state, connection_id, |operation| {
                    matches!(
                        operation,
                        IoOperation::Write {
                            characteristic_id: expected,
                            ..
                        } if *expected == characteristic_id
                    )
                });
                let Some(operation) = write else {
                    return;
                };
                let command = operation.command();
                if let Some(error) = error {
                    events.push(command_completed(
                        command,
                        Some(mapper::gatt_error(
                            Some(error),
                            "CoreBluetooth characteristic write with response failed",
                        )),
                    ));
                } else {
                    events.push(BleEvent::CharacteristicWritten {
                        command_id: command,
                        connection_id,
                        gatt_session_id: session.unwrap_or(GattSessionId { value: 0 }),
                        characteristic_id,
                    });
                    events.push(command_completed(command, None));
                }
                drive_io(state, connection_id, events);
            });
        }

        #[unsafe(method(peripheral:didUpdateNotificationStateForCharacteristic:error:))]
        fn peripheral_did_update_notification_state(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let (characteristic_id, session) = {
                    let Some(connection) = state.connection(connection_id) else {
                        return;
                    };
                    let Some(characteristic_id) = connection.characteristic_id(characteristic) else {
                        return;
                    };
                    (characteristic_id, connection.gatt_session)
                };
                let operation = take_active_for(state, connection_id, |operation| {
                    matches!(
                        operation,
                        IoOperation::SetNotifications {
                            characteristic_id: expected,
                            ..
                        } if *expected == characteristic_id
                    )
                });
                let Some(operation) = operation else {
                    return;
                };
                let IoOperation::SetNotifications {
                    command,
                    mode,
                    ..
                } = operation
                else {
                    return;
                };
                let session = session.unwrap_or(GattSessionId { value: 0 });
                if let Some(error) = error {
                    events.push(command_completed(
                        command.command_id,
                        Some(mapper::gatt_error(
                            Some(error),
                            "CoreBluetooth notification state update failed",
                        )),
                    ));
                    drive_io(state, connection_id, events);
                    return;
                }
                let is_notifying = unsafe { characteristic.isNotifying() };
                let notification_state = if is_notifying {
                    let mode = mode.unwrap_or(blehub::NotificationMode::Notification);
                    if let Some(connection) = state.connection_mut(connection_id) {
                        connection.subscriptions.insert(
                            characteristic_id,
                            Subscription {
                                id: command.subscription_id,
                                mode,
                            },
                        );
                    }
                    NotificationState::Enabled {
                        actual_mode: Some(mode),
                    }
                } else {
                    if let Some(connection) = state.connection_mut(connection_id) {
                        connection.subscriptions.remove(&characteristic_id);
                    }
                    NotificationState::Disabled
                };
                events.push(BleEvent::NotificationStateChanged {
                    command_id: command.command_id,
                    connection_id,
                    gatt_session_id: session,
                    subscription_id: command.subscription_id,
                    characteristic_id,
                    state: notification_state,
                });
                events.push(command_completed(command.command_id, None));
                drive_io(state, connection_id, events);
            });
        }

        #[unsafe(method(peripheral:didUpdateValueForDescriptor:error:))]
        fn peripheral_did_update_descriptor_value(
            &self,
            peripheral: &CBPeripheral,
            descriptor: &CBDescriptor,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let (descriptor_id, session, characteristic_id) = {
                    let Some(connection) = state.connection(connection_id) else {
                        return;
                    };
                    let Some(descriptor_id) = connection.descriptor_id(descriptor) else {
                        return;
                    };
                    let Some(entry) = connection.descriptors.get(&descriptor_id) else {
                        return;
                    };
                    (descriptor_id, connection.gatt_session, entry.characteristic)
                };
                let operation = take_active_for(state, connection_id, |operation| {
                    matches!(
                        operation,
                        IoOperation::ReadDescriptor { descriptor_id: expected, .. }
                            if *expected == descriptor_id
                    )
                });
                let Some(operation) = operation else {
                    return;
                };
                let command = operation.command();
                if let Some(error) = error {
                    events.push(command_completed(
                        command,
                        Some(mapper::gatt_error(
                            Some(error),
                            "CoreBluetooth descriptor value update failed",
                        )),
                    ));
                    drive_io(state, connection_id, events);
                    return;
                }
                let value = unsafe { descriptor.value() };
                match mapper::descriptor_value_bytes(value.as_deref()) {
                    Some(value) => {
                        events.push(BleEvent::DescriptorRead {
                            command_id: command,
                            connection_id,
                            gatt_session_id: session.unwrap_or(GattSessionId { value: 0 }),
                            characteristic_id,
                            descriptor_id,
                            value,
                        });
                        events.push(command_completed(command, None));
                    }
                    None => events.push(command_completed(
                        command,
                        Some(mapper::gatt_error(
                            None,
                            "CoreBluetooth returned a descriptor value this backend cannot encode",
                        )),
                    )),
                }
                drive_io(state, connection_id, events);
            });
        }

        #[unsafe(method(peripheral:didWriteValueForDescriptor:error:))]
        fn peripheral_did_write_descriptor_value(
            &self,
            peripheral: &CBPeripheral,
            descriptor: &CBDescriptor,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let (descriptor_id, session, characteristic_id) = {
                    let Some(connection) = state.connection(connection_id) else {
                        return;
                    };
                    let Some(descriptor_id) = connection.descriptor_id(descriptor) else {
                        return;
                    };
                    let Some(entry) = connection.descriptors.get(&descriptor_id) else {
                        return;
                    };
                    (descriptor_id, connection.gatt_session, entry.characteristic)
                };
                let operation = take_active_for(state, connection_id, |operation| {
                    matches!(
                        operation,
                        IoOperation::WriteDescriptor { descriptor_id: expected, .. }
                            if *expected == descriptor_id
                    )
                });
                let Some(operation) = operation else {
                    return;
                };
                let command = operation.command();
                if let Some(error) = error {
                    events.push(command_completed(
                        command,
                        Some(mapper::gatt_error(
                            Some(error),
                            "CoreBluetooth descriptor write with response failed",
                        )),
                    ));
                } else {
                    events.push(BleEvent::DescriptorWritten {
                        command_id: command,
                        connection_id,
                        gatt_session_id: session.unwrap_or(GattSessionId { value: 0 }),
                        characteristic_id,
                        descriptor_id,
                    });
                    events.push(command_completed(command, None));
                }
                drive_io(state, connection_id, events);
            });
        }

        #[unsafe(method(peripheral:didReadRSSI:error:))]
        fn peripheral_did_read_rssi(
            &self,
            peripheral: &CBPeripheral,
            rssi: &NSNumber,
            error: Option<&NSError>,
        ) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let operation = take_active_for(state, connection_id, |operation| {
                    matches!(operation, IoOperation::Rssi { .. })
                });
                let Some(operation) = operation else {
                    return;
                };
                let command = operation.command();
                if let Some(error) = error {
                    events.push(command_completed(
                        command,
                        Some(mapper::gatt_error(
                            Some(error),
                            "CoreBluetooth RSSI read failed",
                        )),
                    ));
                } else {
                    events.push(BleEvent::RssiRead {
                        command_id: command,
                        connection_id,
                        rssi: rssi.as_i16(),
                    });
                    events.push(command_completed(command, None));
                }
                drive_io(state, connection_id, events);
            });
        }

        #[unsafe(method(peripheralIsReadyToSendWriteWithoutResponse:))]
        fn peripheral_is_ready(&self, peripheral: &CBPeripheral) {
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                {
                    let Some(connection) = state.connection_mut(connection_id) else {
                        return;
                    };
                    if !connection.waiting_for_capacity {
                        return;
                    }
                    connection.waiting_for_capacity = false;
                }
                state.cancel_watchdog(connection_id);
                drive_io(state, connection_id, events);
            });
        }

        #[unsafe(method(peripheral:didModifyServices:))]
        fn peripheral_did_modify_services(
            &self,
            peripheral: &CBPeripheral,
            invalidated_services: &NSArray<CBService>,
        ) {
            if invalidated_services.count() == 0 {
                return;
            }
            let identifier = identifier_of(peripheral);
            let shared = self.ivars().clone();
            shared.act(|state, events| {
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let invalidation = mapper::gatt_error(
                    None,
                    "CoreBluetooth invalidated services during GATT activity",
                );
                if let Some(discovery) = state
                    .discovery
                    .take()
                    .filter(|discovery| discovery.connection == connection_id)
                {
                    events.push(command_completed(
                        discovery.command,
                        Some(invalidation.clone()),
                    ));
                }
                if let Some(connection) = state.connection_mut(connection_id) {
                    retire_io(connection, &invalidation, &invalidation, events);
                    connection.characteristics.clear();
                    connection.descriptors.clear();
                    connection.subscriptions.clear();
                    connection.gatt_session = None;
                }
            });
        }
    }
);

impl Delegate {
    pub(crate) fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shared);
        unsafe { msg_send![super(this), init] }
    }
}

/// Takes the active operation when it is the one the native callback terminates.
fn take_active_for(
    state: &mut State,
    connection_id: ConnectionId,
    predicate: impl Fn(&IoOperation) -> bool,
) -> Option<IoOperation> {
    let matches = state
        .connection(connection_id)
        .and_then(|connection| connection.active.as_ref())
        .is_some_and(predicate);
    if !matches {
        return None;
    }
    state.cancel_watchdog(connection_id);
    state
        .connection_mut(connection_id)
        .and_then(|connection| connection.active.take())
}

fn push_connect_failure(connection: &Connection, error: BleEventError, events: &mut Vec<BleEvent>) {
    events.push(BleEvent::ConnectionStateChanged {
        command_id: Some(connection.connect_command),
        connection_id: connection.id,
        result: ConnectionStateResult::Err {
            error: error.clone(),
        },
    });
    events.push(command_completed(connection.connect_command, Some(error)));
    if let ConnectionPhase::Disconnecting {
        command,
        pending_connect: true,
    } = connection.phase
    {
        events.push(BleEvent::ConnectionStateChanged {
            command_id: Some(command),
            connection_id: connection.id,
            result: ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        });
        events.push(command_completed(command, None));
    }
}

/// Drives one link's serialized GATT lane until it blocks on a native callback or runs dry.
pub(crate) fn drive_io(state: &mut State, connection_id: ConnectionId, events: &mut Vec<BleEvent>) {
    loop {
        let (connected, lane_is_free) = match state.connection(connection_id) {
            Some(connection) => (
                matches!(connection.phase, ConnectionPhase::Connected),
                connection.lane_is_free(),
            ),
            None => return,
        };
        if !connected || !lane_is_free {
            return;
        }
        let Some(operation) = state
            .connection_mut(connection_id)
            .and_then(|connection| connection.queue.pop_front())
        else {
            return;
        };
        let peripheral_id = match state.connection(connection_id) {
            Some(connection) => connection.peripheral_id,
            None => return,
        };
        let Some(peripheral) = state.peripheral_owned(peripheral_id) else {
            events.push(command_completed(
                operation.command(),
                Some(mapper::internal_error(
                    "the link's native peripheral is missing",
                )),
            ));
            continue;
        };

        let without_response = matches!(
            &operation,
            IoOperation::Write { command, .. } if write_type_is_without_response(command)
        );
        if without_response && !unsafe { peripheral.as_ref().canSendWriteWithoutResponse() } {
            let command = operation.command();
            if let Some(connection) = state.connection_mut(connection_id) {
                connection.queue.push_front(operation);
                connection.waiting_for_capacity = true;
            }
            state.arm_watchdog(connection_id, WatchdogKind::WriteCapacity(command));
            return;
        }

        if without_response {
            if let IoOperation::Write {
                command,
                characteristic,
                ..
            } = &operation
            {
                let data = NSData::with_bytes(&command.value);
                unsafe {
                    peripheral.as_ref().writeValue_forCharacteristic_type(
                        &data,
                        characteristic.as_ref(),
                        CBCharacteristicWriteType::WithoutResponse,
                    )
                };
                events.push(BleEvent::CharacteristicWritten {
                    command_id: command.command_id,
                    connection_id,
                    gatt_session_id: command.gatt_session_id,
                    characteristic_id: command.characteristic_id,
                });
                events.push(command_completed(command.command_id, None));
            }
            if let Some(connection) = state.connection_mut(connection_id) {
                connection.waiting_for_capacity = false;
            }
            continue;
        }

        // One active operation; the watchdog covers its callback.
        if let Some(connection) = state.connection_mut(connection_id) {
            connection.waiting_for_capacity = false;
            connection.active = Some(operation);
        }
        state.arm_watchdog(connection_id, WatchdogKind::Io);
        let Some(active) = state
            .connection(connection_id)
            .and_then(|connection| connection.active.as_ref())
        else {
            return;
        };
        match active {
            IoOperation::Read { characteristic, .. } => unsafe {
                peripheral
                    .as_ref()
                    .readValueForCharacteristic(characteristic.as_ref())
            },
            IoOperation::Write {
                command,
                characteristic,
                ..
            } => {
                let data = NSData::with_bytes(&command.value);
                unsafe {
                    peripheral.as_ref().writeValue_forCharacteristic_type(
                        &data,
                        characteristic.as_ref(),
                        CBCharacteristicWriteType::WithResponse,
                    )
                };
            }
            IoOperation::ReadDescriptor { descriptor, .. } => unsafe {
                peripheral
                    .as_ref()
                    .readValueForDescriptor(descriptor.as_ref())
            },
            IoOperation::WriteDescriptor {
                command,
                descriptor,
                ..
            } => {
                let data = NSData::with_bytes(&command.value);
                unsafe {
                    peripheral
                        .as_ref()
                        .writeValue_forDescriptor(&data, descriptor.as_ref())
                };
            }
            IoOperation::Rssi { .. } => unsafe { peripheral.as_ref().readRSSI() },
            IoOperation::SetNotifications {
                characteristic,
                enable,
                ..
            } => unsafe {
                peripheral
                    .as_ref()
                    .setNotifyValue_forCharacteristic(*enable, characteristic.as_ref())
            },
        }
        return;
    }
}

fn drive_discovery(state: &mut State, peripheral: &CBPeripheral) {
    let Some(discovery) = state.discovery.as_ref() else {
        return;
    };
    match discovery.stage {
        DiscoveryStage::Services => {}
        DiscoveryStage::Characteristics { service } => {
            if let Some(draft) = discovery.services.get(service) {
                unsafe {
                    peripheral.discoverCharacteristics_forService(None, draft.native.as_ref())
                };
            }
        }
        DiscoveryStage::Descriptors {
            service,
            characteristic,
        } => {
            if let Some(draft) = discovery
                .services
                .get(service)
                .and_then(|service| service.characteristics.get(characteristic))
            {
                unsafe { peripheral.discoverDescriptorsForCharacteristic(draft.native.as_ref()) };
            }
        }
    }
}

/// Moves the stage to the next service, or back to `Services` to mean "discovery is complete".
fn advance_after_characteristics(discovery: &mut Discovery, completed_service: usize) {
    let next = completed_service + 1;
    if discovery.services.len() > next {
        discovery.stage = DiscoveryStage::Characteristics { service: next };
    } else {
        discovery.stage = DiscoveryStage::Services;
    }
}

fn finish_discovery(discovery: Discovery, state: &mut State, events: &mut Vec<BleEvent>) {
    state.cancel_watchdog(discovery.connection);
    let Some(connection) = state.connection_mut(discovery.connection) else {
        return;
    };
    connection.gatt_session = Some(discovery.gatt_session);
    connection.characteristics.clear();
    connection.descriptors.clear();
    connection.subscriptions.clear();
    let mut services = Vec::with_capacity(discovery.services.len());
    for service in discovery.services {
        let ServiceDraft {
            id,
            native: _service_native,
            uuid,
            primary,
            characteristics: drafts,
        } = service;
        let mut characteristics = Vec::with_capacity(drafts.len());
        for draft in drafts {
            let CharacteristicDraft {
                id,
                native,
                uuid,
                properties,
                descriptors: descriptor_drafts,
            } = draft;
            let mut descriptors = Vec::with_capacity(descriptor_drafts.len());
            for descriptor in descriptor_drafts {
                descriptors.push(GattDescriptor {
                    id: descriptor.id,
                    uuid: descriptor.uuid.clone(),
                });
                connection.descriptors.insert(
                    descriptor.id,
                    DescriptorEntry {
                        characteristic: id,
                        uuid: descriptor.uuid,
                        native: descriptor.native,
                    },
                );
            }
            characteristics.push(GattCharacteristic {
                id,
                uuid,
                properties,
                descriptors,
            });
            connection.characteristics.insert(id, native);
        }
        services.push(GattService {
            id,
            uuid,
            primary,
            characteristics,
        });
    }
    events.push(BleEvent::GattDiscovered {
        command_id: discovery.command,
        database: GattDatabase {
            connection_id: discovery.connection,
            gatt_session_id: discovery.gatt_session,
            services,
        },
    });
    events.push(command_completed(discovery.command, None));
}

/// The 0x2902 check the backend performs before queueing a descriptor write.
pub(crate) fn is_client_configuration(uuid: &BluetoothUuid) -> bool {
    characteristic_is_client_configuration(uuid)
}
