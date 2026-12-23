//! Unified typed operation handle (`Operation<T>`) and value-type `CancelHandle`.

use std::{future::Future, sync::Arc};

use tokio::time::Instant;

use bleng_core::{
    AdapterSnapshot, BondState, CommandId, ConnectionId, DeviceRecord, GattDatabase, MtuInfo,
    NotificationMode, OperationKind, PeripheralId, PhyInfo, ScanSessionId, SubscriptionId,
};

use crate::{error::BlengError, runtime};

use super::{completion_deadline, run_with_deadline};

pub use bleng_core::CancelOutcome;

/// Completion receipt for notification or indication subscription enablement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotificationSubscription {
    pub subscription: SubscriptionId,
    pub actual_mode: Option<NotificationMode>,
}

/// Type-erased, `Clone` cancellation capability for one submitted [`Operation`].
///
/// Carries no output type `T` and requires neither a trait-object vtable nor a boxed future.
#[derive(Clone)]
pub struct CancelHandle<K = OperationKind> {
    owner: Arc<runtime::RuntimeOwner>,
    command_id: CommandId,
    kind: K,
    control: runtime::OperationControl,
    completion: runtime::CompletionProbe,
}

impl<K> CancelHandle<K> {
    /// Stable command ID, not proof of admission or BLE success.
    pub fn command_id(&self) -> CommandId {
        self.command_id
    }

    /// Requests cancellation without consuming the result; no remote rollback.
    pub async fn cancel(&self) -> Result<CancelOutcome, BlengError> {
        let control = self.control.clone();
        let command_id = self.command_id;
        let outcome = cancel_outcome(
            self.owner
                .run_task(async move { control.cancel(command_id).await })
                .await?
                .map_err(BlengError::from),
        )?;
        match outcome {
            CancelOutcome::NotInFlight if self.completion.is_completed() => {
                Ok(CancelOutcome::AlreadyTerminal)
            }
            outcome => Ok(outcome),
        }
    }
}

impl<K: Copy> CancelHandle<K> {
    /// Product-facing operation vocabulary kind.
    pub fn kind(&self) -> K {
        self.kind
    }
}

/// Single-consumer typed result and independent native cancellation capability for one submitted BLE command.
pub struct Operation<T, K = OperationKind> {
    cancel: CancelHandle<K>,
    pub(super) result_slot: runtime::ResultSlot<T>,
}

impl<T, K> Operation<T, K> {
    pub(super) fn new(
        owner: Arc<runtime::RuntimeOwner>,
        kind: K,
        handoff: runtime::OperationHandoff<T>,
    ) -> Self {
        let (command_id, control, result_slot) = handoff.into_parts();
        let completion = result_slot.completion_probe();
        Self {
            cancel: CancelHandle {
                owner,
                command_id,
                kind,
                control,
                completion,
            },
            result_slot,
        }
    }

    /// Stable command ID, not proof of admission or BLE success.
    pub fn command_id(&self) -> CommandId {
        self.cancel.command_id()
    }

    /// Non-consuming evidence for hosts expiring unclaimed submissions. True for a
    /// rejected or failed operation, including cancellation before dispatch. A caller
    /// deadline, transport loss or native cancel receipt alone is not evidence.
    pub fn has_definitive_failure(&self) -> bool {
        self.cancel.completion.has_definitive_failure()
    }

    /// Requests cancellation without consuming the result; no remote rollback.
    pub async fn cancel(&self) -> Result<CancelOutcome, BlengError> {
        self.cancel.cancel().await
    }

    /// Runs one observation on this operation's private runtime, bounded by a caller deadline.
    ///
    /// Observation is not result consumption and never requests native cancellation: dropping or
    /// timing out the caller only aborts observation. The deadline runs on the owner's runtime
    /// because a foreign caller (Swift Concurrency, Kotlin Coroutines) has no Tokio timer context.
    pub async fn observe_with_timeout<U: Send + 'static>(
        &self,
        timeout_ms: u64,
        observation: impl Future<Output = U> + Send + 'static,
    ) -> Result<U, BlengError> {
        run_with_deadline(&self.cancel.owner, timeout_ms, observation).await
    }
}

