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

#[derive(Default)]
pub(super) struct BoundedEventBuffer {
    events: Vec<BleEvent>,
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
        std::mem::take(&mut self.events)
    }

    pub(super) fn push(&mut self, event: BleEvent) -> Result<BufferOutcome, ReconciliationFault> {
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
                        ..
                    } => {
                        if super::has_earlier_subscription_terminal(
                            &self.events,
                            connection_id,
                            gatt_session_id,
                            subscription_id,
                        ) {
                            BufferOutcome::Suppressed
                        } else {
                            BufferOutcome::OverflowNotification {
                                connection_id,
                                gatt_session_id,
                                subscription_id,
                                characteristic_id,
                            }
                        }
                    }
                    _ => unreachable!(),
                });
            }
        } else if self.events.len() >= MAX_BUFFERED_EVENTS {
            return Err(ReconciliationFault::BufferOverflow);
        }
        self.events.push(event);
        Ok(BufferOutcome::Admitted)
    }
}
