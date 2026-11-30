//! The operation a host is currently waiting on, and the ability to cancel it.
//!
//! The daemon holds the host behind a mutex for the whole duration of an operation, so
//! "cancel what is running" cannot travel through the host: it would wait for the very
//! wait it wants to interrupt. This slot is the out-of-band channel. The host records
//! each submission here before it awaits, and any holder of a clone (the daemon) can
//! cancel it without taking the host lock.
//!
//! The slot is a *report*, not a promise: `cancel` forwards the request to the BLeng
//! operation, whose terminal is whatever the platform reports. A cancelled connect may
//! still leave a link — cancellation is not rollback.

use std::future::Future;
use std::sync::{Arc, Mutex};

use blehub::CommandId;
use bleng::{CancelOutcome, PendingOperation};
use bleng_protocol::OperationKindDto;

use crate::HostError;

/// One submitted command, before its terminal is consumed.
///
/// Every `begin_*` on a host returns one of these, and every waiting convenience method is written
/// as `begin_*()?.wait(ms)`. That is the point: **submission has exactly one path**, so a capability
/// cannot be reachable through a shortcut that skips the identity, the slot recording or the
/// typed cancellation.
///
/// The handle is `bleng`'s own operation type, so "what can I do with this submission" is answered
/// by the canonical facade rather than by a parallel list here. `wait` records the operation in the
/// host's [`OperationSlot`] for exactly the duration of the wait, which is what lets the daemon's
/// out-of-band `cancel` name the operation that is really in flight — and why a submission that is
/// merely *held* (a window between `begin_*` and its wait) never claims the slot.
pub struct PendingCommand<O> {
    kind: OperationKindDto,
    slot: OperationSlot,
    operation: Arc<O>,
}

// Manual impl: `Arc<O>` is always cloneable, so the handle does not require `O: Clone`.
impl<O> Clone for PendingCommand<O> {
    fn clone(&self) -> Self {
        Self {
            kind: self.kind,
            slot: self.slot.clone(),
            operation: Arc::clone(&self.operation),
        }
    }
}

impl<O> PendingCommand<O> {
    pub(super) fn new(kind: OperationKindDto, slot: OperationSlot, operation: Arc<O>) -> Self {
        Self {
            kind,
            slot,
            operation,
        }
    }

    /// The wire's name for this submission: what `cancel{operation}` matches and what
    /// `cancel_result{operation}` echoes.
    pub fn kind(&self) -> OperationKindDto {
        self.kind
    }

    /// The submitted operation itself, for a caller that needs its concrete identity (a lane bound
    /// to the submission, or its `command_id` for diagnostics).
    pub fn operation(&self) -> Arc<O> {
        Arc::clone(&self.operation)
    }

    /// The operation's stable command ID. Diagnostics only: it is not evidence that the command was
    /// admitted, that the platform accepted it, or that the BLE operation succeeded.
    pub fn command_id(&self) -> CommandId
    where
        O: PendingOperation,
    {
        self.operation.command_id()
    }
}

impl<O: OperationTerminal + PendingOperation + 'static> PendingCommand<O> {
    /// Consumes the single terminal, bounded by the caller's own deadline.
    ///
    /// Nothing is rolled back by a deadline or by dropping this future: the native operation keeps
    /// running, and `cancel` is the only request that asks the platform to withdraw it.
    pub async fn wait(&self, timeout_ms: u64) -> Result<O::Output, HostError> {
        let _in_flight = self.slot.record(self.kind, Arc::clone(&self.operation));
        <O as OperationTerminal>::wait(&self.operation, timeout_ms).await
    }

    /// Requests cancellation without consuming the terminal.
    ///
    /// The answer is `CancelOutcome`, not a bare success: "already terminal" and "not cancellable"
    /// are normal negatives a caller must be able to report. The operation's own `wait` still
    /// decides the terminal, so this can never be mistaken for a rollback.
    pub async fn cancel(&self) -> Result<CancelOutcome, HostError> {
        <O as OperationTerminal>::cancel(&self.operation).await
    }
}

