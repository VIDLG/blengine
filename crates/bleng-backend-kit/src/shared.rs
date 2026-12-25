//! Mutate under the lock, deliver the events after it.
//!
//! Every backend has the same threading problem: commands may arrive on any thread, platform
//! callbacks arrive on whichever thread the framework uses, and both mutate the same state — but the
//! event sink is caller-owned and may re-enter the backend, so it must never be called while the
//! state lock is held. This module is the one implementation of that rule.
//!
//! Delivery is decided from the ingress the state had **inside** the mutation: events a mutation
//! produced are delivered if that mutation could still see a sink, and nothing is delivered for a
//! mutation that found itself retired. A closed or refusing sink is reported, never retried.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bleng_core::{BackendEventIngressHandle, BleEvent, CommandId, EventIngressStatus};

/// Bounded ring buffer of recently emitted `CommandCompleted` IDs.
///
/// Backends embed this in their state and call [`Self::observe_events`] from
/// [`EventSink::observe_emitted`] so `cancel_operation` answers `CancelOutcome::AlreadyTerminal`
/// instead of `NotInFlight` during completion-vs-cancel races.
#[derive(Debug, Default)]
pub struct CompletedHistory {
    commands: VecDeque<CommandId>,
}

const COMPLETED_COMMAND_HISTORY: usize = 256;

impl CompletedHistory {
    pub fn new() -> Self {
        Self {
            commands: VecDeque::new(),
        }
    }

    pub fn record(&mut self, command_id: CommandId) {
        if self.commands.contains(&command_id) {
            return;
        }
        if self.commands.len() >= COMPLETED_COMMAND_HISTORY {
            self.commands.pop_front();
        }
        self.commands.push_back(command_id);
    }

    pub fn observe_events(&mut self, events: &[BleEvent]) {
        for event in events {
            if let BleEvent::CommandCompleted { command_id, .. } = event {
                self.record(*command_id);
            }
        }
    }

    pub fn contains(&self, command_id: CommandId) -> bool {
        self.commands.contains(&command_id)
    }

    pub fn clear(&mut self) {
        self.commands.clear();
    }
}

/// What a backend's state must expose for its events to be delivered.
pub trait EventSink {
    fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>>;
    /// Optional hook called under the state lock right before newly produced events are queued.
    fn observe_emitted(&mut self, _events: &[BleEvent]) {}
}

#[derive(Default)]
struct DeliveryQueue {
    draining: bool,
    pending: VecDeque<(Option<Arc<BackendEventIngressHandle>>, Vec<BleEvent>)>,
}

/// Releases the drainer role if delivery unwinds. The normal exit releases it under the same lock
/// acquisition that observed the empty queue (see [`Shared::act`]), so this guard only matters for a
/// panic escaping `deliver`.
struct DrainGuard<'a> {
    queue: &'a Mutex<DeliveryQueue>,
    armed: bool,
}

impl Drop for DrainGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            queue.draining = false;
        }
    }
}

/// Handle returned by [`Shared::act_deferred`] representing an optional caller-driven drain of
/// `delivery_queue`. Call [`DeferredDrain::flush`] only after releasing any external locks held
/// around the state mutation (e.g., a backend `ProcessLease` guard).
pub struct DeferredDrain<'a> {
    guard: Option<DrainGuard<'a>>,
}

impl DeferredDrain<'_> {
    /// Drains queued events to the event sink with zero locks held.
    pub fn flush(mut self) {
        let Some(mut guard) = self.guard.take() else {
            return;
        };
        let queue_mutex = guard.queue;
        loop {
            let batch = {
                let mut queue = queue_mutex.lock().unwrap_or_else(PoisonError::into_inner);
                let batch = queue.pending.pop_front();
                if batch.is_none() {
                    // Give up the role while still holding the lock that saw the queue empty:
                    // a producer that enqueues after this point sees `draining == false` and
                    // drains its own batch. Clearing it later (after unlocking) would let that
                    // producer see a stale `true` and strand its events until an unrelated act.
                    queue.draining = false;
                    guard.armed = false;
                }
                batch
            };
            let Some((ingress, events)) = batch else {
                break;
            };
            deliver(ingress, events);
        }
    }
}

