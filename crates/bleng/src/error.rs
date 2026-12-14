//! Public Bleng error taxonomy and runtime-to-foreign error mapping.
//!
//! This module is the reviewed error boundary between the private runtime and
//! the Stable UniFFI facade. Runtime-specific errors stay private; only this
//! typed taxonomy crosses the Bleng API.

use bleng_core::{BackendError, BleEventError, CommandDispatchError};

use super::{cleanup, runtime, waiter};

/// Identifies the missing lifecycle prerequisite for an accepted Bleng object.
///
/// These are admission errors: the requested BLE command has not been
/// dispatched to the backend when one of these reasons is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlengNotReadyReason {
    /// No backend has been attached to this Bleng instance.
    BackendNotAssembled,
    /// A backend is attached, but its adapter initialization has not completed.
    NotInitialized,
    /// The requested scan session does not currently exist.
    ScanNotActive,
    /// The requested connection is absent, failed, or already disconnected.
    ConnectionNotActive,
    /// GATT discovery has not produced the requested session/characteristic.
    GattNotReady,
    /// The requested notification subscription is not active.
    SubscriptionNotActive,
}

/// Identifies the Bleng-owned state that currently prevents admission.
///
/// Busy is distinct from not-ready: the required resource exists, but conflicting
/// ownership must finish or be explicitly released before admission can succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlengBusyReason {
    /// A scan session is already active, or its start/stop transition is pending.
    Scan,
    /// The peripheral already has a pending or active connection in this Bleng instance.
    Peripheral,
    /// Discovery conflicts with pending connection/GATT work or an active subscription.
    /// Complete pending operations and disable subscriptions before rediscovering.
    Gatt,
    /// A conflicting per-connection operation is in flight, such as read, write, RSSI,
    /// disconnect, or a notification transition.
    Operation,
    /// This Bleng instance already owns its single backend slot.
    BackendSlotOccupied,
}

/// Identifies a bounded Bleng resource that can no longer be allocated safely.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlengResource {
    /// The bounded waiter registry cannot accept another pending operation.
    PendingWaiters,
    /// The bounded submission mailbox cannot accept another entry right now.
    SubmissionQueue,
    /// The monotonic command/session/connection ID allocator reached its limit.
    Identifiers,
}

/// Identifies a violation of a caller or ownership invariant.
///
/// These are not ordinary transient BLE states. Retrying the same invalid
/// request without changing its identity or ownership is not expected to help.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlengContractFailure {
    /// A command ID was zero or duplicated a live registration.
    InvalidCommandId,
}

#[derive(Debug, thiserror::Error)]
pub enum BlengError {
    #[error("Bleng is closed")]
    Closed,
    #[error("Bleng operation was cancelled")]
    Cancelled,
    #[error("Bleng operation result was already consumed")]
    OperationResultConsumed,
    #[error("BLE connection was lost")]
    Disconnected,
    #[error("timeout must be between 1 ms and 24 hours")]
    InvalidTimeout,
    #[error("Bleng prerequisite is not ready: {reason:?}")]
    NotReady { reason: BlengNotReadyReason },
    #[error("Bleng operation is busy: {reason:?}")]
    Busy { reason: BlengBusyReason },
    #[error("Bleng resource exhausted: {resource:?}")]
    ResourceExhausted { resource: BlengResource },
    #[error("Bleng contract failure: {reason:?}")]
    ContractFailure { reason: BlengContractFailure },
    #[error("Bleng dispatch rejected: {error}")]
    DispatchRejected { error: CommandDispatchError },
    #[error("Bleng operation failed: {error}")]
    Operation { error: BleEventError },
    #[error("backend assembly failed: {error}")]
    Assembly { error: BackendError },
    #[error("Bleng cleanup failed: {error}")]
    Cleanup { error: BackendError },
    #[error("Bleng operation timed out")]
    Timeout,
    #[error("Bleng transport fault")]
    TransportFault,
    /// Private runtime startup or worker execution failed unexpectedly.
    /// Caller-side wait retirement does not produce this error or cancel native BLE work.
    #[error("Bleng worker stopped")]
    WorkerStopped,
    /// A distinct startup failure preceded the loss of the rollback worker.
    #[error("Bleng worker stopped during rollback after startup failed ({startup})")]
    RollbackWorkerStopped { startup: String },
}