/// What one submission's terminal is worth, as a type.
///
/// `bleng`'s operations are concrete on purpose (UniFFI and source-level API tooling need every
/// method visible), so they have no shared `wait` in the trait bound. This is that missing piece
/// and nothing else: it names the output type and forwards, which is what lets [`PendingCommand`]
/// be generic over all of them.
pub trait OperationTerminal: Send + Sync {
    /// The operation's single typed answer, not the submission acceptance.
    type Output: Send + 'static;

    /// Consumes the terminal. The timeout starts when this is called.
    fn wait(&self, timeout_ms: u64)
    -> impl Future<Output = Result<Self::Output, HostError>> + Send;

    /// Requests cancellation; the terminal still follows.
    fn cancel(&self) -> impl Future<Output = Result<CancelOutcome, HostError>> + Send;
}

macro_rules! operation_terminal {
    ($($operation:ty => $output:ty),* $(,)?) => {$(
        impl OperationTerminal for $operation {
            type Output = $output;

            fn wait(
                &self,
                timeout_ms: u64,
            ) -> impl Future<Output = Result<$output, HostError>> + Send {
                async move { <$operation>::wait(self, timeout_ms).await.map_err(HostError::from) }
            }

            fn cancel(&self) -> impl Future<Output = Result<CancelOutcome, HostError>> + Send {
                async move { <$operation>::cancel(self).await.map_err(HostError::from) }
            }
        }
    )*};
}

operation_terminal! {
    bleng::InitializeOperation => blehub::AdapterSnapshot,
    bleng::StartScanOperation => blehub::ScanSessionId,
    bleng::StopScanOperation => (),
    bleng::ConnectOperation => blehub::ConnectionId,
    bleng::DisconnectOperation => (),
    bleng::DiscoverGattOperation => blehub::GattDatabase,
    bleng::ReadOperation => Vec<u8>,
    bleng::WriteOperation => (),
    bleng::ReadDescriptorOperation => Vec<u8>,
    bleng::WriteDescriptorOperation => (),
    bleng::ReadRssiOperation => i16,
    bleng::MtuOperation => blehub::MtuInfo,
    bleng::SetConnectionPriorityOperation => (),
    bleng::QueryDevicesOperation => Vec<blehub::DeviceRecord>,
    bleng::AdoptPlatformOperation => blehub::PeripheralId,
    bleng::RefreshGattCacheOperation => (),
    bleng::SetAdapterEnabledOperation => (),
    bleng::AssociateCompanionDeviceOperation => (),
    bleng::EnableNotificationsOperation => bleng::NotificationSubscription,
    bleng::DisableNotificationsOperation => (),
    bleng::BondOperation => blehub::BondState,
}

/// One submitted operation: what it is, and a handle that can cancel it.
///
/// The kind is supplied by the host method that submits the operation — the one place that knows
/// — and it is *not* derived from the handle: `OperationKindDto` is wire vocabulary and `bleng`
/// must not depend on `bleng-protocol` (that would put serde and the ts-rs proc macro under a
/// phone build). The handle is `bleng::PendingOperation`, so adding an operation costs one row in
/// `bleng`'s table and never a second list here.
#[derive(Clone)]
pub struct InFlightOperation {
    kind: OperationKindDto,
    pending: Arc<dyn PendingOperation>,
}

impl InFlightOperation {
    /// The wire's name for this operation: what `cancel{operation}` matches and what
    /// `cancel_result{operation}` echoes.
    ///
    /// Returning the wire enum rather than a string is the whole point: a daemon, a CLI and a
    /// window all branch on this value, and there is exactly one spelling per kind.
    pub fn kind(&self) -> OperationKindDto {
        self.kind
    }

    /// The operation's stable command ID. Diagnostics only: it is not evidence that the command
    /// was admitted, that the platform accepted it, or that the BLE operation succeeded.
    pub fn command_id(&self) -> CommandId {
        self.pending.command_id()
    }

