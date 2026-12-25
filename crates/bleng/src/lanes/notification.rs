//! Bounded, single-pending-pull delivery for one notification subscription.
//!
//! Normal stream end (`Disabled`, `GattInvalidated`, `ConnectionClosed`) preserves unread values so a
//! consumer drains every delivered notification in order before observing `Ended(reason)`.
//! Failure (`Overflow`, `OwnerRetired`, `Detached`, `Unavailable`, `ConflictingSource`) clears the
//! buffer and fails closed immediately.

use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};

use bleng_core::NotificationEndReason;
use bleng_core::{
    BleEvent, CommandId, ConnectionId, ConnectionState, ConnectionStateResult,
    GattCharacteristicId, GattSessionId, SubscriptionId,
};
use tokio::sync::Notify;

use super::pull_guard::PullGuard;
use crate::EnableNotificationsOperation;

/// The original enable operation plus the lane registered before it was submitted.
pub struct NotificationHandoff {
    pub operation: Arc<EnableNotificationsOperation>,
    pub delivery: Arc<NotificationDelivery>,
}

/// A consumer that cannot keep up is a failure of this stream, not a silent drop.
pub const MAX_NOTIFICATION_VALUES: usize = 512;
pub const MAX_NOTIFICATION_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationDeliveryError {
    /// Another notification pull is already pending on this lane.
    PullBusy,
    /// Enabling the subscription failed before observation could start.
    StartFailed,
    /// The backlog exceeded [`MAX_NOTIFICATION_VALUES`].
    ValueOverflow,
    /// The backlog exceeded [`MAX_NOTIFICATION_BYTES`].
    ByteOverflow,
    /// The owner retired; the subscription no longer exists.
    OwnerRetired,
    /// The caller released this observation endpoint.
    Detached,
    /// Delivery bookkeeping was poisoned or the owner dropped it.
    Unavailable,
    /// An event claimed this lane's enable command but named another attribute.
    ConflictingSource,
}

/// Which attribute/session this lane observes. Known at submit time, unlike the subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NotificationSource {
    pub connection: ConnectionId,
    pub session: GattSessionId,
    pub characteristic: GattCharacteristicId,
}

/// One delivered observation. `Ended` is a terminal, never a synthetic value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationEvent {
    /// One characteristic value exactly as the backend reported it.
    Value { value: Vec<u8> },
    /// The subscription itself ended, so no further value can arrive.
    Ended(NotificationEnd),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotificationEnd {
    pub reason: NotificationEndReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotificationDeliverySnapshot {
    pub queued_values: u64,
    pub queued_bytes: u64,
    pub bound: bool,
    pub pull_pending: bool,
}

#[derive(Debug, Default)]
struct DeliveryState {
    bound: Option<SubscriptionId>,
    /// Subscription IDs whose ingress values were dropped before `NotificationStateChanged(Enabled)`
    /// bound `bound`. Once this lane binds to one of these IDs, it fails closed immediately.
    overflowed_before_bind: Vec<SubscriptionId>,
    values: VecDeque<Vec<u8>>,
    bytes: u64,
    /// Independent of delivery failure: a detached or overflowed lane can still need disable.
    native_end: Option<NotificationEndReason>,
    /// A later disable or close must not erase an overflow.
    terminal: Option<Result<NotificationEnd, NotificationDeliveryError>>,
    /// Once a consumer has observed a normal `Ended(_)` terminal, a late `start_failed`
    /// signal must never retroactively mutate that retained terminal into `Err(StartFailed)`.
    terminal_observed: bool,
}

impl DeliveryState {
    fn pop_value(&mut self) -> Option<NotificationEvent> {
        let value = self.values.pop_front()?;
        self.bytes -= value.len() as u64;
        Some(NotificationEvent::Value { value })
    }

    fn clear(&mut self) {
        self.values.clear();
        self.bytes = 0;
    }

    fn fail(&mut self, error: NotificationDeliveryError) {
        self.clear();
        if !matches!(self.terminal, Some(Err(_))) {
            self.terminal = Some(Err(error));
        }
    }

    fn end(&mut self, reason: NotificationEndReason) {
        self.native_end.get_or_insert(reason);
        // Normal end preserves buffered values so consumers drain them in order before `Ended`.
        if self.terminal.is_none() {
            self.terminal = Some(Ok(NotificationEnd { reason }));
        }
    }
}

/// One owner/subscription-bound observation endpoint.
pub struct NotificationDelivery {
    enable_command_id: CommandId,
    pub(super) source: NotificationSource,
    state: Mutex<DeliveryState>,
    changed: Notify,
    pulling: AtomicBool,
    start_failed: AtomicBool,
}

impl std::fmt::Debug for NotificationDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotificationDelivery")
            .field("enable_command_id", &self.enable_command_id)
            .field("source", &self.source)
            .field("state", &self.state)
            .field("pulling", &self.pulling)
            .field("start_failed", &self.start_failed)
            .finish()
    }
}

