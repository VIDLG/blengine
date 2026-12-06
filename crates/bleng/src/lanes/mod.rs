//! Owner-scoped bounded observation lanes and adapter snapshot watch.
//!
//! One [`crate::Bleng`] instance drives every lane synchronously from its actor's single event
//! handler (`ObservationHub::publish_event`). Each submission lane registers before dispatch under
//! its own lane-set lock, so events cannot race ahead of registration, while
//! `ScanDelivery::mark_start_failed` uses an atomic signal that never acquires a lane lock.

mod bond;
mod connection;
mod notification;
mod pull_guard;
mod scan;
mod stream;

use std::sync::{
    Arc, Mutex, MutexGuard, Weak,
    atomic::{AtomicBool, Ordering},
};

use bleng_core::{
    AdapterSnapshot, BleEvent, BondState, CommandId, ConnectionId, GattCharacteristicId,
    GattSessionId, SubscriptionId,
};
use tokio::sync::watch;

use crate::{
    BlengError, BondOperation, ConnectOperation, EnableNotificationsOperation, StartScanOperation,
    runtime::StartFailureTarget,
};

pub use bond::{
    BondHandoff, BondProgressDelivery, BondProgressEnd, BondProgressStep, MAX_BOND_STATES,
};
pub use connection::{ConnectionEnd, ConnectionHandoff, ConnectionLane};
pub use notification::{
    MAX_NOTIFICATION_BYTES, MAX_NOTIFICATION_VALUES, NotificationDelivery,
    NotificationDeliveryError, NotificationDeliverySnapshot, NotificationEnd, NotificationEvent,
    NotificationHandoff, NotificationSource,
};
pub(crate) use scan::scan_event;
pub use scan::{
    MAX_SCAN_ADVERTISEMENTS, MAX_SCAN_DATA_BYTES, ScanDelivery, ScanDeliveryError,
    ScanDeliverySnapshot, ScanEvent, ScanHandoff,
};
pub use stream::{
    AdapterDelivery, BoundedStreamLane, CompanionPresenceDelivery, MAX_PENDING_STREAM_ITEMS,
    StreamDeliveryError,
};

/// Unified admission error across all observation lanes attached to a [`crate::Bleng`] owner.
#[derive(Debug, thiserror::Error)]
pub enum LaneSubmissionError {
    #[error("lane submission rejected: {0}")]
    Owner(#[from] BlengError),
    #[error("another observation delivery is still attached")]
    DeliveryBusy,
    #[error("observation source owner retired")]
    OwnerRetired,
    #[error("observation lane synchronization failed")]
    Unavailable,
}

/// Unified pull error for retained terminal/progress lanes (`ConnectionLane`, `BondProgressDelivery`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RetainedLaneError {
    /// Another pull is already pending on this lane.
    #[error("another observation pull is pending on this lane")]
    Pending,
    /// Lane bookkeeping was poisoned or dropped.
    #[error("observation lane bookkeeping is unavailable")]
    Unavailable,
}

#[derive(Debug, Default)]
struct ScanDeliveries {
    current: Weak<ScanDelivery>,
    live: Vec<Weak<ScanDelivery>>,
}

trait OwnerLane: Sized {
    fn offer(&self, event: &BleEvent);
    fn fail_unavailable(&self);
    fn close(&self);
}

#[derive(Debug)]
struct LaneSet<L: OwnerLane> {
    live: Vec<Weak<L>>,
}

impl<L: OwnerLane> Default for LaneSet<L> {
    fn default() -> Self {
        Self { live: Vec::new() }
    }
}

impl<L: OwnerLane> LaneSet<L> {
    fn install(&mut self, lane: &Arc<L>) {
        self.live.retain(|entry| entry.strong_count() > 0);
        self.live.push(Arc::downgrade(lane));
    }

    fn fan_out(&mut self, event: &BleEvent, poisoned: bool) {
        self.live.retain(|entry| entry.strong_count() > 0);
        if poisoned {
            for lane in self.live.drain(..).filter_map(|entry| entry.upgrade()) {
                lane.fail_unavailable();
            }
            return;
        }
        for lane in self.live.iter().filter_map(|entry| entry.upgrade()) {
            lane.offer(event);
        }
    }

