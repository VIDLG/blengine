//! Objective-C `CBCentralManagerDelegate` and `CBPeripheralDelegate` bridge.
//!
//! Each delegate method acquires the shared state lock, resolves the connection (where
//! applicable), and forwards to the focused state-machine modules (`connection`, `discovery`,
//! `gatt`). Every message this module sends to a CoreBluetooth object, including the identifier
//! lookup that resolves a peer, is sent inside that lock section (see the crate's threading rule).
//!
//! # Panics never cross into Objective-C
//!
//! These methods are called by CoreBluetooth's dispatch queue through Objective-C frames that
//! cannot unwind a Rust panic. Every body therefore runs inside [`Delegate::guarded`], which
//! contains the panic, logs it, and fails closed through `shared::fail_closed_after_panic`.

use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Weak};

thread_local! {
    static IN_DELEGATE_QUEUE: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(crate) fn in_delegate_queue_for(controller: &Arc<Controller>) -> bool {
    let target = Arc::as_ptr(controller) as usize;
    IN_DELEGATE_QUEUE.with(|current| current.get() == Some(target))
}

pub(crate) struct DelegateQueueGuard(Option<usize>);

impl DelegateQueueGuard {
    pub(crate) fn enter_ptr(controller_ptr: *const Controller) -> Self {
        let prev = IN_DELEGATE_QUEUE.with(|slot| slot.replace(Some(controller_ptr as usize)));
        Self(prev)
    }

    pub(crate) fn enter(controller: &Arc<Controller>) -> Self {
        Self::enter_ptr(Arc::as_ptr(controller))
    }
}

impl Drop for DelegateQueueGuard {
    fn drop(&mut self) {
        IN_DELEGATE_QUEUE.with(|slot| slot.set(self.0));
    }
}

use bleng_core::{AdvertisementObservation, BleEvent, ConnectionId, PeripheralId};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_bluetooth::{
    CBCentralManager, CBCentralManagerDelegate, CBCentralManagerRestoredStatePeripheralsKey,
    CBCentralManagerRestoredStateScanOptionsKey, CBCentralManagerRestoredStateScanServicesKey,
    CBCharacteristic, CBDescriptor, CBManager, CBPeripheral, CBPeripheralDelegate, CBService,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString,
};

use crate::connection::{self, ConnectTransition};
use crate::discovery::{self, DiscoveryReply};
use crate::gatt;
use crate::mapper;
use crate::model::State;
use crate::recovery::Controller;
use crate::shared::{identifier_of, matches_options};
use crate::watchdog::fail_closed_after_panic;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = AnyThread]
    #[ivars = Weak<Controller>]
    pub(crate) struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl CBCentralManagerDelegate for Delegate {
        #[unsafe(method(centralManagerDidUpdateState:))]
        fn central_manager_did_update_state(&self, central: &CBCentralManager) {
            self.guarded("centralManagerDidUpdateState:", None, || {
                let (invalidated, replace) = self.act(|state, events| {
                    let code = unsafe { central.state() };
                    let authorization = unsafe { CBManager::authorization_class() };
                    let queued = state.recovery == crate::model::Recovery::Queued;
                    if state.queue_recovery(code, authorization) {
                        return (Vec::new(), !queued);
                    }
                    let invalidated =
                        connection::handle_adapter_state_change(state, code, authorization, events);
                    if connection::take_restored_scan_stop(state, code) {
                        unsafe { central.stopScan() };
                    }
                    (invalidated, false)
                });
                drop(invalidated);
                if replace && let Some(controller) = self.ivars().upgrade() {
                    controller.schedule_replacement();
                }
            });
        }

        /// What iOS state restoration does and does not give the engine.
        ///
        /// Restored, for the life of the process:
        /// * every peripheral iOS preserved is retained under this backend's peripheral id, pinned
        ///   so scan-cache eviction can never drop it, and given this delegate, so a callback iOS
        ///   delivers for it lands here (and is dropped while no `Connection` owns the peer);
        /// * a preserved scan is noted and stopped once the adapter is powered on, because no scan
        ///   session owns it and its advertisements would be dropped anyway.
        ///
        /// Not restored: a `Connection`. A connection id is issued by the engine with a `connect`
        /// command, and the contract has no event through which a backend could announce a link it
        /// did not open, so a peer iOS kept connected is not represented until the host adopts it:
        /// `query_devices(Connected, services)` answers the same peripheral id, and `connect` on it
        /// completes as soon as CoreBluetooth reports the existing link. Representing restored
        /// links directly would need a contract change. Pending GATT operations, subscriptions and
        /// GATT sessions of the previous process are likewise not resumed.
        #[unsafe(method(centralManager:willRestoreState:))]
        fn central_manager_will_restore_state(
            &self,
            _central: &CBCentralManager,
            dict: &NSDictionary<NSString, objc2::runtime::AnyObject>,
        ) {
            self.guarded("centralManager:willRestoreState:", None, || {
                let result = self.act(|state, _events| {
                    let scan_keys = unsafe {
                        [
                            CBCentralManagerRestoredStateScanServicesKey,
                            CBCentralManagerRestoredStateScanOptionsKey,
                        ]
                    };
                    if scan_keys.iter().any(|key| dict.objectForKey(key).is_some()) {
                        state.restored_scan = true;
                    }
                    let restored =
                        dict.objectForKey(unsafe { CBCentralManagerRestoredStatePeripheralsKey });
                    let Some(restored) = restored.as_deref().and_then(|value| value.downcast_ref::<NSArray>())
                    else {
                        return Some((0_u64, Vec::new()));
                    };
                    let mut retained_peer_count = 0_u64;
                    let mut released = Vec::new();
                    for item in restored.iter() {
                        let Some(peripheral) = item.downcast_ref::<CBPeripheral>() else {
                            continue;
                        };
                        let identifier = identifier_of(peripheral);
                        let (added, evicted) =
                            state.retain_restored_peripheral(&identifier, peripheral);
                        released.extend(evicted);
                        if added.is_some() {
                            unsafe { peripheral.setDelegate(Some(ProtocolObject::from_ref(self))) };
                            retained_peer_count += 1;
                        }
                    }
                    Some((retained_peer_count, released))
                });
                // A stale delegate returns None. An accepted empty dictionary is still a callback.
                if let Some((retained_peer_count, released)) = result {
                    drop(released);
                    tracing::info!(
                        target: "bleng_backend_apple::will_restore_state",
                        retained_peer_count,
                        "centralManager:willRestoreState:"
                    );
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
            self.guarded("centralManager:didDiscoverPeripheral:", None, || {
                let released = self.act(|state, events| {
                    let Some(scan) = state.scans.active() else {
                        return Vec::new();
                    };
                    let scan_id = scan.session_id;
                    let options = scan.options.clone();
                    let provisional = mapper::advertisement(
                        scan_id,
                        PeripheralId { value: 0 },
                        advertisement_data,
                        rssi,
                    );
                    if !matches_options(&options, &provisional) {
                        return Vec::new();
                    }
                    let identifier = identifier_of(peripheral);
                    if !state
                        .scans
                        .active_mut()
                        .is_some_and(|scan| {
                            scan.should_deliver_advertisement(&identifier, &provisional)
                        })
                    {
                        return Vec::new();
                    }
                    let Some((peripheral_id, released)) =
                        state.retain_peripheral(&identifier, peripheral)
                    else {
                        return Vec::new();
                    };
                    events.push(BleEvent::AdvertisementObserved {
                        advertisement: AdvertisementObservation {
                            peripheral_id,
                            ..provisional
                        },
                    });
                    released
                });
                drop(released);
            });
        }

        #[unsafe(method(centralManager:didConnectPeripheral:))]
        fn central_manager_did_connect(
            &self,
            central: &CBCentralManager,
            peripheral: &CBPeripheral,
        ) {
            self.guarded(
                "centralManager:didConnectPeripheral:",
                Some(peripheral),
                || {
                    self.act(|state, events| {
                        let identifier = identifier_of(peripheral);
                        let Some(connection_id) =
                            state.connection_by_identifier.get(&identifier).copied()
                        else {
                            // A peripheral restored by iOS may finish a preserved pending connect
                            // before the host adopts it via `query_devices(Connected)` + `connect`;
                            // leave restored peripherals attached instead of cancelling them.
                            if !state.is_quarantined(&identifier)
                                && state.is_restored_identifier(&identifier)
                            {
                                unsafe {
                                    peripheral.setDelegate(Some(ProtocolObject::from_ref(self)));
                                }
                                return;
                            }
                            // Unowned peripheral connected (e.g. raced past a timed-out cancel):
                            // cancel immediately so CoreBluetooth does not leak an orphaned link.
                            unsafe {
                                peripheral.setDelegate(None);
                                central.cancelPeripheralConnection(peripheral);
                            }
                            return;
                        };
                        match connection::handle_connected(state, connection_id, events) {
                            ConnectTransition::SetDelegate => unsafe {
                                peripheral.setDelegate(Some(ProtocolObject::from_ref(self)));
                            },
                            ConnectTransition::CancelLink => unsafe {
                                peripheral.setDelegate(None);
                                central.cancelPeripheralConnection(peripheral);
                            },
                            ConnectTransition::None => {}
                        }
                    });
                },
            );
        }

        #[unsafe(method(centralManager:didFailToConnectPeripheral:error:))]
        fn central_manager_did_fail_to_connect(
            &self,
            _central: &CBCentralManager,
            peripheral: &CBPeripheral,
            error: Option<&NSError>,
        ) {
            self.guarded(
                "centralManager:didFailToConnectPeripheral:error:",
                Some(peripheral),
                || {
                    self.act(|state, events| {
                        let identifier = identifier_of(peripheral);
                        state.clear_restored_identifier(&identifier);
                        if let Some(id) = state.route_link_terminal(&identifier) {
                            connection::handle_connect_failed(state, id, error, events);
                        }
                    });
                },
            );
        }

        #[unsafe(method(centralManager:didDisconnectPeripheral:error:))]
        fn central_manager_did_disconnect(
            &self,
            _central: &CBCentralManager,
            peripheral: &CBPeripheral,
            error: Option<&NSError>,
        ) {
            self.guarded(
                "centralManager:didDisconnectPeripheral:error:",
                Some(peripheral),
                || {
                    self.act(|state, events| {
                        unsafe { peripheral.setDelegate(None) };
                        let identifier = identifier_of(peripheral);
                        state.clear_restored_identifier(&identifier);
                        let Some(connection_id) = state.route_link_terminal(&identifier) else {
                            return;
                        };
                        connection::handle_disconnected(state, connection_id, error, events);
                    });
                },
            );
        }
    }

    unsafe impl CBPeripheralDelegate for Delegate {
        #[unsafe(method(peripheral:didDiscoverServices:))]
        fn peripheral_did_discover_services(
            &self,
            peripheral: &CBPeripheral,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didDiscoverServices:",
                peripheral,
                |state, connection_id, events| {
                    discovery::handle_native_reply(
                        state,
                        connection_id,
                        peripheral,
                        DiscoveryReply::Services,
                        error,
                        events,
                    );
                },
            );
        }

        #[unsafe(method(peripheral:didDiscoverCharacteristicsForService:error:))]
        fn peripheral_did_discover_characteristics(
            &self,
            peripheral: &CBPeripheral,
            service: &CBService,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didDiscoverCharacteristicsForService:error:",
                peripheral,
                |state, connection_id, events| {
                    discovery::handle_native_reply(
                        state,
                        connection_id,
                        peripheral,
                        DiscoveryReply::Characteristics(service),
                        error,
                        events,
                    );
                },
            );
        }

        #[unsafe(method(peripheral:didDiscoverDescriptorsForCharacteristic:error:))]
        fn peripheral_did_discover_descriptors(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didDiscoverDescriptorsForCharacteristic:error:",
                peripheral,
                |state, connection_id, events| {
                    discovery::handle_native_reply(
                        state,
                        connection_id,
                        peripheral,
                        DiscoveryReply::Descriptors(characteristic),
                        error,
                        events,
                    );
                },
            );
        }

        #[unsafe(method(peripheral:didUpdateValueForCharacteristic:error:))]
        fn peripheral_did_update_value(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didUpdateValueForCharacteristic:error:",
                peripheral,
                |state, connection_id, events| {
                    gatt::handle_characteristic_value(
                        state,
                        connection_id,
                        characteristic,
                        error,
                        events,
                    );
                },
            );
        }

        #[unsafe(method(peripheral:didWriteValueForCharacteristic:error:))]
        fn peripheral_did_write_value(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didWriteValueForCharacteristic:error:",
                peripheral,
                |state, connection_id, events| {
                    gatt::handle_characteristic_write(
                        state,
                        connection_id,
                        characteristic,
                        error,
                        events,
                    );
                },
            );
        }

        #[unsafe(method(peripheral:didUpdateNotificationStateForCharacteristic:error:))]
        fn peripheral_did_update_notification_state(
            &self,
            peripheral: &CBPeripheral,
            characteristic: &CBCharacteristic,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didUpdateNotificationStateForCharacteristic:error:",
                peripheral,
                |state, connection_id, events| {
                    gatt::handle_notification_state(
                        state,
                        connection_id,
                        characteristic,
                        error,
                        events,
                    );
                },
            );
        }

        #[unsafe(method(peripheral:didUpdateValueForDescriptor:error:))]
        fn peripheral_did_update_descriptor_value(
            &self,
            peripheral: &CBPeripheral,
            descriptor: &CBDescriptor,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didUpdateValueForDescriptor:error:",
                peripheral,
                |state, connection_id, events| {
                    gatt::handle_descriptor_value(state, connection_id, descriptor, error, events);
                },
            );
        }

        #[unsafe(method(peripheral:didWriteValueForDescriptor:error:))]
        fn peripheral_did_write_descriptor_value(
            &self,
            peripheral: &CBPeripheral,
            descriptor: &CBDescriptor,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didWriteValueForDescriptor:error:",
                peripheral,
                |state, connection_id, events| {
                    gatt::handle_descriptor_write(state, connection_id, descriptor, error, events);
                },
            );
        }

        #[unsafe(method(peripheral:didReadRSSI:error:))]
        fn peripheral_did_read_rssi(
            &self,
            peripheral: &CBPeripheral,
            rssi: &NSNumber,
            error: Option<&NSError>,
        ) {
            self.peripheral_callback(
                "peripheral:didReadRSSI:error:",
                peripheral,
                |state, connection_id, events| {
                    gatt::handle_rssi(state, connection_id, rssi, error, events);
                },
            );
        }

        #[unsafe(method(peripheralIsReadyToSendWriteWithoutResponse:))]
        fn peripheral_is_ready(&self, peripheral: &CBPeripheral) {
            self.peripheral_callback(
                "peripheralIsReadyToSendWriteWithoutResponse:",
                peripheral,
                |state, connection_id, events| {
                    gatt::handle_write_ready(state, connection_id, events);
                },
            );
        }

        #[unsafe(method(peripheral:didModifyServices:))]
        fn peripheral_did_modify_services(
            &self,
            peripheral: &CBPeripheral,
            _invalidated_services: &NSArray<CBService>,
        ) {
            self.peripheral_callback(
                "peripheral:didModifyServices:",
                peripheral,
                |state, connection_id, events| {
                    connection::handle_services_modified(state, connection_id, events);
                },
            );
        }
    }
);

