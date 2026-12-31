//! Owner-scoped bounded observation lanes and adapter snapshot watch.
//!
//! One [`crate::Bleng`] instance drives every lane synchronously from its actor's single event
//! handler (`ObservationRouter::publish_routed`). Each submission lane registers before dispatch under
//! its own lane-set lock, so events cannot race ahead of registration, while
//! `ScanDelivery::mark_start_failed` uses an atomic signal that never acquires a lane lock.

mod bond;
mod connection;
mod notification;
mod pull_guard;
mod scan;
mod stream;

use std::collections::HashMap;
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
    runtime::{AttachStart, StartFailureTarget},
};

pub use bond::{
    BondHandoff, BondProgressDelivery, BondProgressEnd, BondProgressStep, MAX_BOND_STATES,
};
pub use connection::{ConnectionEnd, ConnectionHandoff, ConnectionLane};

/// Discovery receipt and an independent observation of that particular database's lifetime.
pub struct GattHandoff {
    pub operation: Arc<crate::DiscoverGattOperation>,
    pub validity: GattSessionValidity,
}

/// Observe after successful discovery. A closed session stays closed, even for a late waiter.
/// Clones share a single revocation signal without retaining the database or owner.
#[derive(Clone, Debug)]
pub struct GattSessionValidity(tokio_util::sync::CancellationToken);

impl GattSessionValidity {
    pub(crate) fn pair() -> (Self, tokio_util::sync::DropGuard) {
        let token = tokio_util::sync::CancellationToken::new();
        (Self(token.clone()), token.drop_guard())
    }

    pub fn is_invalidated(&self) -> bool {
        self.0.is_cancelled()
    }

    /// Resolves on native invalidation, replacement, successful cache refresh or loss of the link or owner.
    pub async fn invalidated(&self) {
        self.0.cancelled().await;
    }
}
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
        if poisoned {
            for lane in self.live.drain(..).filter_map(|entry| entry.upgrade()) {
                lane.fail_unavailable();
            }
            return;
        }
        self.for_each_live(|lane| lane.offer(event));
    }

    fn close_all(&mut self) {
        for lane in self.live.drain(..).filter_map(|entry| entry.upgrade()) {
            lane.close();
        }
    }

    fn for_each_live(&mut self, mut visit: impl FnMut(Arc<L>)) {
        self.live.retain(|entry| {
            let Some(lane) = entry.upgrade() else {
                return false;
            };
            visit(lane);
            true
        });
    }
}

/// Group by the identity known before enable. A previous cursor can still be held
/// while another enable is submitted, so the lane checks the final subscription ID.
#[derive(Debug, Default)]
struct NotificationRoutes(HashMap<NotificationSource, LaneSet<NotificationDelivery>>);

impl NotificationRoutes {
    fn install(&mut self, lane: &Arc<NotificationDelivery>) {
        // An abandoned session may never receive another event. Prune on registration too.
        self.0
            .retain(|_, set| set.live.iter().any(|entry| entry.strong_count() > 0));
        self.0.entry(lane.source).or_default().install(lane);
    }

    fn publish(&mut self, event: &BleEvent, poisoned: bool) {
        // Control evidence can end a whole link or reveal a conflicting enable source.
        self.0.retain(|_, set| {
            set.fan_out(event, poisoned);
            !set.live.is_empty()
        });
    }

