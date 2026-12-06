use std::sync::Arc;

use crate::{
    BackendCapabilities, BackendError, BackendEventIngressHandle, BleCommand,
    CancelOperationRequest, CancelOutcome, CommandDispatchError,
};

/// Platform implementation boundary. Rust implementations must not panic:
/// `BackendGate` propagates Rust panics normally rather than translating them into
/// typed fallback errors.
pub trait BleBackend: Send + Sync {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError>;

    /// Takes the backend's sole long-lived ingress root. Implementations may
    /// create temporary clones only for queued or in-flight callbacks and must
    /// release their root before `dispose` returns, including error paths.
    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError>;

    /// Dispatches one validated fire-and-forget BLE command.
    ///
    /// Commands a platform cannot serve must be rejected with
    /// [`CommandDispatchError::NotSupported`] rather than silently ignored or faked.
    fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError>;

    /// Requests cancellation of an accepted operation.
    ///
    /// The answer is a typed [`CancelOutcome`], not a bare success: "already finished" and "nothing
    /// in flight" are facts about the target, and a real dispatch fault stays on the error side.
    /// `Requested` only means this backend serialized the request; native work may still be
    /// stopping and the target keeps its original command identity. Backends never manufacture
    /// `OwnerUnavailable` unless their own owner is already gone.
    ///
    /// This call must return promptly without waiting for the operation's own native terminal.
    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError>;

    /// Stops native work and releases backend-owned resources, including ingress.
    /// Called synchronously by `BackendGate` shutdown or assembly rollback. This method,
    /// its synchronous callbacks, and backend Drop/deinit must not directly or
    /// indirectly wait for the owning `BackendGate`'s `dispose` to finish: shutdown
    /// cannot complete until they return. Backend-local idempotent cleanup is
    /// distinct from recursively closing the owning gate.
    fn dispose(&self) -> Result<(), BackendError>;

    /// Reports active native resource counts for post-shutdown verification.
    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        vec![("callbacks".to_owned(), 0)]
    }
}
