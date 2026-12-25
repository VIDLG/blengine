//! Shared bounded split-budget buffer for pre-dispatch and cancellation-deferred events.
//!
//! Control/terminal events have a reserved 16-slot margin (64 total − 48 high-rate data cap) so
//! advertisement bursts or flooding notifications can never exhaust control slots or fault the
//! entire runtime.

use bleng_core::{BleEvent, ConnectionId, GattCharacteristicId, GattSessionId, SubscriptionId};

use super::command_progress::ReconciliationFault;

/// Maximum number of events retained in one pre-dispatch or cancellation-deferred buffer.
const MAX_BUFFERED_EVENTS: usize = 64;
/// Sub-budget for high-rate data events (`AdvertisementObserved` / `NotificationReceived`).
const MAX_BUFFERED_DATA_EVENTS: usize = 48;
/// Upper bound on distinct subscriptions tracked per buffer window.
const MAX_TRACKED_SUBSCRIPTIONS: usize = MAX_BUFFERED_DATA_EVENTS;

fn is_high_rate_data_event(event: &BleEvent) -> bool {
    matches!(
        event,
        BleEvent::AdvertisementObserved { .. } | BleEvent::NotificationReceived { .. }
    )
}

pub(super) enum BufferOutcome {
    Admitted,
    Suppressed,
    OverflowNotification {
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        subscription_id: SubscriptionId,
        characteristic_id: GattCharacteristicId,
    },
}

type SubscriptionKey = (ConnectionId, GattSessionId, SubscriptionId);

#[derive(Default)]
pub(super) struct BoundedEventBuffer {
    events: Vec<BleEvent>,
    /// Subscriptions already failed with `ValueOverflow` during this deferral window; further
    /// notifications for them are suppressed immediately instead of refilling shared slots.
    overflowed_subscriptions: Vec<SubscriptionKey>,
    /// Subscriptions for which at least one `NotificationReceived` event was evicted, suppressed,
    /// or purged during this buffer window. Used on rejected `EnableNotifications` dispatch so
    /// post-terminal suppression or control-event purging can never erase contradictory values.
    discarded_subscriptions: Vec<SubscriptionKey>,
    /// Sticky fail-closed latch set if more than `MAX_TRACKED_SUBSCRIPTIONS` distinct keys were
    /// discarded in one buffer window.
    discarded_overflow: bool,
}

