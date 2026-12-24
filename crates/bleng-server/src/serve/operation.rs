//! The operation a session is currently waiting on, and the ability to cancel it.

use std::sync::{Arc, Mutex};

use bleng::{BlengError, CancelHandle, CancelOutcome, Operation};
use bleng_core::OperationKind;

#[derive(Clone)]
pub(super) struct InFlightOperation {
    pub(super) cancel: CancelHandle,
    pub(super) request_id: Option<String>,
}

impl InFlightOperation {
    pub(super) fn kind(&self) -> OperationKind {
        self.cancel.kind()
    }

    pub(super) async fn cancel(&self) -> Result<CancelOutcome, BlengError> {
        self.cancel.cancel().await
    }
}

#[derive(Clone, Default)]
pub(super) struct OperationSlot {
    inner: Arc<Mutex<SlotCell>>,
}

#[derive(Default)]
struct SlotCell {
    next_token: u64,
    current: Option<(u64, InFlightOperation)>,
}

impl OperationSlot {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn record<T>(
        &self,
        operation: &Operation<T>,
        request_id: Option<String>,
    ) -> SlotGuard {
        let cancel = operation.cancel_handle();
        let mut cell = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let token = cell.next_token;
        cell.next_token += 1;
        cell.current = Some((token, InFlightOperation { cancel, request_id }));
        drop(cell);
        SlotGuard {
            slot: self.clone(),
            token,
        }
    }

    /// Submits, records in `self` across the bounded wait so `cancel` can reach it, and unwraps
    /// the terminal result. On timeout, requests best-effort native cancellation so the backend
    /// does not leave the timed-out operation running.
    pub(super) async fn wait<T: Send + 'static>(
        &self,
        daemon: &super::Daemon,
        submission: Result<Arc<Operation<T>>, BlengError>,
        timeout_ms: u64,
    ) -> Result<T, BlengError> {
        let operation = submission?;
        let recorded = self.record(&operation, None);
        let result = operation.wait(timeout_ms).await;
        drop(recorded);
        if matches!(result, Err(BlengError::Timeout)) {
            let cancel = operation.cancel_handle();
            daemon.spawn_tracked(async move {
                let _ = cancel.cancel().await;
            });
        }
        result
    }

    fn release(&self, token: u64) {
        let mut cell = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(cell.current, Some((current, _)) if current == token) {
            cell.current = None;
        }
    }

    pub(super) fn current(&self) -> Option<InFlightOperation> {
        let cell = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cell.current
            .as_ref()
            .map(|(_, operation)| operation.clone())
    }
}

#[must_use = "the recording ends when this guard is dropped, so bind it across the wait"]
pub(super) struct SlotGuard {
    slot: OperationSlot,
    token: u64,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.slot.release(self.token);
    }
}