impl crate::runtime::StartFailureTarget for NotificationDelivery {
    fn mark_start_failed(&self) {
        self.start_failed.store(true, Ordering::Release);
        self.changed.notify_one();
    }
}

impl NotificationDelivery {
    pub(crate) fn new(enable_command_id: CommandId, source: NotificationSource) -> Self {
        Self {
            enable_command_id,
            source,
            state: Mutex::new(DeliveryState::default()),
            changed: Notify::new(),
            pulling: AtomicBool::new(false),
            start_failed: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, DeliveryState> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| {
            let mut state = poisoned.into_inner();
            state.fail(NotificationDeliveryError::Unavailable);
            self.changed.notify_one();
            state
        });
        if self.start_failed.load(Ordering::Acquire)
            && (state.terminal.is_none()
                || (!state.terminal_observed
                    && state.bound.is_none()
                    && matches!(state.terminal, Some(Ok(_)))))
        {
            state.fail(NotificationDeliveryError::StartFailed);
        }
        state
    }

    pub fn observed_subscription_id(&self) -> Option<SubscriptionId> {
        self.lock().bound
    }

    /// First confirmed end of this subscription identity, without pulling any event.
    /// Local detach and delivery errors alone do not prove native retirement.
    pub fn native_end_reason(&self) -> Option<NotificationEndReason> {
        self.lock().native_end
    }

    /// Whether this subscription no longer needs native disable, independent of unread events.
    pub fn is_native_ended(&self) -> bool {
        self.native_end_reason().is_some()
    }

    /// Moves a single notification payload into the unique lane bound to `subscription_id`
    /// without cloning its `Vec<u8>`.
    pub(crate) fn offer_value(&self, subscription_id: SubscriptionId, slot: &mut Option<Vec<u8>>) {
        let mut state = self.lock();
        if state.terminal.is_some() || state.bound != Some(subscription_id) {
            return;
        }
        let Some(value) = slot.take() else {
            return;
        };
        if state.values.len() >= MAX_NOTIFICATION_VALUES {
            state.fail(NotificationDeliveryError::ValueOverflow);
        } else {
            let bytes = state.bytes.saturating_add(value.len() as u64);
            if bytes > MAX_NOTIFICATION_BYTES {
                state.fail(NotificationDeliveryError::ByteOverflow);
            } else {
                state.bytes = bytes;
                state.values.push_back(value);
            }
        }
        drop(state);
        self.changed.notify_one();
    }

    /// Offers one canonical event. Only this lane's own source and subscription are accepted.
    pub(crate) fn offer(&self, event: &BleEvent) {
        if let BleEvent::NotificationReceived {
            connection_id,
            gatt_session_id,
            subscription_id,
            characteristic_id,
            value,
        } = event
        {
            if self.matches_source(*connection_id, *gatt_session_id, *characteristic_id) {
                let mut slot = Some(value.clone());
                self.offer_value(*subscription_id, &mut slot);
            }
            return;
        }
        let mut state = self.lock();
        match event {
            BleEvent::NotificationStateChanged {
                command_id,
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                state: notification,
            } => {
                let identity_matches =
                    self.matches_source(*connection_id, *gatt_session_id, *characteristic_id);
                if state.bound.is_none() {
                    // Even a locally detached observer must learn the native disable target.
                    if *command_id != self.enable_command_id
                        || !matches!(notification, bleng_core::NotificationState::Enabled { .. })
                    {
                        return;
                    }
                    if !identity_matches {
                        state.fail(NotificationDeliveryError::ConflictingSource);
                        drop(state);
                        self.changed.notify_one();
                        return;
                    }
                    state.bound = Some(*subscription_id);
                    if state.overflowed_before_bind.contains(subscription_id) {
                        state.overflowed_before_bind.clear();
                        state.fail(NotificationDeliveryError::ValueOverflow);
                        drop(state);
                        self.changed.notify_one();
                        return;
                    }
                    state.overflowed_before_bind.clear();
                } else if !identity_matches || state.bound != Some(*subscription_id) {
                    return;
                }
                if matches!(notification, bleng_core::NotificationState::Disabled) {
                    state.end(NotificationEndReason::Disabled);
                }
            }
            BleEvent::ConnectionStateChanged {
                connection_id,
                result,
                ..
            } if *connection_id == self.source.connection
                && matches!(
                    result,
                    ConnectionStateResult::Err { .. }
                        | ConnectionStateResult::Ok {
                            state: ConnectionState::Disconnected
                        }
                ) =>
            {
                state.end(NotificationEndReason::ConnectionClosed);
            }
            BleEvent::GattInvalidated {
                connection_id,
                gatt_session_id,
            } if *connection_id == self.source.connection
                && *gatt_session_id == self.source.session =>
            {
                state.end(NotificationEndReason::GattInvalidated);
            }
            _ => return,
        }
        drop(state);
        self.changed.notify_one();
    }

