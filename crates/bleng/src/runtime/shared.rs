//! Shared ID allocation and predispatch submission mechanics for one runtime.

use std::sync::{
    Arc, Mutex, OnceLock, Weak,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};

use bleng_core::{BondState, CommandId};

use crate::waiter::{WaiterError, WaiterSender};

/// Android may drop the link before reporting BOND_NONE for a successful removal.
pub(crate) const fn bond_survives_disconnect(success_state: BondState) -> bool {
    matches!(success_state, BondState::None)
}

/// Called synchronously after ID allocation and before the actor can claim the command.
pub(crate) type AttachStart<'a> = &'a mut dyn FnMut(CommandId) -> Weak<dyn StartFailureTarget>;

/// Lock-free start-failure sink implemented by operation-coupled observation lanes
/// (`ScanDelivery`, `NotificationDelivery`, `BondProgressDelivery`).
pub(crate) trait StartFailureTarget: Send + Sync {
    fn mark_start_failed(&self);

    /// Returns true when the lane directly observes `BleEvent::CommandCompleted`
    /// failures in canonical event order (`BondProgressDelivery`), so actor-side
    /// operation failures (`WaiterError::Operation`) must not bypass deferred
    /// event publication by stamping `StartFailed` early.
    fn observes_command_completed(&self) -> bool {
        false
    }
}

struct StartState {
    succeeded: Option<bool>,
    deferred_native: Option<bool>,
    target: Weak<dyn StartFailureTarget>,
}

/// Optional start-failure observer attached to an operation-coupled observation lane.
pub(crate) struct StartObserver(Mutex<StartState>);

impl StartObserver {
    pub(crate) fn new(target: Weak<dyn StartFailureTarget>) -> Self {
        Self(Mutex::new(StartState {
            succeeded: None,
            deferred_native: None,
            target,
        }))
    }

    pub(crate) fn record_completion(&self, succeeded: bool, cancellation_pending: bool) {
        let notify = {
            let mut state = self.0.lock().expect("start observer lock");
            if state.succeeded.is_some() {
                None
            } else if cancellation_pending {
                state.deferred_native.get_or_insert(succeeded);
                None
            } else {
                let final_succeeded = state.deferred_native.unwrap_or(succeeded);
                state.succeeded = Some(final_succeeded);
                state.deferred_native = None;
                (!final_succeeded).then(|| state.target.upgrade()).flatten()
            }
        };
        if let Some(target) = notify {
            target.mark_start_failed();
        }
    }

    pub(crate) fn record_operation_failure(&self, cancellation_pending: bool) {
        let observes_command_completed = {
            let state = self.0.lock().expect("start observer lock");
            state
                .target
                .upgrade()
                .is_some_and(|target| target.observes_command_completed())
        };
        if observes_command_completed {
            return;
        }
        self.record_completion(false, cancellation_pending);
    }

    pub(crate) fn take_deferred_outcome(&self) -> Option<bool> {
        let mut state = self.0.lock().expect("start observer lock");
        if state.succeeded.is_some() {
            None
        } else {
            state.deferred_native.take()
        }
    }

    pub(crate) fn resolve_cancellation(&self, accepted: bool) {
        let notify = {
            let mut state = self.0.lock().expect("start observer lock");
            if state.succeeded.is_some() {
                None
            } else {
                let final_succeeded = if accepted {
                    false
                } else {
                    match state.deferred_native {
                        Some(v) => v,
                        None => return,
                    }
                };
                state.succeeded = Some(final_succeeded);
                state.deferred_native = None;
                (!final_succeeded).then(|| state.target.upgrade()).flatten()
            }
        };
        if let Some(target) = notify {
            target.mark_start_failed();
        }
    }
}

/// Cloneable observation of actor-confirmed native completion.
#[derive(Default)]
struct CompletionState {
    completed: AtomicBool,
    start: OnceLock<Arc<StartObserver>>,
}

#[derive(Clone, Default)]
pub(crate) struct CompletionObserver(Arc<CompletionState>);

impl CompletionObserver {
    pub(crate) fn is_completed(&self) -> bool {
        self.0.completed.load(Ordering::Acquire)
    }

    pub(in crate::runtime) fn confirm_completed(&self) {
        self.0.completed.store(true, Ordering::Release);
    }

    pub(in crate::runtime) fn record_outcome(&self, succeeded: bool, cancellation_pending: bool) {
        if let Some(observer) = self.0.start.get() {
            observer.record_completion(succeeded, cancellation_pending);
        }
    }

    pub(in crate::runtime) fn record_operation_failure(&self, cancellation_pending: bool) {
        if let Some(observer) = self.0.start.get() {
            observer.record_operation_failure(cancellation_pending);
        }
    }

    pub(in crate::runtime) fn take_deferred_outcome(&self) -> Option<bool> {
        self.0
            .start
            .get()
            .and_then(|observer| observer.take_deferred_outcome())
    }

    pub(in crate::runtime) fn resolve_cancellation_outcome(&self, accepted: bool) {
        if let Some(observer) = self.0.start.get() {
            observer.resolve_cancellation(accepted);
        }
    }
}

