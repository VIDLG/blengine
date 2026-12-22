use bleng_core::{
    BleEvent, CommandId, ConnectionId, GattCharacteristicId, GattSessionId, SubscriptionId,
};

use super::command_progress::ReconciliationFault;

/// Maximum number of public events retained by one connection or scan scope
/// while cancellation ordering is unresolved.
const MAX_DEFERRED_PUBLIC_EVENTS_PER_SCOPE: usize = 64;
/// Sub-budget for high-rate data events (`AdvertisementObserved` / `NotificationReceived`) so a
/// noisy peripheral burst never starves control/terminal events or faults the entire runtime.
const MAX_DEFERRED_DATA_EVENTS_PER_SCOPE: usize = 48;

fn is_high_rate_data_event(event: &BleEvent) -> bool {
    matches!(
        event,
        BleEvent::AdvertisementObserved { .. } | BleEvent::NotificationReceived { .. }
    )
}

/// Publication ordering owned by one connection or scan session. Pending
/// control delays the whole scope so passive teardown cannot overtake earlier
/// success. Owners supply their existing progress facts; this is not a routing
/// registry.
#[derive(Default)]
pub(super) struct ScopedPublication {
    // This is a scope-wide FIFO, not a per-command queue. A passive event may
    // have no command ID but still must not overtake an unresolved cancellation
    // in the same connection or scan session.
    events: Vec<BleEvent>,
}

/// Independent facts selected by the owning reservation for one publication
/// decision. An accepted target cancellation and another pending cancellation
/// can coexist, so these facts must remain separate.
#[derive(Clone, Copy)]
pub(super) struct PublicationGate {
    pub(super) cancellation_accepted_for_event: bool,
    pub(super) cancellation_pending: bool,
}

/// Facts needed when one cancellation control result releases a publication
/// scope. The two fields describe different things: whether this command was
/// accepted, and whether another cancellation still blocks the scope.
#[derive(Clone, Copy)]
pub(super) struct PublicationRelease {
    pub(super) cancellation_accepted: bool,
    pub(super) another_cancellation_pending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime) enum PublicationDecision {
    /// Publish the event immediately.
    Publish,
    /// Retain the event and publish it after the pending control is resolved.
    Defer,
    /// Deliberately suppress a non-terminal event belonging to an accepted
    /// cancellation request (or an overflowing lossy advertisement).
    Suppress,
    /// High-rate notification burst exceeded the deferred data sub-budget; fail only this
    /// subscription with `ValueOverflow` without disrupting sibling links or the runtime.
    OverflowNotification {
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        subscription_id: SubscriptionId,
        characteristic_id: GattCharacteristicId,
    },
}

impl ScopedPublication {
    delegate::delegate! {
        to self.events {
            pub(super) fn is_empty(&self) -> bool;
        }
    }

    /// Chooses the public disposition for one event. Internal evidence is
    /// recorded separately; this method only controls app-facing publication.
    pub(super) fn decide(
        &mut self,
        event: &BleEvent,
        gate: PublicationGate,
    ) -> Result<PublicationDecision, ReconciliationFault> {
        // Accepted cancellation suppresses ordinary events for that command,
        // but never its terminal. The terminal remains the authoritative end
        // of the operation even when the caller stopped waiting for it.
        if gate.cancellation_accepted_for_event
            && !matches!(event, BleEvent::CommandCompleted { .. })
        {
            return Ok(PublicationDecision::Suppress);
        }
        // A pending control blocks the whole scope. Once the FIFO is non-empty,
        // keep deferring even if this particular event is not command-correlated;
        // otherwise a later event could overtake an earlier buffered event.
        if gate.cancellation_pending || !self.events.is_empty() {
            if is_high_rate_data_event(event) {
                let buffered_data = self
                    .events
                    .iter()
                    .filter(|existing| is_high_rate_data_event(existing))
                    .count();
                if buffered_data >= MAX_DEFERRED_DATA_EVENTS_PER_SCOPE
                    || self.events.len() >= MAX_DEFERRED_PUBLIC_EVENTS_PER_SCOPE
                {
                    return Ok(match event {
                        BleEvent::AdvertisementObserved { .. } => PublicationDecision::Suppress,
                        BleEvent::NotificationReceived {
                            connection_id,
                            gatt_session_id,
                            subscription_id,
                            characteristic_id,
                            ..
                        } => {
                            if super::has_earlier_subscription_terminal(
                                &self.events,
                                *connection_id,
                                *gatt_session_id,
                                *subscription_id,
                            ) {
                                PublicationDecision::Suppress
                            } else {
                                PublicationDecision::OverflowNotification {
                                    connection_id: *connection_id,
                                    gatt_session_id: *gatt_session_id,
                                    subscription_id: *subscription_id,
                                    characteristic_id: *characteristic_id,
                                }
                            }
                        }
                        _ => unreachable!(),
                    });
                }
            } else if self.events.len() >= MAX_DEFERRED_PUBLIC_EVENTS_PER_SCOPE {
                return Err(ReconciliationFault::BufferOverflow);
            }
            self.events.push(event.clone());
            return Ok(PublicationDecision::Defer);
        }
        Ok(PublicationDecision::Publish)
    }

    /// Applies one cancellation result and releases public events when the
    /// entire scope is no longer blocked. The current result may be complete
    /// while another command in the same scope still has pending control.
    pub(super) fn resolve(
        &mut self,
        command_id: CommandId,
        release: PublicationRelease,
    ) -> Vec<BleEvent> {
        if release.cancellation_accepted {
            // Remove only ordinary events for the accepted cancellation target.
            // Events from sibling commands and the target's terminal remain.
            self.events.retain(|event| {
                event.command_id() != Some(command_id)
                    || matches!(event, BleEvent::CommandCompleted { .. })
            });
        }
        if release.another_cancellation_pending {
            // Keep the FIFO intact for the next resolution; returning an empty
            // vector here does not mean the buffered events were discarded.
            return Vec::new();
        }
        // `take` both preserves the original order and reopens immediate
        // publication for the next event in this scope.
        std::mem::take(&mut self.events)
    }
}
