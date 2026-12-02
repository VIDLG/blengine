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

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use blehub::{BackendEventIngressHandle, BleEvent, EventIngressStatus};

/// What a backend's state must expose for its events to be delivered.
pub trait EventSink {
    fn ingress(&self) -> Option<Arc<BackendEventIngressHandle>>;
}

/// The shared state of one backend.
pub struct Shared<S: EventSink> {
    state: Mutex<S>,
}

impl<S: EventSink> Shared<S> {
    pub fn new(state: S) -> Self {
        Self {
            state: Mutex::new(state),
        }
    }

    /// Takes the state lock. A panicking mutation poisons it, and the next caller gets the state back
    /// rather than a second panic: a backend that survives one bad callback is worth more than one
    /// that cascades.
    pub fn lock(&self) -> MutexGuard<'_, S> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs one state mutation and delivers whatever events it produced, after unlocking.
    pub fn act<T>(&self, action: impl FnOnce(&mut S, &mut Vec<BleEvent>) -> T) -> T {
        let (result, events, ingress) = {
            let mut state = self.lock();
            let mut events = Vec::new();
            let result = action(&mut state, &mut events);
            let ingress = state.ingress();
            (result, events, ingress)
        };
        deliver(ingress, events);
        result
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
                target: "blehub_backend::ingress",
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