    fn matches_source(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        characteristic: GattCharacteristicId,
    ) -> bool {
        self.source
            == NotificationSource {
                connection,
                session,
                characteristic,
            }
    }

    /// Fails this lane with an overflow when it is bound to `subscription` on `session`, or records
    /// the overflow for an unbound lane observing the same `(connection, session, characteristic)`
    /// so it fails closed as soon as `NotificationStateChanged(Enabled)` binds `subscription`.
    pub(crate) fn fail_overflow(
        &self,
        connection: ConnectionId,
        session: GattSessionId,
        subscription: SubscriptionId,
        characteristic: GattCharacteristicId,
    ) {
        if !self.matches_source(connection, session, characteristic) {
            return;
        }
        let mut state = self.lock();
        if state.terminal.is_some() {
            return;
        }
        if state.bound == Some(subscription) {
            state.fail(NotificationDeliveryError::ValueOverflow);
            drop(state);
            self.changed.notify_one();
            return;
        }
        if state.bound.is_none() && !state.overflowed_before_bind.contains(&subscription) {
            if state.overflowed_before_bind.len() >= MAX_NOTIFICATION_VALUES {
                // Losing an id here could silently accept a truncated stream after binding.
                state.overflowed_before_bind.clear();
                state.fail(NotificationDeliveryError::ValueOverflow);
                drop(state);
                self.changed.notify_one();
                return;
            }
            state.overflowed_before_bind.push(subscription);
        }
    }

    /// The owner retired: this subscription cannot outlive it.
    pub(crate) fn close(&self) {
        let mut state = self.lock();
        state
            .native_end
            .get_or_insert(NotificationEndReason::OwnerClosed);
        state.fail(NotificationDeliveryError::OwnerRetired);
        drop(state);
        self.changed.notify_one();
    }

    pub(crate) fn fail_unavailable(&self) {
        self.lock().fail(NotificationDeliveryError::Unavailable);
        self.changed.notify_one();
    }

    /// Ends observation only. The native subscription and the original disable remain independent.
    pub fn detach(&self) {
        self.lock().fail(NotificationDeliveryError::Detached);
        self.changed.notify_one();
    }

    /// Cancel-safe pending pull. Dropping this future never cancels the subscription.
    pub async fn next_event(&self) -> Result<NotificationEvent, NotificationDeliveryError> {
        self.pull(|_, first| first).await
    }

    /// Cancel-safe batched pull: waits for at least one item, then takes up to `max` (≥ 1) in
    /// order without waiting again. A normal end is appended after the last buffered value when
    /// it fits, so a consumer that drains batches still sees every value before `Ended`; a
    /// failure (which already cleared the backlog) is the whole answer. One crossing can therefore
    /// carry a burst instead of one value, which is what keeps a slow foreign consumer from
    /// overflowing the lane.
    pub async fn next_events(
        &self,
        max: usize,
    ) -> Result<Vec<NotificationEvent>, NotificationDeliveryError> {
        let max = max.max(1);
        self.pull(|state, first| {
            let mut batch = Vec::with_capacity(max.min(state.values.len() + 2));
            let ended = matches!(first, NotificationEvent::Ended(_));
            batch.push(first);
            if !ended {
                while batch.len() < max {
                    if let Some(value) = state.pop_value() {
                        batch.push(value);
                    } else {
                        if let Some(Ok(end)) = state.terminal {
                            state.terminal_observed = true;
                            batch.push(NotificationEvent::Ended(end));
                        }
                        break;
                    }
                }
            }
            batch
        })
        .await
    }

    async fn pull<T>(
        &self,
        take: impl FnOnce(&mut DeliveryState, NotificationEvent) -> T,
    ) -> Result<T, NotificationDeliveryError> {
        let Some(_pull) = PullGuard::acquire(&self.pulling) else {
            return Err(NotificationDeliveryError::PullBusy);
        };
        loop {
            let changed = self.changed.notified();
            {
                let mut state = self.lock();
                if let Some(first) = state.pop_value() {
                    return Ok(take(&mut state, first));
                }
                if let Some(terminal) = state.terminal {
                    let end = terminal?;
                    state.terminal_observed = true;
                    return Ok(take(&mut state, NotificationEvent::Ended(end)));
                }
            }
            changed.await;
        }
    }

    pub fn snapshot(&self) -> NotificationDeliverySnapshot {
        let state = self.lock();
        NotificationDeliverySnapshot {
            queued_values: state.values.len() as u64,
            queued_bytes: state.bytes,
            bound: state.bound.is_some(),
            pull_pending: self.pulling.load(Ordering::Acquire),
        }
    }
}

#[cfg(test)]
#[path = "notification_tests.rs"]
mod tests;