impl BlengError {
    /// A failed gate constructor can return its combined diagnostic again on shutdown.
    pub fn replays_assembly_failure(&self, startup: &Self) -> bool {
        matches!((startup, self), (Self::Assembly { error: first }, Self::Cleanup { error }) if first == error)
    }
}

// Private runtime mechanics must not leak into caller-facing failure classifications.
impl From<runtime::TaskFailure> for BlengError {
    fn from(error: runtime::TaskFailure) -> Self {
        // These are execution failures, not BLE timeouts or domain errors.
        // The trace and FFI error omit payloads; the process panic hook is host-owned.
        let cause = match error {
            runtime::TaskFailure::Panicked => "panic",
            runtime::TaskFailure::Cancelled => "cancelled",
            runtime::TaskFailure::WorkerStopped => "worker_stopped",
        };
        tracing::error!(target: "bleng::runtime", cause, "private runtime task stopped");
        Self::WorkerStopped
    }
}

impl From<runtime::AssemblyError> for BlengError {
    fn from(error: runtime::AssemblyError) -> Self {
        match error {
            runtime::AssemblyError::Admission(cleanup::AssemblyAdmissionError::SlotOccupied) => {
                Self::Busy {
                    reason: BlengBusyReason::BackendSlotOccupied,
                }
            }
            runtime::AssemblyError::Admission(cleanup::AssemblyAdmissionError::Closed) => {
                Self::Closed
            }
            runtime::AssemblyError::Backend(error) => Self::Assembly { error },
            runtime::AssemblyError::WorkerStopped => Self::WorkerStopped,
        }
    }
}

impl From<waiter::WaiterError> for BlengError {
    fn from(error: waiter::WaiterError) -> Self {
        match error {
            waiter::WaiterError::Closed => Self::Closed,
            waiter::WaiterError::Cancelled => Self::Cancelled,
            waiter::WaiterError::Timeout => Self::Timeout,
            waiter::WaiterError::TransportFault => Self::TransportFault,
            waiter::WaiterError::DispatchRejected(error) => Self::DispatchRejected { error },
            waiter::WaiterError::Operation(error) => Self::Operation { error },
            waiter::WaiterError::InvalidCommandId => Self::ContractFailure {
                reason: BlengContractFailure::InvalidCommandId,
            },
            waiter::WaiterError::SubmissionQueueFull => Self::ResourceExhausted {
                resource: BlengResource::SubmissionQueue,
            },
            waiter::WaiterError::CapacityExceeded => Self::ResourceExhausted {
                resource: BlengResource::PendingWaiters,
            },
            waiter::WaiterError::ScanBusy => Self::Busy {
                reason: BlengBusyReason::Scan,
            },
            waiter::WaiterError::ScanNotActive => Self::NotReady {
                reason: BlengNotReadyReason::ScanNotActive,
            },
            waiter::WaiterError::PeripheralBusy => Self::Busy {
                reason: BlengBusyReason::Peripheral,
            },
            waiter::WaiterError::ConnectionNotActive => Self::NotReady {
                reason: BlengNotReadyReason::ConnectionNotActive,
            },
            waiter::WaiterError::GattBusy => Self::Busy {
                reason: BlengBusyReason::Gatt,
            },
            waiter::WaiterError::GattNotReady => Self::NotReady {
                reason: BlengNotReadyReason::GattNotReady,
            },
            waiter::WaiterError::OperationBusy => Self::Busy {
                reason: BlengBusyReason::Operation,
            },
            waiter::WaiterError::SubscriptionNotActive => Self::NotReady {
                reason: BlengNotReadyReason::SubscriptionNotActive,
            },
            waiter::WaiterError::Disconnected => Self::Disconnected,
            waiter::WaiterError::BackendNotAssembled => Self::NotReady {
                reason: BlengNotReadyReason::BackendNotAssembled,
            },
            waiter::WaiterError::OperationResultConsumed => Self::OperationResultConsumed,
            waiter::WaiterError::NotInitialized => Self::NotReady {
                reason: BlengNotReadyReason::NotInitialized,
            },
            waiter::WaiterError::IdExhausted => Self::ResourceExhausted {
                resource: BlengResource::Identifiers,
            },
        }
    }
}

impl From<cleanup::CleanupError> for BlengError {
    fn from(error: cleanup::CleanupError) -> Self {
        match error {
            cleanup::CleanupError::Backend(error) => Self::Cleanup { error },
            cleanup::CleanupError::WorkerStopped => Self::WorkerStopped,
        }
    }
}