    fn publish_value(
        &mut self,
        source: NotificationSource,
        subscription_id: SubscriptionId,
        value: Vec<u8>,
        poisoned: bool,
    ) {
        if poisoned {
            self.0.retain(|_, set| {
                for lane in set.live.drain(..).filter_map(|entry| entry.upgrade()) {
                    lane.fail_unavailable();
                }
                false
            });
            return;
        }
        let Some(set) = self.0.get_mut(&source) else {
            return;
        };
        let mut slot = Some(value);
        set.for_each_live(|lane| {
            if slot.is_some() {
                lane.offer_value(subscription_id, &mut slot);
            }
        });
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

/// Keep the exact target attached before enqueue alive until it is installed under the lane lock.
fn submit_with_lane<L: StartFailureTarget + 'static, O>(
    build: impl Fn(CommandId) -> L,
    submit: impl FnOnce(AttachStart<'_>) -> Result<Arc<O>, BlengError>,
) -> Result<(Arc<L>, Arc<O>), BlengError> {
    let mut created = None;
    let operation = submit(&mut |command_id| {
        let lane = Arc::new(build(command_id));
        let target = Arc::downgrade(&lane) as Weak<dyn StartFailureTarget>;
        created = Some(lane);
        target
    })?;
    Ok((
        created.expect("successful submission attached its lane"),
        operation,
    ))
}

/// Owner-scoped observation router directly driven by [`crate::runtime`] actor event dispatch.
#[derive(Debug)]
pub(crate) struct ObservationRouter {
    revoked: AtomicBool,
    adapter_watch: watch::Sender<AdapterSnapshot>,
    scan: Mutex<ScanDeliveries>,
    connections: Mutex<LaneSet<ConnectionLane>>,
    bonds: Mutex<LaneSet<BondProgressDelivery>>,
    notifications: Mutex<NotificationRoutes>,
    adapter: Mutex<LaneSet<AdapterDelivery>>,
    presence: Mutex<LaneSet<CompanionPresenceDelivery>>,
    #[cfg(test)]
    tap: tests::EventTap,
}

impl ObservationRouter {
    pub(crate) fn new() -> Self {
        let (adapter_watch, _) = watch::channel(AdapterSnapshot::default());
        Self {
            revoked: AtomicBool::new(false),
            adapter_watch,
            scan: Mutex::new(ScanDeliveries::default()),
            connections: Mutex::new(LaneSet::default()),
            bonds: Mutex::new(LaneSet::default()),
            notifications: Mutex::default(),
            adapter: Mutex::new(LaneSet::default()),
            presence: Mutex::new(LaneSet::default()),
            #[cfg(test)]
            tap: tests::EventTap::new(),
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
        submit: impl FnOnce(AttachStart<'_>) -> Result<Arc<StartScanOperation>, BlengError>,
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
        let (delivery, operation) = submit_with_lane(ScanDelivery::new, submit)?;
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
        submit: impl FnOnce(AttachStart<'_>) -> Result<Arc<EnableNotificationsOperation>, BlengError>,
    ) -> Result<NotificationHandoff, LaneSubmissionError> {
        let mut routes = self
            .notifications
            .lock()
            .map_err(|_| LaneSubmissionError::Unavailable)?;
        if self.revoked.load(Ordering::Acquire) {
            return Err(LaneSubmissionError::OwnerRetired);
        }
        let (delivery, operation) =
            submit_with_lane(|id| NotificationDelivery::new(id, source), submit)?;
        routes.install(&delivery);
        Ok(NotificationHandoff {
            operation,
            delivery,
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

    pub(crate) fn expect_operator_disconnect(&self, connect: CommandId, connection: ConnectionId) {
        Self::lock_unpoisoned(&self.connections)
            .for_each_live(|lane| lane.expect_operator_disconnect(connect, connection));
    }

    pub(crate) fn clear_operator_disconnect(
        &self,
        connect: CommandId,
        connection: ConnectionId,
        failed_command: Option<CommandId>,
    ) {
        Self::lock_unpoisoned(&self.connections).for_each_live(|lane| {
            lane.clear_operator_disconnect(connect, connection, failed_command)
        });
    }

    pub(crate) fn mark_connect_failed(&self, connect: CommandId) {
        Self::lock_unpoisoned(&self.connections)
            .for_each_live(|lane| lane.mark_connect_failed(connect));
    }

    /// Ends any observation lanes still attached to a retiring connection when connect fails
    /// after `Connected` without a separate `ConnectionStateChanged(Disconnected)` event.
    pub(crate) fn retire_connection_lanes(&self, connection_id: ConnectionId) {
        let end = BleEvent::ConnectionStateChanged {
            command_id: None,
            connection_id,
            result: bleng_core::ConnectionStateResult::Ok {
                state: bleng_core::ConnectionState::Disconnected,
            },
        };
        Self::fan_out(&self.connections, &end);
        Self::fan_out(&self.bonds, &end);
        Self::lock_unpoisoned(&self.notifications).publish(&end, self.notifications.is_poisoned());
    }

    pub(crate) fn submit_bond(
        &self,
        connection: ConnectionId,
        success_state: BondState,
        submit: impl FnOnce(AttachStart<'_>) -> Result<Arc<BondOperation>, BlengError>,
    ) -> Result<BondHandoff, LaneSubmissionError> {
        self.install_in_set(&self.bonds, || {
            let (lane, operation) = submit_with_lane(
                |id| BondProgressDelivery::new(id, connection, success_state),
                submit,
            )?;
            Ok((Arc::clone(&lane), BondHandoff { operation, lane }))
        })
    }

    fn publish_scan_control(&self, start: CommandId, event: ScanEvent) {
        let mut slot = Self::lock_unpoisoned(&self.scan);
        let poisoned = self.scan.is_poisoned();
        // The matching delivery may be detached and no longer be `slot.current`.
        slot.live.retain(|weak| {
            let Some(delivery) = weak.upgrade() else {
                return false;
            };
            if poisoned {
                delivery.fail_unavailable();
            } else if delivery.start_command_id == start {
                delivery.offer(event.clone());
            }
            true
        });
    }

    /// Move single-destination payloads into their lane. Only control events carry
    /// evidence that the actor still needs after publication.
    pub(crate) fn publish_routed(
        &self,
        event: BleEvent,
        scan_start: Option<CommandId>,
    ) -> Option<BleEvent> {
        if self.revoked.load(Ordering::Acquire) {
            return None;
        }
        #[cfg(test)]
        self.tap.record(&event);
        match event {
            BleEvent::AdvertisementObserved { advertisement } => {
                // The current lane may already belong to a newer submission. Before
                // ScanStarted, only the actor knows which start owns this session.
                let start = scan_start?;
                let slot = Self::lock_unpoisoned(&self.scan);
                if let Some(delivery) = slot.current.upgrade()
                    && delivery.start_command_id == start
                {
                    if self.scan.is_poisoned() {
                        delivery.fail_unavailable();
                    } else {
                        delivery.offer(ScanEvent::Advertisement { advertisement });
                    }
                }
                None
            }
            BleEvent::NotificationReceived {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                value,
            } => {
                let source = NotificationSource {
                    connection: connection_id,
                    session: gatt_session_id,
                    characteristic: characteristic_id,
                };
                Self::lock_unpoisoned(&self.notifications).publish_value(
                    source,
                    subscription_id,
                    value,
                    self.notifications.is_poisoned(),
                );
                None
            }
            event => {
                if let Some(start) = scan_start
                    && let Some(control) = scan_event(&event)
                {
                    self.publish_scan_control(start, control);
                }
                self.publish_event(&event);
                Some(event)
            }
        }
    }

    fn publish_event(&self, event: &BleEvent) {
        match event {
            BleEvent::AdapterSnapshotChanged { snapshot, .. } => {
                self.adapter_watch.send_replace(snapshot.clone());
                Self::fan_out(&self.adapter, event);
            }
            BleEvent::ConnectionStateChanged { .. } => {
                Self::fan_out(&self.connections, event);
                Self::fan_out(&self.bonds, event);
                Self::lock_unpoisoned(&self.notifications)
                    .publish(event, self.notifications.is_poisoned());
            }
            BleEvent::BondStateChanged { .. } | BleEvent::CommandCompleted { .. } => {
                Self::fan_out(&self.bonds, event);
            }
            BleEvent::CompanionPresenceChanged { .. } => {
                Self::fan_out(&self.presence, event);
            }
            BleEvent::NotificationStateChanged { .. } | BleEvent::GattInvalidated { .. } => {
                Self::lock_unpoisoned(&self.notifications)
                    .publish(event, self.notifications.is_poisoned());
            }
            _ => {}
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
        let source = NotificationSource {
            connection,
            session,
            characteristic,
        };
        if let Some(set) = Self::lock_unpoisoned(&self.notifications)
            .0
            .get_mut(&source)
        {
            set.for_each_live(|lane| {
                lane.fail_overflow(connection, session, subscription, characteristic)
            });
        }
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
        for (_, mut set) in notifications.0.drain() {
            set.close_all();
        }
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
