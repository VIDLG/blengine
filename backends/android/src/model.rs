//! The Android backend's shared state: identity index, scan tracker, links, and watchdog expiry.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

static NEXT_PIN_TOKEN: AtomicI64 = AtomicI64::new(1);

fn allocate_pin_token() -> i64 {
    NEXT_PIN_TOKEN.fetch_add(1, Ordering::Relaxed)
}

use bleng_backend_kit::scan::ScanTracker;
use bleng_backend_kit::timer::{TimerHandle, WatchdogSlot};
use bleng_core::{
    AdapterSnapshot, AdvertisementObservation, BackendEventIngressHandle, BleErrorCategory,
    BleEvent, CommandId, ConnectionId, GattCharacteristicId, GattDescriptorId, GattServiceId,
    PeripheralId,
};

use crate::bond::{BondRequestKind, PendingBond};
use crate::io::NativeAction;
use crate::link::{ClientId, Link, LinkPhase, WatchdogKind};

/// Default watchdog budget for interactive Android pairing dialogs.
pub(crate) const DEFAULT_BOND_TIMEOUT: Duration = Duration::from_secs(60);

/// The backend's shared state: [`bleng_backend_kit::shared::Shared`] over this platform's `State`.
pub(crate) type Shared = bleng_backend_kit::shared::Shared<State>;

impl bleng_backend_kit::shared::EventSink for State {
    fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>> {
        self.ingress.clone()
    }

    fn observe_emitted(&mut self, events: &[BleEvent]) {
        self.completed.observe_events(events);
    }
}

/// Expires one armed watchdog in state, returning native cleanup actions to execute after unlock.
pub(crate) fn expire_in_state(
    state: &mut State,
    connection_value: u64,
    token: u64,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let mut actions = Vec::new();
    let connection_id = ConnectionId {
        value: connection_value,
    };
    let expired_bond = state
        .pending_bonds
        .iter_mut()
        .find_map(|(address, pending)| {
            (pending.connection == connection_value
                && pending.watchdog.take_if_matching(token).is_some())
            .then(|| address.clone())
        });
    if let Some(address) = expired_bond {
        if let Some(pending) = state.pending_bonds.remove(&address) {
            events.push(bleng_backend_kit::command_completed(
                pending.command,
                Some(bleng_backend_kit::event_error(
                    BleErrorCategory::Timeout,
                    "the Android bond request watchdog expired",
                )),
            ));
            actions.push(NativeAction::ClearPendingPin {
                address,
                token: pending.pin_token,
            });
            if state.pending_bonds.is_empty() {
                actions.push(NativeAction::UnwatchBonds);
            }
        }
        return actions;
    }
    // An unanswered orphan is still a native request. Reusing its client would let a late
    // callback complete a new discovery or I/O with the same key.
    let Some(link) = state.links.get_mut(&connection_value) else {
        return actions;
    };
    if !link.orphans.expire_matching(token)
        && link.notification_watchdog.take_if_matching(token).is_none()
        && link.watchdog.take_if_matching(token).is_none()
    {
        return actions;
    }
    let timeout = bleng_backend_kit::event_error(
        BleErrorCategory::Timeout,
        "the Android GATT operation watchdog expired",
    );
    let aborted = bleng_backend_kit::event_error(
        BleErrorCategory::OperationAborted,
        "the Android link retired a queued operation after its watchdog expired",
    );
    let timers = state.timers.clone();
    let Some(mut link) = state.remove_link(connection_value) else {
        return actions;
    };
    link.retire_all(
        connection_value,
        timers.as_ref(),
        &timeout,
        &aborted,
        events,
    );

    match link.phase {
        LinkPhase::Disconnecting { command } => {
            bleng_backend_kit::push_disconnect_failed(
                events,
                command,
                connection_id,
                timeout.clone(),
            );
        }
        LinkPhase::Connecting => {
            events.push(BleEvent::ConnectionStateChanged {
                command_id: link.connect_command,
                connection_id,
                result: bleng_core::ConnectionStateResult::Err {
                    error: timeout.clone(),
                },
            });
            if let Some(connect_cmd) = link.connect_command {
                events.push(bleng_backend_kit::command_completed(
                    connect_cmd,
                    Some(timeout.clone()),
                ));
            }
        }
        LinkPhase::Connected => {
            events.push(BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id,
                result: bleng_core::ConnectionStateResult::Err {
                    error: timeout.clone(),
                },
            });
        }
    }

    state.retire_create_bond_for_link(
        &link.address,
        connection_value,
        timeout,
        events,
        &mut actions,
    );

    actions.push(NativeAction::ReleaseClient(link.client));
    actions
}

