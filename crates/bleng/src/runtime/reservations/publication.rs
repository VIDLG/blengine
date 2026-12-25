use bleng_core::{
    BleEvent, CommandId, ConnectionId, GattCharacteristicId, GattSessionId, SubscriptionId,
};

use super::command_progress::ReconciliationFault;
use super::event_buffer::{BoundedEventBuffer, BufferOutcome};
use crate::runtime::shared::CompletionObserver;

/// Connection-scoped start-observer settlement action queued behind pending
/// sibling cancellations so out-of-band `mark_start_failed()` signals never
/// overtake deferred `ScopedPublication` events.
pub(in crate::runtime) enum DeferredStartAction {
    AcceptCancellation {
        completion: CompletionObserver,
    },
    RecordOperationFailure {
        completion: CompletionObserver,
        cancellation_pending: bool,
    },
    RecordOutcome {
        completion: CompletionObserver,
        succeeded: bool,
        cancellation_pending: bool,
    },
}

impl DeferredStartAction {
    pub(in crate::runtime) fn execute(self) {
        match self {
            Self::AcceptCancellation { completion } => {
                completion.resolve_cancellation_outcome(true);
            }
            Self::RecordOperationFailure {
                completion,
                cancellation_pending,
            } => completion.record_operation_failure(cancellation_pending),
            Self::RecordOutcome {
                completion,
                succeeded,
                cancellation_pending,
            } => completion.record_outcome(succeeded, cancellation_pending),
        }
    }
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
    events: BoundedEventBuffer,
    deferred_start_actions: Vec<DeferredStartAction>,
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

fn is_unsuppressible_terminal(event: &BleEvent) -> bool {
    // Command terminals, link-loss transitions, and native subscription-disabled transitions are
    // authoritative teardown facts that must remain observable even when the originating command
    // was cancelled.
    matches!(
        event,
        BleEvent::CommandCompleted { .. }
            | BleEvent::NotificationStateChanged {
                state: bleng_core::NotificationState::Disabled,
                ..
            }
            | BleEvent::ConnectionStateChanged {
                result: bleng_core::ConnectionStateResult::Ok {
                    state: bleng_core::ConnectionState::Disconnected,
                } | bleng_core::ConnectionStateResult::Err { .. },
                ..
            }
    )
}

impl ScopedPublication {
    pub(super) fn is_empty(&self) -> bool {
        self.events.is_empty() && self.deferred_start_actions.is_empty()
    }

    pub(super) fn defer_start_action(&mut self, action: DeferredStartAction) {
        self.deferred_start_actions.push(action);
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
        if gate.cancellation_accepted_for_event && !is_unsuppressible_terminal(event) {
            return Ok(PublicationDecision::Suppress);
        }
        // A pending control blocks the whole scope. Once the FIFO is non-empty,
        // keep deferring even if this particular event is not command-correlated;
        // otherwise a later event could overtake an earlier buffered event.
        if gate.cancellation_pending || !self.events.is_empty() {
            return Ok(match self.events.push(event.clone())? {
                BufferOutcome::Admitted => PublicationDecision::Defer,
                BufferOutcome::Suppressed => PublicationDecision::Suppress,
                BufferOutcome::OverflowNotification {
                    connection_id,
                    gatt_session_id,
                    subscription_id,
                    characteristic_id,
                } => PublicationDecision::OverflowNotification {
                    connection_id,
                    gatt_session_id,
                    subscription_id,
                    characteristic_id,
                },
            });
        }
        Ok(PublicationDecision::Publish)
    }

    /// Applies one cancellation result and returns both the released public
    /// events and any deferred start-observer actions once no sibling
    /// cancellation still blocks the scope.
    pub(super) fn resolve_with_actions(
        &mut self,
        command_id: CommandId,
        release: PublicationRelease,
    ) -> (Vec<BleEvent>, Vec<DeferredStartAction>) {
        if release.cancellation_accepted {
            // Remove only ordinary events for the accepted cancellation target.
            // Events from sibling commands and authoritative terminals remain.
            self.events.retain(|event| {
                event.command_id() != Some(command_id) || is_unsuppressible_terminal(event)
            });
        }
        if release.another_cancellation_pending {
            // Keep the FIFO and deferred start actions intact for the next
            // resolution; returning empty vectors here does not discard them.
            return (Vec::new(), Vec::new());
        }
        // `take` both preserves the original order and reopens immediate
        // publication for the next event in this scope.
        (
            self.events.take(),
            std::mem::take(&mut self.deferred_start_actions),
        )
    }
}