/// Nonzero IDs. Separate command and actor-owned resource allocators never
/// wrap or reuse IDs; allocation is not rolled back after failed admission.
#[derive(Debug, Default)]
pub(crate) struct IdGenerator {
    last_issued: AtomicU64,
}

impl IdGenerator {
    pub(crate) fn allocate(&self) -> Result<u64, WaiterError> {
        self.last_issued
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |last| {
                last.checked_add(1)
            })
            .map(|last| last + 1)
            .map_err(|_| WaiterError::IdExhausted)
    }
}

/// One atomic linearization point for explicit predispatch cancellation versus claim.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubmissionPhase {
    Pending = 0,
    Claimed = 1,
    Cancelled = 2,
    LocallySettled = 3,
}

impl From<SubmissionPhase> for u8 {
    fn from(phase: SubmissionPhase) -> Self {
        phase as u8
    }
}

impl TryFrom<u8> for SubmissionPhase {
    type Error = u8;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Pending),
            1 => Ok(Self::Claimed),
            2 => Ok(Self::Cancelled),
            3 => Ok(Self::LocallySettled),
            other => Err(other),
        }
    }
}

pub(super) struct SubmissionState {
    phase: AtomicU8,
    cancellable: bool,
    pub(super) result_tx: WaiterSender,
    completion: OnceLock<CompletionObserver>,
    start: OnceLock<Arc<StartObserver>>,
}

impl SubmissionState {
    fn phase(&self) -> Option<SubmissionPhase> {
        SubmissionPhase::try_from(self.phase.load(Ordering::Acquire)).ok()
    }

    pub(super) fn is_locally_settled(&self) -> bool {
        matches!(
            self.phase(),
            Some(SubmissionPhase::Cancelled | SubmissionPhase::LocallySettled)
        )
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.phase() == Some(SubmissionPhase::Cancelled)
    }

    pub(super) fn is_completed(&self) -> bool {
        self.is_locally_settled()
            || self
                .completion
                .get()
                .is_some_and(CompletionObserver::is_completed)
    }

    pub(super) fn is_cancellable(&self) -> bool {
        self.cancellable
    }

    pub(super) fn try_cancel_before_claim(&self) -> bool {
        if !self.cancellable {
            return false;
        }
        if self
            .phase
            .compare_exchange(
                SubmissionPhase::Pending.into(),
                SubmissionPhase::Cancelled.into(),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            if let Some(observer) = self.start.get() {
                observer.record_completion(false, false);
            }
            self.result_tx.send(Err(WaiterError::Cancelled));
            true
        } else {
            false
        }
    }

    /// Admission rejection competes at the same CAS as cancellation/claim.
    pub(super) fn reject(&self, error: WaiterError) {
        match self.phase.compare_exchange(
            SubmissionPhase::Pending.into(),
            SubmissionPhase::LocallySettled.into(),
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                // Owner retirement is observed via OwnerRetired rather than StartFailed.
                if !matches!(error, WaiterError::Closed | WaiterError::TransportFault)
                    && let Some(observer) = self.start.get()
                {
                    observer.record_completion(false, false);
                }
                self.result_tx.send(Err(error));
            }
            Err(previous)
                if matches!(
                    SubmissionPhase::try_from(previous),
                    Ok(SubmissionPhase::Cancelled | SubmissionPhase::LocallySettled)
                ) => {}
            Err(_) => debug_assert!(false, "admission cannot reject after dispatch claim"),
        }
    }
}

/// Queued entry and handle share identity and access to the sole result sender.
pub(crate) struct OperationSubmission<Resource = ()> {
    pub(super) id: CommandId,
    pub(super) state: Arc<SubmissionState>,
    pub(super) resource: Arc<OnceLock<Resource>>,
}

impl<R> Clone for OperationSubmission<R> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            state: Arc::clone(&self.state),
            resource: Arc::clone(&self.resource),
        }
    }
}

impl<R> OperationSubmission<R> {
    pub(super) fn new(id: CommandId, result_tx: WaiterSender, cancellable: bool) -> Self {
        Self {
            id,
            state: Arc::new(SubmissionState {
                phase: AtomicU8::new(SubmissionPhase::Pending.into()),
                cancellable,
                result_tx,
                completion: OnceLock::new(),
                start: OnceLock::new(),
            }),
            resource: Arc::new(OnceLock::new()),
        }
    }

    pub(crate) fn attach_start_target(&self, target: Weak<dyn StartFailureTarget>) {
        let _ = self.state.start.set(Arc::new(StartObserver::new(target)));
    }

    pub(super) fn try_claim(&self) -> bool {
        self.state
            .phase
            .compare_exchange(
                SubmissionPhase::Pending.into(),
                SubmissionPhase::Claimed.into(),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    pub(super) fn resolve(&self, result: Result<R, WaiterError>) {
        match result {
            Ok(resource) => {
                let _ = self.resource.set(resource);
            }
            Err(error) => self.state.reject(error),
        }
    }

    pub(super) fn observe_completion(&self, completion: CompletionObserver) {
        if let Some(observer) = self.state.start.get() {
            let _ = completion.0.start.set(Arc::clone(observer));
        }
        let _ = self.state.completion.set(completion);
    }
}

#[cfg(test)]
#[path = "tests/shared.rs"]
mod tests;