/// Expires one armed watchdog on the timer thread and executes cleanup actions outside the lock.
pub(crate) fn expire(shared: &Shared, connection_value: u64, token: u64) {
    let actions =
        shared.act(|state, events| expire_in_state(state, connection_value, token, events));
    crate::jni_bridge::execute_actions(shared, &actions);
}

/// The backend's whole mutable surface.
pub(crate) struct State {
    pub(crate) value_callbacks: bleng_core::ValueCallbackMode,
    pub(crate) disposed: bool,
    pub(crate) initializing: bool,
    pub(crate) init_command: Option<CommandId>,
    pub(crate) adapter_changed_during_init: bool,
    pub(crate) initialized: bool,
    /// The links this backend owns, keyed by connection id.
    pub(crate) links: HashMap<u64, Link>,
    /// Never-reusing attribute id counters.
    services: bleng_backend_kit::ids::Monotonic,
    characteristics: bleng_backend_kit::ids::Monotonic,
    descriptors: bleng_backend_kit::ids::Monotonic,
    pub(crate) next_watchdog: u64,
    pub(crate) io_timeout: Duration,
    pub(crate) bond_timeout: Duration,
    pub(crate) timers: Option<TimerHandle>,
    pub(crate) ingress: Option<Arc<BackendEventIngressHandle>>,
    /// The adapter's last published answer.
    pub(crate) adapter: Option<AdapterSnapshot>,
    /// Counts accepted observations, including broadcasts that repeat the current snapshot.
    pub(crate) adapter_revision: u64,
    pub(crate) scans: ScanTracker,
    /// Unlike session IDs, this identity cannot repeat when the process replaces its backend.
    pub(crate) scan_client: Option<ClientId>,
    /// Framework identity (upper-case MAC address on Android) to canonical peripheral id.
    identities: bleng_backend_kit::identity::IdentityIndex,
    /// Bond requests the platform has accepted and has not yet answered, keyed by address.
    pub(crate) pending_bonds: HashMap<String, PendingBond>,
    /// This backend's own recent scan starts, against Android's start throttle.
    pub(crate) scan_throttle: crate::scan::ScanThrottle,
    /// The scan whose framework start call has not returned yet.
    pub(crate) scan_start: Option<crate::scan::PendingScanStart>,
    /// Bounded history of recently emitted `CommandCompleted` IDs for `CancelOutcome::AlreadyTerminal`.
    pub(crate) completed: bleng_backend_kit::shared::CompletedHistory,
}

impl Default for State {
    fn default() -> Self {
        Self {
            value_callbacks: bleng_core::ValueCallbackMode::Exclusive,
            disposed: false,
            initializing: false,
            init_command: None,
            adapter_changed_during_init: false,
            initialized: false,
            links: HashMap::new(),
            services: bleng_backend_kit::ids::Monotonic::default(),
            characteristics: bleng_backend_kit::ids::Monotonic::default(),
            descriptors: bleng_backend_kit::ids::Monotonic::default(),
            next_watchdog: 0,
            io_timeout: bleng_backend_kit::DEFAULT_IO_TIMEOUT,
            bond_timeout: DEFAULT_BOND_TIMEOUT,
            timers: None,
            ingress: None,
            adapter: None,
            adapter_revision: 0,
            scans: ScanTracker::default(),
            scan_client: None,
            identities: bleng_backend_kit::identity::IdentityIndex::default(),
            pending_bonds: HashMap::new(),
            scan_throttle: crate::scan::ScanThrottle::default(),
            scan_start: None,
            completed: bleng_backend_kit::shared::CompletedHistory::new(),
        }
    }
}