impl BoundedEventBuffer {
    pub(super) fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub(super) fn iter(&self) -> std::slice::Iter<'_, BleEvent> {
        self.events.iter()
    }

    pub(super) fn retain(&mut self, predicate: impl FnMut(&BleEvent) -> bool) {
        self.events.retain(predicate);
    }

    pub(super) fn take(&mut self) -> Vec<BleEvent> {
        self.overflowed_subscriptions.clear();
        self.discarded_subscriptions.clear();
        self.discarded_overflow = false;
        std::mem::take(&mut self.events)
    }

    pub(super) fn has_discarded_subscription(&self, key: SubscriptionKey) -> bool {
        self.discarded_overflow || self.discarded_subscriptions.contains(&key)
    }

    fn record_discarded(&mut self, key: SubscriptionKey) {
        if self.discarded_overflow || self.discarded_subscriptions.contains(&key) {
            return;
        }
        if self.discarded_subscriptions.len() < MAX_TRACKED_SUBSCRIPTIONS {
            self.discarded_subscriptions.push(key);
        } else {
            self.discarded_overflow = true;
        }
    }

    fn record_overflowed(&mut self, key: SubscriptionKey) -> Result<(), ReconciliationFault> {
        if !self.overflowed_subscriptions.contains(&key) {
            if self.overflowed_subscriptions.len() >= MAX_TRACKED_SUBSCRIPTIONS {
                return Err(ReconciliationFault::BufferOverflow);
            }
            self.overflowed_subscriptions.push(key);
        }
        self.record_discarded(key);
        Ok(())
    }

    fn purge_dead_post_terminal_notifications(&mut self) -> bool {
        let mut keep = Vec::with_capacity(self.events.len());
        let mut purged_keys: Vec<SubscriptionKey> = Vec::new();
        for (index, event) in self.events.iter().enumerate() {
            let dead_key = match event {
                BleEvent::NotificationReceived {
                    connection_id,
                    gatt_session_id,
                    subscription_id,
                    ..
                } if super::has_earlier_subscription_terminal(
                    &self.events[..index],
                    *connection_id,
                    *gatt_session_id,
                    *subscription_id,
                ) =>
                {
                    Some((*connection_id, *gatt_session_id, *subscription_id))
                }
                _ => None,
            };
            keep.push(dead_key.is_none());
            if let Some(key) = dead_key {
                purged_keys.push(key);
            }
        }
        let purged = !purged_keys.is_empty();
        if purged {
            for key in purged_keys {
                self.record_discarded(key);
            }
            let mut keep_iter = keep.into_iter();
            self.events.retain(|_| keep_iter.next().unwrap_or(true));
        }
        purged
    }

    fn select_notification_victim(
        &self,
        incoming_key: SubscriptionKey,
        incoming_char: GattCharacteristicId,
    ) -> (SubscriptionKey, GattCharacteristicId) {
        let mut counts: Vec<(SubscriptionKey, GattCharacteristicId, usize)> = Vec::new();
        for existing in &self.events {
            if let BleEvent::NotificationReceived {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                ..
            } = existing
            {
                let key = (*connection_id, *gatt_session_id, *subscription_id);
                if let Some(entry) = counts.iter_mut().find(|(k, _, _)| *k == key) {
                    entry.2 += 1;
                } else {
                    counts.push((key, *characteristic_id, 1));
                }
            }
        }
        let mut best: Option<(SubscriptionKey, GattCharacteristicId, usize)> = None;
        for (key, characteristic_id, count) in counts {
            let replace = match best {
                None => true,
                Some((best_key, _, best_count)) => {
                    count > best_count
                        || (count == best_count && key == incoming_key && best_key != incoming_key)
                }
            };
            if replace {
                best = Some((key, characteristic_id, count));
            }
        }
        match best {
            Some((key, characteristic_id, _)) => (key, characteristic_id),
            None => (incoming_key, incoming_char),
        }
    }

    pub(super) fn push(&mut self, event: BleEvent) -> Result<BufferOutcome, ReconciliationFault> {
        if let BleEvent::NotificationReceived {
            connection_id,
            gatt_session_id,
            subscription_id,
            ..
        } = &event
        {
            let key = (*connection_id, *gatt_session_id, *subscription_id);
            if self.overflowed_subscriptions.contains(&key) {
                return Ok(BufferOutcome::Suppressed);
            }
        }
        if is_high_rate_data_event(&event) {
            let buffered_data = self
                .events
                .iter()
                .filter(|existing| is_high_rate_data_event(existing))
                .count();
            if buffered_data >= MAX_BUFFERED_DATA_EVENTS || self.events.len() >= MAX_BUFFERED_EVENTS
            {
                return Ok(match event {
                    BleEvent::AdvertisementObserved { .. } => BufferOutcome::Suppressed,
                    BleEvent::NotificationReceived {
                        connection_id,
                        gatt_session_id,
                        subscription_id,
                        characteristic_id,
                        value,
                    } => {
                        if super::has_earlier_subscription_terminal(
                            &self.events,
                            connection_id,
                            gatt_session_id,
                            subscription_id,
                        ) {
                            self.record_discarded((
                                connection_id,
                                gatt_session_id,
                                subscription_id,
                            ));
                            BufferOutcome::Suppressed
                        } else {
                            if self.purge_dead_post_terminal_notifications() {
                                let remaining_data = self
                                    .events
                                    .iter()
                                    .filter(|existing| is_high_rate_data_event(existing))
                                    .count();
                                if remaining_data < MAX_BUFFERED_DATA_EVENTS
                                    && self.events.len() < MAX_BUFFERED_EVENTS
                                {
                                    self.events.push(BleEvent::NotificationReceived {
                                        connection_id,
                                        gatt_session_id,
                                        subscription_id,
                                        characteristic_id,
                                        value,
                                    });
                                    return Ok(BufferOutcome::Admitted);
                                }
                            }
                            let incoming_key = (connection_id, gatt_session_id, subscription_id);
                            let (victim_key, victim_char) =
                                self.select_notification_victim(incoming_key, characteristic_id);
                            self.record_overflowed(victim_key)?;
                            self.events.retain(|existing| {
                                !matches!(
                                    existing,
                                    BleEvent::NotificationReceived {
                                        connection_id: c,
                                        gatt_session_id: g,
                                        subscription_id: s,
                                        ..
                                    } if (*c, *g, *s) == victim_key
                                )
                            });
                            if victim_key != incoming_key {
                                self.events.push(BleEvent::NotificationReceived {
                                    connection_id,
                                    gatt_session_id,
                                    subscription_id,
                                    characteristic_id,
                                    value,
                                });
                            }
                            BufferOutcome::OverflowNotification {
                                connection_id: victim_key.0,
                                gatt_session_id: victim_key.1,
                                subscription_id: victim_key.2,
                                characteristic_id: victim_char,
                            }
                        }
                    }
                    _ => unreachable!(),
                });
            }
        } else if self.events.len() >= MAX_BUFFERED_EVENTS
            && (!self.purge_dead_post_terminal_notifications()
                || self.events.len() >= MAX_BUFFERED_EVENTS)
        {
            return Err(ReconciliationFault::BufferOverflow);
        }
        self.events.push(event);
        Ok(BufferOutcome::Admitted)
    }
}
