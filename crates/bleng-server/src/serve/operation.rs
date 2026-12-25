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

impl super::Daemon {
    /// A wait timeout releases the result claim. Only a terminal or owner retirement
    /// ends our responsibility, even if cancellation fails or never replies.
    pub(super) async fn settle_orphan<T: Send + 'static>(
        &self,
        operation: &bleng::Operation<T>,
        wait_ms: u64,
    ) -> Option<T> {
        let settlement = async {
            loop {
                tokio::select! {
                    biased;
                    () = self.wait_shutdown() => return None,
                    result = operation.wait(wait_ms) => match result {
                        Err(BlengError::Timeout) => continue,
                        result => return result.ok(),
                    },
                }
            }
        };
        // Keep the same waiter across the cancellation reply. Restarting it can
        // lose a result consumed on the engine's private runtime.
        tokio::pin!(settlement);
        tokio::select! {
            biased;
            resource = &mut settlement => resource,
            _ = operation.cancel() => settlement.await,
        }
    }

    /// Awaits `operation.wait(timeout_ms)` inside a single tracked waiter task that is the sole
    /// owner of `ResultSlot::claim_wait_until`.
    ///
    /// If the caller's future is dropped at any instant (before, during, or after `operation.wait`
    /// completes) or times out and settles late, exactly one owner (either `ReapOnDrop::drop` via
    /// `oneshot::Receiver::close()` + `try_recv()`, or the waiter task on `send` failure / timeout
    /// late settlement) receives the resolved resource and invokes `reap(daemon, resource)` —
    /// preventing `BlengError::OperationResultConsumed` from ever orphaning physical BLE resources.
    pub(super) async fn wait_operation_with_reaper<T, F, Fut>(
        self: &Arc<Self>,
        slot: &OperationSlot,
        operation: Arc<bleng::Operation<T>>,
        request_id: Option<String>,
        timeout_ms: u64,
        reap: F,
    ) -> Result<T, BlengError>
    where
        T: Send + 'static,
        F: Fn(Arc<Self>, T) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        struct ReapOnDrop<T, F, Fut>
        where
            T: Send + 'static,
            F: Fn(Arc<super::Daemon>, T) -> Fut + Send + Sync + 'static,
            Fut: std::future::Future<Output = ()> + Send + 'static,
        {
            daemon: Arc<super::Daemon>,
            runtime: tokio::runtime::Handle,
            cancel: bleng::CancelHandle,
            reap: Arc<F>,
            rx: Option<tokio::sync::oneshot::Receiver<Result<T, BlengError>>>,
        }

        impl<T, F, Fut> Drop for ReapOnDrop<T, F, Fut>
        where
            T: Send + 'static,
            F: Fn(Arc<super::Daemon>, T) -> Fut + Send + Sync + 'static,
            Fut: std::future::Future<Output = ()> + Send + 'static,
        {
            fn drop(&mut self) {
                let Some(mut rx) = self.rx.take() else {
                    return;
                };
                if self.daemon.is_shutting_down() {
                    return;
                }
                // Linearize with the waiter task's `result_tx.send(...)`:
                // - If `send` ran before `close`, `try_recv()` recovers `Ok(resource)` right here.
                // - If `close` ran before `send`, `send` returns `Err(Ok(resource))` to the waiter.
                rx.close();
                if let Ok(Ok(orphaned)) = rx.try_recv() {
                    let daemon = Arc::clone(&self.daemon);
                    let reap = Arc::clone(&self.reap);
                    self.daemon.spawn_tracked_on(&self.runtime, async move {
                        reap(daemon, orphaned).await;
                    });
                } else {
                    let cancel = self.cancel.clone();
                    self.daemon.spawn_tracked_on(&self.runtime, async move {
                        let _ = cancel.cancel().await;
                    });
                }
            }
        }

        let recorded = slot.record(&operation, request_id);
        let runtime = tokio::runtime::Handle::current();
        let reap = Arc::new(reap);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();

        let waiter_daemon = Arc::clone(self);
        let waiter_reap = Arc::clone(&reap);
        let waiter_op = Arc::clone(&operation);
        self.spawn_tracked_on(&runtime, async move {
            match waiter_op.wait(timeout_ms).await {
                Ok(resource) => {
                    if let Err(Ok(orphaned)) = result_tx.send(Ok(resource)) {
                        waiter_reap(waiter_daemon, orphaned).await;
                    }
                }
                Err(BlengError::Timeout) => {
                    let _ = result_tx.send(Err(BlengError::Timeout));
                    if let Some(late_resource) = waiter_daemon
                        .settle_orphan(&waiter_op, super::OPERATION_TIMEOUT_MS)
                        .await
                    {
                        waiter_reap(waiter_daemon, late_resource).await;
                    }
                }
                Err(error) => {
                    let _ = result_tx.send(Err(error));
                }
            }
        });

        let mut guard = ReapOnDrop {
            daemon: Arc::clone(self),
            runtime,
            cancel: operation.cancel_handle(),
            reap,
            rx: Some(result_rx),
        };
        let waited = match guard.rx.as_mut().expect("receiver present").await {
            Ok(outcome) => outcome,
            Err(_) => Err(BlengError::Closed),
        };
        guard.rx = None;
        drop(recorded);
        waited
    }
}