/// The shared state of one backend.
pub struct Shared<S: EventSink> {
    state: Mutex<S>,
    delivery_queue: Mutex<DeliveryQueue>,
}

impl<S: EventSink> Shared<S> {
    pub fn new(state: S) -> Self {
        Self {
            state: Mutex::new(state),
            delivery_queue: Mutex::new(DeliveryQueue::default()),
        }
    }

    /// Takes the state lock. A panicking mutation poisons it, and the next caller gets the state back
    /// rather than a second panic: a backend that survives one bad callback is worth more than one
    /// that cascades.
    pub fn lock(&self) -> MutexGuard<'_, S> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs one state mutation atomically under the state lock and enqueues any events produced,
    /// returning a [`DeferredDrain`] handle so callers holding an outer lock (such as a process
    /// lease mutex) can release that outer lock before invoking `on_event` callbacks.
    ///
    /// When the closure emits no events, `delivery_queue` is left untouched so a caller that drops
    /// the returned `DeferredDrain` without flushing can neither become drainer for an unrelated
    /// batch nor strand events queued by concurrent threads.
    pub fn act_deferred<T>(
        &self,
        action: impl FnOnce(&mut S, &mut Vec<BleEvent>) -> T,
    ) -> (T, DeferredDrain<'_>) {
        self.act_inner(action, false)
    }

    /// Runs one state mutation and delivers whatever events it produced, after unlocking.
    ///
    /// Events are queued into `delivery_queue` while the state lock is held so concurrent threads
    /// always deliver in the exact causal order of their state mutations, while `ingress.push` runs
    /// with zero locks held (preventing re-entrant deadlocks).
    pub fn act<T>(&self, action: impl FnOnce(&mut S, &mut Vec<BleEvent>) -> T) -> T {
        let (result, drain) = self.act_inner(action, true);
        drain.flush();
        result
    }

    fn act_inner<T>(
        &self,
        action: impl FnOnce(&mut S, &mut Vec<BleEvent>) -> T,
        drain_if_empty: bool,
    ) -> (T, DeferredDrain<'_>) {
        let (result, become_drainer) = {
            let mut state = self.lock();
            let mut events = Vec::new();
            let result = action(&mut state, &mut events);
            let (ingress, will_deliver) = if events.is_empty() {
                (None, false)
            } else {
                let ingress = state.ingress();
                let deliver = ingress.is_some();
                (ingress, deliver)
            };
            if will_deliver {
                state.observe_emitted(&events);
            }
            if !will_deliver && !drain_if_empty {
                (result, false)
            } else {
                let mut queue = self
                    .delivery_queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if will_deliver {
                    queue.pending.push_back((ingress, events));
                }
                let become_drainer = !queue.draining && !queue.pending.is_empty();
                if become_drainer {
                    queue.draining = true;
                }
                (result, become_drainer)
            }
        };
        let guard = become_drainer.then_some(DrainGuard {
            queue: &self.delivery_queue,
            armed: true,
        });
        (result, DeferredDrain { guard })
    }
}

/// Pushes collected events; a closed or refusing sink is reported, never silently retried.
pub fn deliver(ingress: Option<Arc<BackendEventIngressHandle>>, events: Vec<BleEvent>) {
    let Some(ingress) = ingress else {
        return;
    };
    for event in events {
        if let status @ (EventIngressStatus::Closed
        | EventIngressStatus::InvalidEvent { .. }
        | EventIngressStatus::DownstreamFailed { .. }) = ingress.push(event)
        {
            tracing::warn!(
                target: "bleng_backend_kit::ingress",
                diagnostic = "event_not_delivered",
                status = ?status,
                "canonical event was not delivered"
            );
        }
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