    fn close_all(&mut self) {
        for lane in self.live.drain(..).filter_map(|entry| entry.upgrade()) {
            lane.close();
        }
    }

    fn for_each_live(&mut self, mut visit: impl FnMut(Arc<L>)) {
        self.live.retain(|entry| entry.strong_count() > 0);
        for lane in self.live.iter().filter_map(|entry| entry.upgrade()) {
            visit(lane);
        }
    }
}

impl OwnerLane for NotificationDelivery {
    fn offer(&self, event: &BleEvent) {
        NotificationDelivery::offer(self, event);
    }

    fn fail_unavailable(&self) {
        NotificationDelivery::fail_unavailable(self);
    }

    fn close(&self) {
        NotificationDelivery::close(self);
    }
}

impl OwnerLane for ConnectionLane {
    fn offer(&self, event: &BleEvent) {
        ConnectionLane::offer(self, event);
    }

    fn fail_unavailable(&self) {
        ConnectionLane::fail_unavailable(self);
    }

    fn close(&self) {
        ConnectionLane::close(self);
    }
}

impl OwnerLane for BondProgressDelivery {
    fn offer(&self, event: &BleEvent) {
        BondProgressDelivery::offer(self, event);
    }

    fn fail_unavailable(&self) {
        BondProgressDelivery::fail_unavailable(self);
    }

    fn close(&self) {
        BondProgressDelivery::close(self);
    }
}

impl OwnerLane for AdapterDelivery {
    fn offer(&self, event: &BleEvent) {
        if let BleEvent::AdapterSnapshotChanged { snapshot, .. } = event {
            BoundedStreamLane::offer(self, snapshot.clone());
        }
    }

    fn fail_unavailable(&self) {
        BoundedStreamLane::fail_unavailable(self);
    }

    fn close(&self) {
        BoundedStreamLane::close(self);
    }
}

impl OwnerLane for CompanionPresenceDelivery {
    fn offer(&self, event: &BleEvent) {
        if let BleEvent::CompanionPresenceChanged {
            present,
            key,
            local_name,
        } = event
        {
            BoundedStreamLane::offer(
                self,
                bleng_core::CompanionPresence {
                    present: *present,
                    key: key.clone(),
                    local_name: local_name.clone(),
                },
            );
        }
    }

    fn fail_unavailable(&self) {
        BoundedStreamLane::fail_unavailable(self);
    }

    fn close(&self) {
        BoundedStreamLane::close(self);
    }
}

/// Owner-scoped observation hub directly driven by [`crate::runtime`] actor event dispatch.
#[derive(Debug)]
pub(crate) struct ObservationHub {
    revoked: AtomicBool,
    adapter_watch: watch::Sender<AdapterSnapshot>,
    scan: Mutex<ScanDeliveries>,
    connections: Mutex<LaneSet<ConnectionLane>>,
    bonds: Mutex<LaneSet<BondProgressDelivery>>,
    notifications: Mutex<LaneSet<NotificationDelivery>>,
    adapter: Mutex<LaneSet<AdapterDelivery>>,
    presence: Mutex<LaneSet<CompanionPresenceDelivery>>,
}

impl ObservationHub {
    pub(crate) fn new() -> Self {
        let (adapter_watch, _) = watch::channel(AdapterSnapshot::default());
        Self {
            revoked: AtomicBool::new(false),
            adapter_watch,
            scan: Mutex::new(ScanDeliveries::default()),
            connections: Mutex::new(LaneSet::default()),
            bonds: Mutex::new(LaneSet::default()),
            notifications: Mutex::new(LaneSet::default()),
            adapter: Mutex::new(LaneSet::default()),
            presence: Mutex::new(LaneSet::default()),
        }
    }

    pub(crate) fn adapter_snapshot(&self) -> AdapterSnapshot {
        self.adapter_watch.borrow().clone()
    }

    pub(crate) fn watch_adapter(&self) -> watch::Receiver<AdapterSnapshot> {
        self.adapter_watch.subscribe()
    }