pub(crate) struct Disposal {
    pub(crate) clients: Vec<ClientId>,
    pub(crate) scan_client: Option<ClientId>,
    pub(crate) bond_pins: Vec<(String, i64)>,
}

impl State {
    pub(crate) fn take_disposal(&mut self) -> Option<Disposal> {
        if self.disposed {
            return None;
        }
        self.disposed = true;
        self.initializing = false;
        self.adapter_changed_during_init = false;
        self.initialized = false;
        self.ingress = None;
        let timers = self.timers.take();
        let mut bond_pins = Vec::new();
        for (address, mut pending) in self.pending_bonds.drain() {
            pending.watchdog.disarm(timers.as_ref(), pending.connection);
            // Advance the Java bond token floor for both Create and Remove so any delayed
            // `createBond` / `removeBond` JNI call from a disposed backend cannot execute late.
            bond_pins.push((address, pending.pin_token));
        }
        self.scan_start = None;
        let _ = self.scans.reset();
        let scan_client = self.scan_client.take();
        let clients = self
            .links
            .drain()
            .map(|(id, mut link)| {
                self.identities.unpin(link.peripheral_id.value);
                link.watchdog.disarm(timers.as_ref(), id);
                link.clear_orphan(id, timers.as_ref());
                link.clear_notification_work(id, timers.as_ref());
                link.client
            })
            .collect();
        self.identities.clear();
        Some(Disposal {
            clients,
            scan_client,
            bond_pins,
        })
    }

    pub(crate) fn insert_link(&mut self, connection: u64, link: Link) {
        self.identities.pin(link.peripheral_id.value);
        self.links.insert(connection, link);
    }

    pub(crate) fn remove_link(&mut self, connection: u64) -> Option<Link> {
        let mut link = self.links.remove(&connection)?;
        self.identities.unpin(link.peripheral_id.value);
        link.watchdog.disarm(self.timers.as_ref(), connection);
        link.clear_orphan(connection, self.timers.as_ref());
        link.clear_notification_work(connection, self.timers.as_ref());
        Some(link)
    }

    /// Retires an in-flight `CreateBond` bound to `connection` when that link terminates.
    /// Leaves `RemoveBond` untouched because Android disconnects the ACL link before broadcasting
    /// `BOND_NONE`.
    pub(crate) fn retire_create_bond_for_link(
        &mut self,
        address: &str,
        connection: u64,
        error: bleng_core::BleEventError,
        events: &mut Vec<BleEvent>,
        actions: &mut Vec<NativeAction>,
    ) {
        if self.pending_bonds.get(address).is_some_and(|pending| {
            pending.kind == crate::bond::BondRequestKind::Create && pending.connection == connection
        }) && let Some(pending) = self.remove_pending_bond(address)
        {
            events.push(bleng_backend_kit::command_completed(
                pending.command,
                Some(error),
            ));
            actions.push(NativeAction::ClearPendingPin {
                address: address.to_owned(),
                token: pending.pin_token,
            });
            if self.pending_bonds.is_empty() {
                actions.push(NativeAction::UnwatchBonds);
            }
        }
    }

    pub(crate) fn connection_for(&self, client: ClientId) -> Option<u64> {
        self.links
            .iter()
            .find_map(|(&id, link)| (link.client == client).then_some(id))
    }

