//! Backend assembly and non-blocking event ingress for one Bleng runtime.

use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use bleng_core::{
    BackendCapabilities, BackendError, BackendGate, BleBackend, BleEvent, BleEventSink,
    EventSinkError, SubscriptionId,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

use crate::{
    cleanup::{AssemblyAdmissionError, CleanupError},
    lanes::ObservationRouter,
};

use super::{RuntimeLifecycle, messages::InboxItem};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AssemblyError {
    Admission(AssemblyAdmissionError),
    Backend(BackendError),
    WorkerStopped,
}

impl From<AssemblyAdmissionError> for AssemblyError {
    fn from(error: AssemblyAdmissionError) -> Self {
        Self::Admission(error)
    }
}

/// Independent ingress budgets for control events, scan advertisements, and per-subscription
/// notification values.
///
/// *Advertisements* are lossy and have their own bounded pool so dense scans can never starve
/// notification deliveries. *Notification values* are budgeted per [`SubscriptionId`] so one
/// flooding peripheral can fail only its own subscription with `ValueOverflow` without affecting
/// sibling subscriptions or links. *Control* events (terminals, state changes, discovery, I/O
/// results) are never dropped; exhausting that budget means the actor has stopped draining and
/// the runtime faults.
#[derive(Clone, Debug)]
pub(crate) struct IngressPermits {
    control: Arc<Semaphore>,
    advertisements: Arc<Semaphore>,
    notification_capacity: usize,
    notifications: Arc<Mutex<HashMap<SubscriptionId, Arc<Semaphore>>>>,
}

impl IngressPermits {
    pub(crate) fn new(control: usize, data: usize) -> Self {
        Self {
            control: Arc::new(Semaphore::new(control)),
            advertisements: Arc::new(Semaphore::new(data)),
            notification_capacity: data,
            notifications: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn try_acquire(&self, event: &BleEvent) -> Option<OwnedSemaphorePermit> {
        match event {
            BleEvent::AdvertisementObserved { .. } => {
                Arc::clone(&self.advertisements).try_acquire_owned().ok()
            }
            BleEvent::NotificationReceived {
                subscription_id, ..
            } => {
                let pool = self.notification_pool(*subscription_id);
                pool.try_acquire_owned().ok()
            }
            _ => Arc::clone(&self.control).try_acquire_owned().ok(),
        }
    }

    fn notification_pool(&self, subscription_id: SubscriptionId) -> Arc<Semaphore> {
        let mut pools = self
            .notifications
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = pools.get(&subscription_id) {
            return Arc::clone(existing);
        }
        if pools.len() >= 32 {
            // Retain only subscriptions with an in-flight permit (strong_count > 1) so
            // long-lived active subscriptions reuse one Semaphore instead of reallocating per packet.
            pools.retain(|_, semaphore| Arc::strong_count(semaphore) > 1);
        }
        let created = Arc::new(Semaphore::new(self.notification_capacity));
        pools.insert(subscription_id, Arc::clone(&created));
        created
    }
}

fn is_data(event: &BleEvent) -> bool {
    matches!(
        event,
        BleEvent::AdvertisementObserved { .. } | BleEvent::NotificationReceived { .. }
    )
}

/// One shared backend boundary for assembly and callback delivery.
pub(crate) struct BackendPort {
    inbox_tx: mpsc::UnboundedSender<InboxItem>,
    ingress_permits: IngressPermits,
    lifecycle: Arc<RuntimeLifecycle>,
    observations: Arc<ObservationRouter>,
    capabilities: Arc<OnceLock<BackendCapabilities>>,
    dropped_advertisements: AtomicU64,
    dropped_notifications: AtomicU64,
}

impl BackendPort {
    pub(super) fn new(
        inbox_tx: mpsc::UnboundedSender<InboxItem>,
        ingress_permits: IngressPermits,
        lifecycle: Arc<RuntimeLifecycle>,
        observations: Arc<ObservationRouter>,
        capabilities: Arc<OnceLock<BackendCapabilities>>,
    ) -> Self {
        Self {
            inbox_tx,
            ingress_permits,
            lifecycle,
            observations,
            capabilities,
            dropped_advertisements: AtomicU64::new(0),
            dropped_notifications: AtomicU64::new(0),
        }
    }

    /// The data budget is exhausted: drop this item and confine the damage to its own observation.
    fn drop_data(&self, event: &BleEvent) {
        match event {
            BleEvent::AdvertisementObserved { .. } => {
                let dropped = self.dropped_advertisements.fetch_add(1, Ordering::Relaxed) + 1;
                if should_log(dropped) {
                    tracing::warn!(
                        target: "bleng::runtime",
                        dropped_advertisements = dropped,
                        "dropped advertisement under ingress backpressure"
                    );
                }
            }
            BleEvent::NotificationReceived {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                ..
            } => {
                let dropped = self.dropped_notifications.fetch_add(1, Ordering::Relaxed) + 1;
                if should_log(dropped) {
                    tracing::warn!(
                        target: "bleng::runtime",
                        dropped_notifications = dropped,
                        connection = connection_id.value,
                        subscription = subscription_id.value,
                        "notification lane failed: ingress backpressure dropped a value"
                    );
                }
                self.observations.fail_notification_overflow(
                    *connection_id,
                    *gatt_session_id,
                    *subscription_id,
                    *characteristic_id,
                );
            }
            _ => {}
        }
    }

    pub(crate) fn assemble_backend(
        self: &Arc<Self>,
        backend: Arc<dyn BleBackend>,
    ) -> Result<(), AssemblyError> {
        self.lifecycle.with_admission(|admission| {
            let assembled = catch_unwind(AssertUnwindSafe(|| {
                let sink: Arc<dyn BleEventSink> = self.clone();
                BackendGate::new(backend, sink)
            }));
            match assembled {
                Ok(Ok(gate)) => {
                    let capabilities = gate.capabilities();
                    admission.commit(gate, || self.lifecycle.is_open())?;
                    let _ = self.capabilities.set(capabilities);
                    Ok(())
                }
                Ok(Err(error)) => {
                    if matches!(error, BackendError::BackendCleanup { .. }) {
                        admission.record_failure(CleanupError::Backend(error.clone()));
                        self.lifecycle.fault();
                    }
                    Err(AssemblyError::Backend(error))
                }
                Err(_) => {
                    admission.record_failure(CleanupError::WorkerStopped);
                    self.lifecycle.fault();
                    Err(AssemblyError::WorkerStopped)
                }
            }
        })
    }
}

impl BleEventSink for BackendPort {
    fn on_event(&self, event: BleEvent) -> Result<(), EventSinkError> {
        if !self.lifecycle.is_open() {
            return Err(EventSinkError::Rejected {
                detail: "Bleng ingress is closed or faulted".to_owned(),
            });
        }
        let Some(permit) = self.ingress_permits.try_acquire(&event) else {
            if is_data(&event) {
                self.drop_data(&event);
                return Ok(());
            }
            self.lifecycle.fault();
            return Err(EventSinkError::Rejected {
                detail: "Bleng actor ingress unavailable".to_owned(),
            });
        };
        if self
            .inbox_tx
            .send(InboxItem::Ingress(event, permit))
            .is_err()
        {
            self.lifecycle.fault();
            return Err(EventSinkError::Rejected {
                detail: "Bleng actor ingress unavailable".to_owned(),
            });
        }
        Ok(())
    }
}

fn should_log(dropped: u64) -> bool {
    dropped == 1 || dropped.is_power_of_two() || dropped.is_multiple_of(256)
}

#[cfg(test)]
#[path = "tests/backend_port.rs"]
mod tests;