    fn install_in_set<L: OwnerLane, R>(
        &self,
        set: &Mutex<LaneSet<L>>,
        build: impl FnOnce() -> Result<(Arc<L>, R), BlengError>,
    ) -> Result<R, LaneSubmissionError> {
        let mut slot = set.lock().map_err(|_| LaneSubmissionError::Unavailable)?;
        if self.revoked.load(Ordering::Acquire) {
            return Err(LaneSubmissionError::OwnerRetired);
        }
        let (lane, out) = build()?;
        slot.install(&lane);
        Ok(out)
    }

    pub(crate) fn submit_scan(
        &self,
        submit: impl FnOnce(
            &mut dyn FnMut(CommandId) -> Weak<dyn StartFailureTarget>,
        ) -> Result<Arc<StartScanOperation>, BlengError>,
    ) -> Result<ScanHandoff, LaneSubmissionError> {
        let mut slot = self
            .scan
            .lock()
            .map_err(|_| LaneSubmissionError::Unavailable)?;
        if self.revoked.load(Ordering::Acquire) {
            return Err(LaneSubmissionError::OwnerRetired);
        }
        if let Some(delivery) = slot.current.upgrade()
            && !delivery.can_replace()
        {
            return Err(LaneSubmissionError::DeliveryBusy);
        }
        let mut created: Option<Arc<ScanDelivery>> = None;
        let operation = submit(&mut |command_id| {
            let delivery = Arc::new(ScanDelivery::new(command_id));
            let weak: Weak<dyn StartFailureTarget> = Arc::downgrade(&delivery) as _;
            created = Some(delivery);
            weak
        })?;
        let delivery =
            created.unwrap_or_else(|| Arc::new(ScanDelivery::new(operation.command_id())));
        slot.live.retain(|entry| entry.strong_count() > 0);
        slot.current = Arc::downgrade(&delivery);
        slot.live.push(Arc::downgrade(&delivery));
        Ok(ScanHandoff {
            operation,
            delivery,
        })
    }

    pub(crate) fn submit_notifications(
        &self,
        source: NotificationSource,
        submit: impl FnOnce(
            &mut dyn FnMut(CommandId) -> Weak<dyn StartFailureTarget>,
        ) -> Result<Arc<EnableNotificationsOperation>, BlengError>,
    ) -> Result<NotificationHandoff, LaneSubmissionError> {
        self.install_in_set(&self.notifications, || {
            let mut created: Option<Arc<NotificationDelivery>> = None;
            let operation = submit(&mut |command_id| {
                let delivery = Arc::new(NotificationDelivery::new(command_id, source));
                let weak: Weak<dyn StartFailureTarget> = Arc::downgrade(&delivery) as _;
                created = Some(delivery);
                weak
            })?;
            let delivery = created.unwrap_or_else(|| {
                Arc::new(NotificationDelivery::new(operation.command_id(), source))
            });
            Ok((
                Arc::clone(&delivery),
                NotificationHandoff {
                    operation,
                    delivery,
                },
            ))
        })
    }

    pub(crate) fn observe_adapter(&self) -> Result<Arc<AdapterDelivery>, LaneSubmissionError> {
        self.install_in_set(&self.adapter, || {
            let delivery = Arc::new(AdapterDelivery::new());
            Ok((Arc::clone(&delivery), delivery))
        })
    }

    pub(crate) fn observe_companion_presence(
        &self,
    ) -> Result<Arc<CompanionPresenceDelivery>, LaneSubmissionError> {
        self.install_in_set(&self.presence, || {
            let delivery = Arc::new(CompanionPresenceDelivery::new());
            Ok((Arc::clone(&delivery), delivery))
        })
    }

    pub(crate) fn submit_connect(
        &self,
        submit: impl FnOnce() -> Result<Arc<ConnectOperation>, BlengError>,
    ) -> Result<ConnectionHandoff, LaneSubmissionError> {
        self.install_in_set(&self.connections, || {
            let operation = submit()?;
            let lane = Arc::new(ConnectionLane::new(operation.command_id()));
            Ok((Arc::clone(&lane), ConnectionHandoff { operation, lane }))
        })
    }

    pub(crate) fn expect_operator_disconnect(&self, connection: ConnectionId) {
        Self::lock_unpoisoned(&self.connections)
            .for_each_live(|lane| lane.expect_operator_disconnect(connection));
    }