impl<T, K: Clone> Operation<T, K> {
    /// Detaches a lightweight, output-erased cancellation handle for this operation.
    pub fn cancel_handle(&self) -> CancelHandle<K> {
        self.cancel.clone()
    }
}

impl<T, K: Copy> Operation<T, K> {
    /// Product-facing operation vocabulary kind.
    pub fn kind(&self) -> K {
        self.cancel.kind()
    }
}

impl<T: Send + 'static, K> Operation<T, K> {
    /// Consumes one result; timeout starts when `wait` is called.
    pub async fn wait(&self, timeout_ms: u64) -> Result<T, BlengError> {
        let deadline = completion_deadline(timeout_ms)?;
        self.wait_until(deadline).await
    }

    pub(super) async fn wait_until(&self, deadline: Instant) -> Result<T, BlengError> {
        match self.result_slot.claim_cancel_safe_wait_until(deadline)? {
            crate::runtime::ClaimedWait::Ready(result) => result.map_err(BlengError::from),
            crate::runtime::ClaimedWait::Scheduled {
                future,
                delivery_rx,
            } => {
                struct DeliveryGuard<T> {
                    slot: crate::runtime::ResultSlot<T>,
                    rx: Option<
                        tokio::sync::oneshot::Receiver<Result<T, crate::waiter::WaiterError>>,
                    >,
                }
                impl<T> Drop for DeliveryGuard<T> {
                    fn drop(&mut self) {
                        if let Some(mut rx) = self.rx.take() {
                            rx.close();
                            if let Ok(result) = rx.try_recv()
                                && !matches!(result, Err(crate::waiter::WaiterError::Timeout))
                            {
                                self.slot.stash_ready(result);
                            }
                        }
                    }
                }
                let mut guard = DeliveryGuard {
                    slot: self.result_slot.clone(),
                    rx: Some(delivery_rx),
                };
                self.cancel.owner.run_task(future).await?;
                let rx = guard
                    .rx
                    .take()
                    .expect("delivery receiver present until task finishes");
                match rx.await {
                    Ok(result) => result.map_err(BlengError::from),
                    Err(_) => Err(BlengError::WorkerStopped),
                }
            }
        }
    }
}

/// Maps an internal cancellation answer onto the host-facing outcome.
pub(super) fn cancel_outcome(
    result: Result<CancelOutcome, BlengError>,
) -> Result<CancelOutcome, BlengError> {
    match result {
        Err(BlengError::Closed) => Ok(CancelOutcome::OwnerUnavailable),
        result => result,
    }
}

pub type InitializeOperation = Operation<AdapterSnapshot, ()>;
pub type QueryDevicesOperation = Operation<Vec<DeviceRecord>>;
pub type AdoptPlatformOperation = Operation<PeripheralId>;
pub type StartScanOperation = Operation<ScanSessionId>;
pub type StopScanOperation = Operation<()>;
pub type ConnectOperation = Operation<ConnectionId>;
pub type DisconnectOperation = Operation<()>;
pub type DiscoverGattOperation = Operation<GattDatabase>;
pub type ReadOperation = Operation<Vec<u8>>;
pub type WriteOperation = Operation<()>;
pub type ReadDescriptorOperation = Operation<Vec<u8>>;
pub type WriteDescriptorOperation = Operation<()>;
pub type EnableNotificationsOperation = Operation<NotificationSubscription>;
pub type DisableNotificationsOperation = Operation<()>;
pub type ReadRssiOperation = Operation<i16>;
pub type MtuOperation = Operation<MtuInfo>;
pub type PhyOperation = Operation<PhyInfo>;
pub type SetConnectionPriorityOperation = Operation<()>;
pub type BondOperation = Operation<BondState>;
pub type RefreshGattCacheOperation = Operation<()>;