    /// Asks BLeng to cancel. The operation's own `wait` still decides the terminal, so a
    /// caller cannot mistake this for "the platform rolled back".
    ///
    /// The answer is `CancelOutcome`, not a bare success: "already terminal" and "nothing in
    /// flight" are normal negatives a lease must be able to report as `cancelled: false`.
    /// A typed [`HostError`] is reserved for a real failure; the daemon logs it as
    /// `cancel.failed` and never as an answer.
    pub async fn cancel(&self) -> Result<CancelOutcome, HostError> {
        Ok(self.pending.cancel().await?)
    }
}

/// The single slot a host fills while it waits for one operation.
///
/// Cloning shares the slot, which is how the daemon keeps a handle it can use while the
/// host mutex is held.
#[derive(Clone, Default)]
pub struct OperationSlot {
    inner: Arc<Mutex<SlotCell>>,
}

/// What the slot holds, plus the counter that makes each recording identifiable.
///
/// The token is what a [`SlotGuard`] releases by: a guard that is dropped late (or nested inside a
/// newer recording) must not erase somebody else's operation.
#[derive(Default)]
struct SlotCell {
    next_token: u64,
    current: Option<(u64, InFlightOperation)>,
}

impl OperationSlot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `kind`/`pending` until the returned guard is dropped.
    ///
    /// Generic in the handle so a caller keeps the concrete type at the call site (`Arc::clone(&
    /// operation)`, no cast); the type erasure to `Arc<dyn PendingOperation>` happens here, once.
    ///
    /// A guard rather than a `set`/`clear` pair: a wait is a future, and a future that is dropped
    /// — a client that disconnects mid-operation, a task the runtime cancels — never reaches the
    /// `clear` that follows it. The slot would then keep reporting an operation that no longer
    /// exists as the one `cancel` should interrupt, which is exactly the answer nobody can
    /// distinguish from a live one.
    pub fn record<P>(&self, kind: OperationKindDto, pending: Arc<P>) -> SlotGuard
    where
        P: PendingOperation + 'static,
    {
        let pending: Arc<dyn PendingOperation> = pending;
        // A poisoned lock here guards a `u64` and one handle: taking the value back is better than
        // refusing to record, which would silently disable `cancel` for the rest of the process.
        let mut cell = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let token = cell.next_token;
        cell.next_token += 1;
        cell.current = Some((token, InFlightOperation { kind, pending }));
        drop(cell);
        SlotGuard {
            slot: self.clone(),
            token,
        }
    }

    /// Ends one recording. Called by [`SlotGuard::drop`]; a token that is no longer current
    /// clears nothing.
    fn release(&self, token: u64) {
        if let Ok(mut cell) = self.inner.lock()
            && matches!(cell.current, Some((current, _)) if current == token)
        {
            cell.current = None;
        }
    }

    /// The operation in flight, if any.
    pub fn current(&self) -> Option<InFlightOperation> {
        self.inner.lock().ok().and_then(|cell| {
            cell.current
                .as_ref()
                .map(|(_, operation)| operation.clone())
        })
    }

    /// The kind of the operation in flight, for diagnostics and `cancel` matching.
    pub fn kind(&self) -> Option<OperationKindDto> {
        self.inner
            .lock()
            .ok()
            .and_then(|cell| cell.current.as_ref().map(|(_, operation)| operation.kind()))
    }
}

/// One recording's lifetime.
///
/// Dropping it releases the slot, so every early return — `?`, a cancelled future, a panic — is
/// covered. A caller that finishes waiting but wants the slot free before doing more work calls
/// `drop(guard)` at exactly the point the old explicit clear sat.
#[must_use = "the recording ends when this guard is dropped, so bind it across the wait"]
pub struct SlotGuard {
    slot: OperationSlot,
    token: u64,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.slot.release(self.token);
    }
}