    pub(crate) fn clear_operator_disconnect(&self, connection: ConnectionId) {
        Self::lock_unpoisoned(&self.connections)
            .for_each_live(|lane| lane.clear_operator_disconnect(connection));
    }

    pub(crate) fn submit_bond(
        &self,
        connection: ConnectionId,
        success_state: BondState,
        submit: impl FnOnce(
            &mut dyn FnMut(CommandId) -> Weak<dyn StartFailureTarget>,
        ) -> Result<Arc<BondOperation>, BlengError>,
    ) -> Result<BondHandoff, LaneSubmissionError> {
        self.install_in_set(&self.bonds, || {
            let mut created: Option<Arc<BondProgressDelivery>> = None;
            let operation = submit(&mut |command_id| {
                let lane = Arc::new(BondProgressDelivery::new(
                    command_id,
                    connection,
                    success_state,
                ));
                let weak: Weak<dyn StartFailureTarget> = Arc::downgrade(&lane) as _;
                created = Some(lane);
                weak
            })?;
            let lane = created.unwrap_or_else(|| {
                Arc::new(BondProgressDelivery::new(
                    operation.command_id(),
                    connection,
                    success_state,
                ))
            });
            Ok((Arc::clone(&lane), BondHandoff { operation, lane }))
        })
    }

    /// Fans one canonical event out to the adapter watch and live observation lanes.
    pub(crate) fn publish_event(&self, event: &BleEvent) {
        if self.revoked.load(Ordering::Acquire) {
            return;
        }
        if let BleEvent::AdapterSnapshotChanged { snapshot, .. } = event {
            self.adapter_watch.send_replace(snapshot.clone());
        }
        if let Some(projected) = scan_event(event) {
            let slot = Self::lock_unpoisoned(&self.scan);
            if let Some(delivery) = slot.current.upgrade() {
                if self.scan.is_poisoned() {
                    delivery.fail_unavailable();
                } else {
                    delivery.offer(&projected);
                }
            }
        }
        if matches!(event, BleEvent::ConnectionStateChanged { .. }) {
            Self::fan_out(&self.connections, event);
        }
        if matches!(
            event,
            BleEvent::BondStateChanged { .. }
                | BleEvent::CommandCompleted { .. }
                | BleEvent::ConnectionStateChanged { .. }
        ) {
            Self::fan_out(&self.bonds, event);
        }
        if matches!(event, BleEvent::AdapterSnapshotChanged { .. }) {
            Self::fan_out(&self.adapter, event);
        }
        if matches!(event, BleEvent::CompanionPresenceChanged { .. }) {
            Self::fan_out(&self.presence, event);
        }
        if matches!(
            event,
            BleEvent::NotificationStateChanged { .. }
                | BleEvent::NotificationReceived { .. }
                | BleEvent::ConnectionStateChanged { .. }
                | BleEvent::GattInvalidated { .. }
        ) {
            Self::fan_out(&self.notifications, event);
        }
    }

    pub(crate) fn fail_notification_overflow(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        subscription: SubscriptionId,
        characteristic: GattCharacteristicId,
    ) {
        if self.revoked.load(Ordering::Acquire) {
            return;
        }
        Self::lock_unpoisoned(&self.notifications).for_each_live(|lane| {
            lane.fail_overflow(connection, session, subscription, characteristic)
        });
    }

    pub(crate) fn revoke(&self) {
        let mut scan = Self::lock_unpoisoned(&self.scan);
        let mut connections = Self::lock_unpoisoned(&self.connections);
        let mut bonds = Self::lock_unpoisoned(&self.bonds);
        let mut notifications = Self::lock_unpoisoned(&self.notifications);
        let mut adapter = Self::lock_unpoisoned(&self.adapter);
        let mut presence = Self::lock_unpoisoned(&self.presence);
        self.revoked.store(true, Ordering::Release);
        for delivery in scan.live.drain(..).filter_map(|entry| entry.upgrade()) {
            delivery.close();
        }
        scan.current = Weak::new();
        connections.close_all();
        bonds.close_all();
        notifications.close_all();
        adapter.close_all();
        presence.close_all();
    }

    fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn fan_out<L: OwnerLane>(set: &Mutex<LaneSet<L>>, event: &BleEvent) {
        Self::lock_unpoisoned(set).fan_out(event, set.is_poisoned());
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