impl Delegate {
    pub(crate) fn new(controller: Weak<Controller>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(controller);
        unsafe { msg_send![super(this), init] }
    }

    /// A queued callback retains its exact delegate. Compare under the same lock
    /// that commits a replacement, before even touching a peripheral delegate.
    pub(crate) fn act<T: Default>(
        &self,
        action: impl FnOnce(&mut State, &mut Vec<BleEvent>) -> T,
    ) -> T {
        let Some(controller) = self.ivars().upgrade() else {
            return T::default();
        };
        controller.shared.act(|state, events| {
            if state.disposed
                || !state
                    .delegate
                    .as_ref()
                    .is_some_and(|current| std::ptr::eq(current.as_ref(), self))
            {
                return T::default();
            }
            action(state, events)
        })
    }

    /// Runs one delegate body and contains any panic it raises.
    ///
    /// A contained panic is logged with the callback's selector and the backend fails closed
    /// (`shared::fail_closed_after_panic`): a `BackendError` is published and, when `peripheral`
    /// names a connected link, that link is retired. If even that panics, the callback is dropped
    /// with a log record; nothing ever unwinds into CoreBluetooth.
    fn guarded(
        &self,
        callback: &'static str,
        peripheral: Option<&CBPeripheral>,
        body: impl FnOnce(),
    ) {
        let _queue_guard = DelegateQueueGuard::enter_ptr(self.ivars().as_ptr());
        objc2::rc::autoreleasepool(|_| {
            let Err(payload) = panic::catch_unwind(AssertUnwindSafe(body)) else {
                return;
            };
            let recovery = panic::catch_unwind(AssertUnwindSafe(|| {
                let message = payload
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("non-string panic payload");
                tracing::error!(
                    target: "bleng_backend_apple::delegate",
                    callback,
                    panic = message,
                    "a CoreBluetooth delegate callback panicked; the backend contained it and fails closed"
                );
                self.act(|state, events| {
                    let identifier = peripheral.map(identifier_of);
                    fail_closed_after_panic(state, callback, identifier.as_deref(), events);
                });
            }));
            if let Err(second) = recovery {
                // Never drop a payload whose destructor could unwind here.
                std::mem::forget(second);
                let _ = panic::catch_unwind(|| {
                    tracing::error!(
                        target: "bleng_backend_apple::delegate",
                        callback,
                        "failing closed after a contained delegate panic panicked too; the callback was dropped"
                    );
                });
            }
            std::mem::forget(payload);
        });
    }

    /// Runs a peripheral-scoped callback for the connection that owns `peripheral`, if any, under
    /// the state lock and inside [`Self::guarded`].
    fn peripheral_callback(
        &self,
        callback: &'static str,
        peripheral: &CBPeripheral,
        action: impl FnOnce(&mut State, ConnectionId, &mut Vec<BleEvent>),
    ) {
        self.guarded(callback, Some(peripheral), || {
            self.act(|state, events| {
                let identifier = identifier_of(peripheral);
                let Some(connection_id) = state.connection_by_identifier.get(&identifier).copied()
                else {
                    return;
                };
                let current = state
                    .connection(connection_id)
                    .and_then(|link| state.peripheral(link.peripheral_id));
                if !current.is_some_and(|native| std::ptr::eq(native.as_ref(), peripheral)) {
                    return;
                }
                action(state, connection_id, events);
            });
        });
    }
}
