use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
};

use crate::BleEvent;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventIngressStatus {
    Delivered,
    Closed,
    InvalidEvent { message: String },
    DownstreamFailed { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EventSinkError {
    #[error("downstream rejected the event: {detail}")]
    Rejected { detail: String },
}

/// Synchronous event handoff into caller-owned execution.
///
/// Implementations must return promptly after accepting or rejecting the event,
/// must not block on BLE/backend progress, and must not synchronously call a
/// command or `dispose` on the same [`crate::BackendGate`]. Such work must be queued
/// onto caller-owned execution and performed after `on_event` returns.
///
/// `BackendGate` shutdown may synchronously release the last sink reference. Sink Drop/deinit
/// and its synchronous callbacks must not directly or indirectly wait for that
/// same gate's `dispose` to finish: shutdown is waiting for the destructor to return.
pub trait BleEventSink: Send + Sync {
    fn on_event(&self, event: BleEvent) -> Result<(), EventSinkError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventIngressPhase {
    Binding { push_attempted: bool },
    Active,
    Closed,
}

struct EventIngressInner {
    phase: EventIngressPhase,
    downstream: Option<Arc<dyn BleEventSink>>,
    /// Pushes admitted to delivery but not yet returned. `close` waits on this
    /// count so an in-flight sink callback always finishes before teardown.
    in_flight: usize,
}

pub(crate) struct EventIngressState {
    inner: Mutex<EventIngressInner>,
    /// Signalled when `in_flight` reaches zero during `close`.
    delivered: Condvar,
    /// Serializes sink callbacks without holding `inner`, so a sink may take its
    /// own locks while unrelated ingress state operations proceed.
    delivery: Mutex<()>,
}

impl EventIngressState {
    pub(crate) fn new(downstream: Arc<dyn BleEventSink>) -> Self {
        Self {
            inner: Mutex::new(EventIngressInner {
                phase: EventIngressPhase::Binding {
                    push_attempted: false,
                },
                downstream: Some(downstream),
                in_flight: 0,
            }),
            delivered: Condvar::new(),
            delivery: Mutex::new(()),
        }
    }

    fn lock_inner(&self, operation: &'static str) -> MutexGuard<'_, EventIngressInner> {
        match self.inner.lock() {
            Ok(inner) => inner,
            Err(error) => {
                tracing::error!(
                    target: "bleng_core::ingress",
                    diagnostic = "ingress_mutex_poisoned",
                    operation,
                    error_class = "mutex_poisoned",
                    "recovered poisoned event ingress mutex"
                );
                error.into_inner()
            }
        }
    }

    /// Opens delivery only after a successful, inert backend bind. A push
    /// attempted during bind is a contract violation and makes activation fail.
    /// The error text is diagnostic only; callers handle all failures uniformly.
    pub(crate) fn activate(&self) -> Result<(), &'static str> {
        let mut inner = self.lock_inner("activate");
        match inner.phase {
            EventIngressPhase::Binding {
                push_attempted: false,
            } => {
                inner.phase = EventIngressPhase::Active;
                Ok(())
            }
            EventIngressPhase::Binding {
                push_attempted: true,
            } => Err("backend attempted to push an event while binding ingress"),
            EventIngressPhase::Active => {
                tracing::error!(
                    target: "bleng_core::ingress",
                    diagnostic = "ingress_activation_invalid_phase",
                    phase = "active",
                    "event ingress activation attempted from an invalid phase"
                );
                Err("event ingress is already active")
            }
            EventIngressPhase::Closed => {
                tracing::error!(
                    target: "bleng_core::ingress",
                    diagnostic = "ingress_activation_invalid_phase",
                    phase = "closed",
                    "event ingress activation attempted from an invalid phase"
                );
                Err("event ingress is closed")
            }
        }
    }

    fn push(&self, event: BleEvent) -> EventIngressStatus {
        // Declare the guard first so the temporary sink is dropped after the
        // delivery lock, but before close can observe zero admitted callbacks.
        let _in_flight;
        let downstream = {
            let mut inner = self.lock_inner("push");

            match &mut inner.phase {
                EventIngressPhase::Binding { push_attempted } => {
                    *push_attempted = true;
                    tracing::warn!(
                        target: "bleng_core::ingress",
                        diagnostic = "push_during_bind",
                        "backend attempted to push before event ingress activation"
                    );
                    return EventIngressStatus::Closed;
                }
                EventIngressPhase::Closed => return EventIngressStatus::Closed,
                EventIngressPhase::Active => {}
            }

            if let Err(message) = event.validate() {
                tracing::warn!(
                    target: "bleng_core::ingress",
                    diagnostic = "invalid_event",
                    error_class = "wire_validation",
                    "rejected backend event with an invalid wire invariant"
                );
                return EventIngressStatus::InvalidEvent { message };
            }

            let Some(downstream) = inner.downstream.as_ref() else {
                return EventIngressStatus::Closed;
            };
            let downstream = Arc::clone(downstream);
            inner.in_flight += 1;
            _in_flight = InFlightGuard { state: self };
            downstream
        };

        // The sink runs outside `inner`, under a separate delivery turnstile so
        // concurrent pushes stay serialized. `in_flight` was incremented before
        // releasing `inner`, so `close` waits for this callback to return.
        let _delivery = self
            .delivery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match catch_unwind(AssertUnwindSafe(|| downstream.on_event(event))) {
            Ok(Ok(())) => EventIngressStatus::Delivered,
            Ok(Err(error)) => {
                let message = error.to_string();
                tracing::warn!(
                    target: "bleng_core::ingress",
                    diagnostic = "downstream_rejected",
                    error_class = "rejected",
                    "downstream rejected an event delivery attempt"
                );
                EventIngressStatus::DownstreamFailed { message }
            }
            Err(_) => {
                let message = "downstream panicked while handling an event".to_owned();
                tracing::error!(
                    target: "bleng_core::ingress",
                    diagnostic = "downstream_panicked",
                    "contained downstream panic at the event ingress boundary"
                );
                EventIngressStatus::DownstreamFailed { message }
            }
        }
    }

    /// Closes the ingress, waits for any admitted delivery to return, and
    /// releases the downstream sink before returning.
    pub(crate) fn close(&self) {
        let downstream = {
            let mut inner = self.lock_inner("close");
            inner.phase = EventIngressPhase::Closed;
            let downstream = inner.downstream.take();
            while inner.in_flight > 0 {
                inner = match self.delivered.wait(inner) {
                    Ok(inner) => inner,
                    Err(error) => {
                        tracing::error!(
                            target: "bleng_core::ingress",
                            diagnostic = "ingress_mutex_poisoned",
                            operation = "close",
                            error_class = "mutex_poisoned",
                            "recovered poisoned event ingress mutex"
                        );
                        error.into_inner()
                    }
                };
            }
            downstream
        };
        // Run user-owned destruction outside this mutex, allowing unrelated assembly
        // or cleanup. This does not permit synchronously waiting for the same gate's
        // dispose from Drop: that would self-wait on lifecycle completion.
        drop(downstream);
    }
}

/// Releases the admitted-delivery count after a sink callback returns (or unwinds).
struct InFlightGuard<'a> {
    state: &'a EventIngressState,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        let mut inner = self.state.lock_inner("release");
        inner.in_flight -= 1;
        if inner.in_flight == 0 {
            self.state.delivered.notify_all();
        }
    }
}

/// Weak handle to `BackendGate`'s event ingress that does not keep its state alive.
/// The backend owns the sole long-lived `Arc` root and must release it during dispose;
/// callback queues may hold temporary clones while work is pending or in flight.
pub struct BackendEventIngressHandle {
    state: Weak<EventIngressState>,
}

impl BackendEventIngressHandle {
    pub(crate) fn new(state: Weak<EventIngressState>) -> Self {
        Self { state }
    }
}

impl BackendEventIngressHandle {
    pub fn push(&self, event: BleEvent) -> EventIngressStatus {
        self.state
            .upgrade()
            .map_or(EventIngressStatus::Closed, |state| state.push(event))
    }
}

#[cfg(test)]
#[path = "tests/ingress_tests.rs"]
mod tests;