    /// Arms the link's watchdog and schedules its expiry, disarming any prior deadline.
    pub(crate) fn arm_watchdog(&mut self, connection: u64, kind: WatchdogKind) -> Option<u64> {
        let timers = self.timers.clone();
        let timeout = self.io_timeout;
        let next_token = &mut self.next_watchdog;
        let link = self.links.get_mut(&connection)?;
        Some(
            link.watchdog
                .arm(timers.as_ref(), connection, kind, timeout, next_token),
        )
    }

    /// Arms the orphan fence's deadline so a retired GATT operation cannot wedge the lane forever.
    pub(crate) fn arm_orphan_watchdog(&mut self, connection: u64) -> Option<u64> {
        let timers = self.timers.clone();
        let timeout = self.io_timeout;
        let next_token = &mut self.next_watchdog;
        let link = self.links.get_mut(&connection)?;
        link.orphans
            .arm_watchdog(timers.as_ref(), connection, timeout, next_token);
        link.orphans.watchdog_active()
    }

    pub(crate) fn cancel_watchdog(&mut self, connection: u64) {
        let timers = self.timers.clone();
        if let Some(link) = self.links.get_mut(&connection) {
            link.watchdog.disarm(timers.as_ref(), connection);
        }
    }

    /// Inserts a pending bond and arms its independent watchdog against `self.bond_timeout`.
    pub(crate) fn insert_pending_bond(
        &mut self,
        address: String,
        command: CommandId,
        connection: u64,
        kind: BondRequestKind,
    ) -> u64 {
        let timers = self.timers.clone();
        let timeout = self.bond_timeout;
        let mut watchdog = WatchdogSlot::new();
        let token = watchdog.arm(
            timers.as_ref(),
            connection,
            (),
            timeout,
            &mut self.next_watchdog,
        );
        let pin_token = allocate_pin_token();
        self.pending_bonds.insert(
            address,
            PendingBond {
                command,
                connection,
                kind,
                pin_token,
                watchdog,
            },
        );
        token
    }

    /// Refreshes the bond watchdog when the platform reports active `BondState::Bonding` progress.
    pub(crate) fn refresh_pending_bond_watchdog(&mut self, address: &str) -> Option<u64> {
        let timers = self.timers.clone();
        let timeout = self.bond_timeout;
        let next_token = &mut self.next_watchdog;
        let pending = self.pending_bonds.get_mut(address)?;
        Some(
            pending
                .watchdog
                .arm(timers.as_ref(), pending.connection, (), timeout, next_token),
        )
    }

    /// Removes a pending bond by normalized address and disarms its watchdog.
    pub(crate) fn remove_pending_bond(&mut self, address: &str) -> Option<PendingBond> {
        let timers = self.timers.clone();
        let mut pending = self.pending_bonds.remove(address)?;
        pending.watchdog.disarm(timers.as_ref(), pending.connection);
        Some(pending)
    }

    pub(crate) fn service_id(&mut self) -> Option<GattServiceId> {
        self.services
            .allocate()
            .map(|value| GattServiceId { value })
    }

    pub(crate) fn characteristic_id(&mut self) -> Option<GattCharacteristicId> {
        self.characteristics
            .allocate()
            .map(|value| GattCharacteristicId { value })
    }

    pub(crate) fn descriptor_id(&mut self) -> Option<GattDescriptorId> {
        self.descriptors
            .allocate()
            .map(|value| GattDescriptorId { value })
    }

    /// Allocates the one id a peer keeps for this backend's lifetime.
    pub(crate) fn peripheral_id(&mut self, identity: &str) -> Option<PeripheralId> {
        self.identities
            .allocate(identity)
            .map(|value| PeripheralId { value })
    }

    /// The framework address behind an id this backend allocated.
    pub(crate) fn address_of(&self, id: PeripheralId) -> Option<&str> {
        self.identities.identity_of(id.value)
    }

    /// The id this backend already allocated for a framework identity, if any.
    pub(crate) fn known_peripheral(&self, identity: &str) -> Option<PeripheralId> {
        self.identities
            .id_for(identity)
            .map(|value| PeripheralId { value })
    }

    pub(crate) fn active_resource_counts(&self) -> Vec<(String, u64)> {
        let pending_io: usize = self
            .links
            .values()
            .map(|link| {
                link.io.len()
                    + usize::from(link.pending_discovery.is_some())
                    + link.orphans.pending_count()
                    + usize::from(link.refreshing_gatt.is_some())
                    // Exclude a `Submitting` / `CleanupAfterSubmit` entry only while an active or
                    // orphaned `Io::Subscribe` targeting the same characteristic instance still
                    // accounts for it; once `onDescriptorWrite` retires `Io::Subscribe`, the
                    // pending local `ClearNotification` cleanup must keep `pending_io > 0`.
                    + link
                        .notification_work
                        .iter()
                        .filter(|&(&instance, phase)| {
                            let covered_by_subscribe = matches!(
                                phase,
                                crate::io::NotificationPhase::Submitting
                                    | crate::io::NotificationPhase::CleanupAfterSubmit
                            ) && [link.io.active(), link.orphans.io()]
                                .into_iter()
                                .flatten()
                                .any(|op| {
                                    matches!(
                                        op,
                                        crate::io::Io::Subscribe { target, .. }
                                            if target.characteristic_instance == instance
                                    )
                                });
                            !covered_by_subscribe
                        })
                        .count()
            })
            .sum::<usize>()
            + self.pending_bonds.len();
        bleng_backend_kit::resource_counts(
            u64::from(!self.disposed && (self.initialized || self.initializing)),
            self.links.len() as u64,
            self.identities.len() as u64,
            pending_io as u64,
        )
    }
}

/// One scan callback's facts, as the Java seam forwards them.
pub(crate) struct ScanObservation<'a> {
    pub(crate) identity: &'a str,
    pub(crate) local_name: Option<&'a str>,
    pub(crate) service_uuids: &'a [String],
    pub(crate) manufacturer_data: &'a [bleng_core::ManufacturerData],
    pub(crate) service_data: &'a [bleng_core::ServiceData],
    pub(crate) rssi: Option<i16>,
    pub(crate) connectable: Option<bool>,
}

/// Applies one forwarded result to the active scan and returns the canonical event it becomes.
pub(crate) fn scan_event(
    state: &mut State,
    client: ClientId,
    observation: &ScanObservation<'_>,
) -> Option<BleEvent> {
    if state.scan_client != Some(client) {
        return None;
    }
    let advertised_services = observation
        .service_uuids
        .iter()
        .filter_map(|value| bleng_core::BluetoothUuid::canonicalize(value))
        .collect();
    let provisional = AdvertisementObservation {
        scan_session_id: bleng_core::ScanSessionId { value: 0 },
        peripheral_id: bleng_core::PeripheralId { value: 0 },
        local_name: observation.local_name.map(str::to_owned),
        advertised_services,
        manufacturer_data: observation.manufacturer_data.to_vec(),
        service_data: observation.service_data.to_vec(),
        rssi: observation.rssi,
        connectable: observation.connectable,
    };
    let normalized_identity = observation.identity.trim().to_uppercase();
    if normalized_identity.is_empty() {
        return None;
    }
    let scan_session_id = {
        let scan = state.scans.active_mut()?;
        if !bleng_backend_kit::scan::matches(
            &scan.options,
            bleng_backend_kit::scan::Facts {
                local_name: observation.local_name,
                rssi: observation.rssi,
                manufacturer_data: observation.manufacturer_data,
            },
        ) {
            return None;
        }
        if !scan.should_deliver_advertisement(&normalized_identity, &provisional) {
            return None;
        }
        scan.session_id
    };
    let peripheral_id = state.peripheral_id(&normalized_identity)?;
    Some(BleEvent::AdvertisementObserved {
        advertisement: AdvertisementObservation {
            scan_session_id,
            peripheral_id,
            ..provisional
        },
    })
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
