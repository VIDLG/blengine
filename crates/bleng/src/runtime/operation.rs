//! Caller-side operation ownership, typed decoding and native cancellation.
//!
//! The original actor oneshot is the only result delivery channel. A shared
//! observer lets cancellation see completion even while wait owns the ticket;
//! consuming or dropping delivery never implies native cancellation.
//!
//! # Operation ownership
//!
//! ```text
//! WaiterTicket
//!   └─ caller result delivery, lifecycle/error precedence, timeout
//!
//! OperationControl
//!   └─ independent predispatch/native cancellation capability
//!
//! OperationTicket<T>
//!   ├─ WaiterTicket
//!   └─ typed success decoder FnOnce(WaiterSuccess) -> Option<T>
//!         │
//!         ▼
//! ResultSlot<T>
//!   └─ Arc<Mutex<Option<OperationTicket<T>>>>; one result consumer
//!         │
//!         ▼
//! OperationHandoff<T>
//!   ├─ command_id
//!   ├─ OperationControl
//!   └─ ResultSlot<T>
//! ```

use std::sync::{Arc, Mutex as StdMutex};

use bleng_core::{CancelOutcome, CommandId};
use tokio::{
    sync::oneshot,
    time::{Instant, sleep_until},
};

use super::{
    RuntimeLifecycle, RuntimePhase,
    actor::ActorHandle,
    messages::OperationSpec,
    reservations::CancellationStart,
    shared::{OperationSubmission, SubmissionState},
};
use crate::waiter::{WaiterError, WaiterOutcome, WaiterSuccess};

/// Caller-side handle for one actor-owned operation.
///
/// Dropping the oneshot receiver retires caller delivery, but does not claim
/// cancellation of a native command already dispatched.
pub(super) struct WaiterTicket {
    pub(super) id: CommandId,
    result_rx: oneshot::Receiver<WaiterOutcome>,
    pub(super) actor: ActorHandle,
    pub(super) lifecycle: Arc<RuntimeLifecycle>,
    pub(super) submission: Option<Arc<SubmissionState>>,
}

impl WaiterTicket {
    pub(super) fn new(
        id: CommandId,
        result_rx: oneshot::Receiver<WaiterOutcome>,
        actor: ActorHandle,
        lifecycle: Arc<RuntimeLifecycle>,
    ) -> Self {
        Self {
            id,
            result_rx,
            actor,
            lifecycle,
            submission: None,
        }
    }

    fn finish_timeout(&self) -> WaiterOutcome {
        self.lifecycle.require_open()?;
        Err(WaiterError::Timeout)
    }

    fn completed_before_close(&self) -> bool {
        self.lifecycle.phase() == RuntimePhase::Closed
            && self
                .submission
                .as_ref()
                .is_some_and(|state| state.is_completed())
    }

    /// Waits by reference so a timed-out caller keeps the ticket: the receiver is untouched by a
    /// timeout, and the same result can still be claimed by a later wait.
    pub(super) async fn wait_until(&mut self, deadline: Instant) -> WaiterOutcome {
        let mut phase_rx = self.lifecycle.subscribe_phase();
        let timer = sleep_until(deadline);
        tokio::pin!(timer);
        let retain_settled = self.submission.is_some();
        loop {
            // A typed operation handle retains actor settlement independently of when its
            // caller claims it. Shutdown still fails an unsettled waiter Closed.
            if retain_settled && Instant::now() < deadline {
                match self.result_rx.try_recv() {
                    Ok(result) => {
                        if self.lifecycle.phase() == RuntimePhase::Faulted {
                            return Err(WaiterError::TransportFault);
                        }
                        return result;
                    }
                    Err(oneshot::error::TryRecvError::Closed) => {
                        self.lifecycle.require_open()?;
                        return Err(WaiterError::TransportFault);
                    }
                    Err(oneshot::error::TryRecvError::Empty) => {}
                }
            }
            // The close notification can beat actor teardown's result send.
            // Locally settled or actor-confirmed completed typed operations can
            // await that send; unfinished work sees Closed, and faults always win.
            let completed_before_close = self.completed_before_close();
            if !completed_before_close {
                self.lifecycle.require_open()?;
            }
            if Instant::now() >= deadline {
                if completed_before_close {
                    // Hand the claim back as Timeout instead of dropping the settled result as Closed.
                    return Err(WaiterError::Timeout);
                }
                return self.finish_timeout();
            }
            tokio::select! {
                biased;
                result = &mut self.result_rx => {
                    if !retain_settled || result.is_err()
                        || self.lifecycle.phase() == RuntimePhase::Faulted
                    {
                        self.lifecycle.require_open()?;
                    }
                    return result.unwrap_or(Err(WaiterError::TransportFault));
                }
                _ = &mut timer => {
                    match self.result_rx.try_recv() {
                        Ok(result) => {
                            if !retain_settled || self.lifecycle.phase() == RuntimePhase::Faulted {
                                self.lifecycle.require_open()?;
                            }
                            return result;
                        }
                        Err(oneshot::error::TryRecvError::Closed) => {
                            self.lifecycle.require_open()?;
                            return Err(WaiterError::TransportFault);
                        }
                        Err(oneshot::error::TryRecvError::Empty) => {}
                    }
                    if self.completed_before_close() {
                        return Err(WaiterError::Timeout);
                    }
                    return self.finish_timeout();
                }
                _ = phase_rx.changed() => {}
            }
        }
    }
}

/// Private control capability shared by typed operation handles.
#[derive(Clone)]
pub(crate) struct OperationControl {
    pub(super) actor: ActorHandle,
    pub(super) lifecycle: Arc<RuntimeLifecycle>,
    pub(super) submission: Option<Arc<SubmissionState>>,
}

impl OperationControl {
    /// Requests cancellation and answers with the typed outcome.
    pub(crate) async fn cancel(&self, command_id: CommandId) -> Result<CancelOutcome, WaiterError> {
        self.lifecycle.require_open()?;
        if let Some(state) = &self.submission {
            if state.is_locally_settled() {
                return Ok(CancelOutcome::AlreadyTerminal);
            }
            if !state.is_cancellable() {
                if state.is_completed() {
                    return Ok(CancelOutcome::AlreadyTerminal);
                }
                return Ok(CancelOutcome::NotCancellable);
            }
            if state.try_cancel_before_claim() {
                return Ok(CancelOutcome::Requested);
            }
            if state.is_locally_settled() {
                return Ok(CancelOutcome::AlreadyTerminal);
            }
        }
        let mut receiver = match self.actor.request_cancellation(command_id).await {
            Ok(CancellationStart::Answered(outcome)) => return Ok(outcome),
            Ok(CancellationStart::Pending(receiver)) => receiver,
            Err(error) => {
                if error == WaiterError::TransportFault {
                    self.lifecycle.require_open()?;
                    self.lifecycle.fault();
                }
                return Err(error);
            }
        };
        let mut phase_rx = self.lifecycle.subscribe_phase();
        loop {
            if let Some(result) = receiver.borrow_and_update().clone() {
                return result;
            }
            self.lifecycle.require_open()?;
            tokio::select! {
                result = receiver.changed() => {
                    if result.is_err() {
                        self.lifecycle.require_open()?;
                        return Err(WaiterError::TransportFault);
                    }
                }
                result = phase_rx.changed() => {
                    if result.is_err() {
                        return Err(WaiterError::TransportFault);
                    }
                }
            }
        }
    }
}

/// Internal typed ticket assembled after submission claim, erased to output type `T`.
pub(super) struct OperationTicket<T> {
    waiter: WaiterTicket,
    decode: Box<dyn FnOnce(WaiterSuccess) -> Option<T> + Send>,
}

impl<T: Send + 'static> OperationTicket<T> {
    pub(super) fn from_spec<M: OperationSpec<Output = T>>(
        mut waiter: WaiterTicket,
        submission: OperationSubmission<M::Resource>,
        correlation: M::Correlation,
    ) -> Self {
        waiter.submission = Some(Arc::clone(&submission.state));
        let resource = submission.resource;
        Self {
            waiter,
            decode: Box::new(move |success| {
                let allocated = *resource.get()?;
                M::decode_success(correlation, allocated, success)
            }),
        }
    }

    pub(super) fn into_handoff(self) -> OperationHandoff<T> {
        let command_id = self.waiter.id;
        let submission_state = self
            .waiter
            .submission
            .as_ref()
            .expect("OperationTicket always has submission state")
            .clone();
        let control = OperationControl {
            actor: self.waiter.actor.clone(),
            lifecycle: Arc::clone(&self.waiter.lifecycle),
            submission: self.waiter.submission.clone(),
        };
        OperationHandoff {
            command_id,
            control,
            result_slot: ResultSlot {
                submission_state,
                operation: Arc::new(StdMutex::new(Some(self))),
                #[cfg(test)]
                wait_pause: Arc::new(StdMutex::new(None)),
            },
        }
    }

    fn decode(self, outcome: WaiterOutcome) -> Result<T, WaiterError> {
        let lifecycle = Arc::clone(&self.waiter.lifecycle);
        let success = outcome?;
        let Some(output) = (self.decode)(success) else {
            lifecycle.fault();
            return Err(WaiterError::TransportFault);
        };
        Ok(output)
    }
}

struct ResultClaim<T> {
    slot: Arc<StdMutex<Option<OperationTicket<T>>>>,
    ticket: Option<OperationTicket<T>>,
}

impl<T: Send + 'static> ResultClaim<T> {
    async fn wait_until(&mut self, deadline: Instant) -> Result<T, WaiterError> {
        let ticket = self
            .ticket
            .as_mut()
            .expect("a claim owns its ticket until an outcome consumes it");
        let outcome = ticket.waiter.wait_until(deadline).await;
        if matches!(outcome, Err(WaiterError::Timeout)) {
            return Err(WaiterError::Timeout);
        }
        self.ticket
            .take()
            .expect("the ticket was present above")
            .decode(outcome)
    }
}

impl<T> Drop for ResultClaim<T> {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket.take()
            && let Ok(mut slot) = self.slot.lock()
            && slot.is_none()
        {
            *slot = Some(ticket);
        }
    }
}

/// Lightweight completion observer detached from the typed `T` payload.
#[derive(Clone)]
pub(crate) struct CompletionProbe(Arc<SubmissionState>);

impl CompletionProbe {
    pub(crate) fn is_completed(&self) -> bool {
        self.0.is_completed()
    }
}

/// Single-consumer result ownership for a typed operation.
pub(crate) struct ResultSlot<T> {
    operation: Arc<StdMutex<Option<OperationTicket<T>>>>,
    submission_state: Arc<SubmissionState>,
    #[cfg(test)]
    wait_pause: Arc<StdMutex<Option<tests::WaitPause>>>,
}

impl<T> ResultSlot<T> {
    pub(crate) fn completion_probe(&self) -> CompletionProbe {
        CompletionProbe(Arc::clone(&self.submission_state))
    }
}

impl<T: Send + 'static> ResultSlot<T> {
    pub(crate) fn claim_wait_until(
        &self,
        deadline: Instant,
    ) -> Result<
        impl std::future::Future<Output = Result<T, WaiterError>> + Send + 'static + use<T>,
        WaiterError,
    > {
        let operation = self
            .operation
            .lock()
            .map_err(|_| WaiterError::TransportFault)?
            .take()
            .ok_or(WaiterError::OperationResultConsumed)?;
        let mut claim = ResultClaim {
            slot: Arc::clone(&self.operation),
            ticket: Some(operation),
        };
        #[cfg(test)]
        let slot = self.clone();
        Ok(async move {
            #[cfg(test)]
            slot.pause_wait(false).await;
            let result = claim.wait_until(deadline).await;
            #[cfg(test)]
            slot.pause_wait(true).await;
            result
        })
    }
}

impl<T> Clone for ResultSlot<T> {
    fn clone(&self) -> Self {
        Self {
            operation: Arc::clone(&self.operation),
            submission_state: self.submission_state.clone(),
            #[cfg(test)]
            wait_pause: Arc::clone(&self.wait_pause),
        }
    }
}

/// One-way runtime-to-facade handoff for a submitted operation.
pub(crate) struct OperationHandoff<T> {
    result_slot: ResultSlot<T>,
    control: OperationControl,
    command_id: CommandId,
}

impl<T> OperationHandoff<T> {
    pub(crate) fn into_parts(self) -> (CommandId, OperationControl, ResultSlot<T>) {
        (self.command_id, self.control, self.result_slot)
    }
}

#[cfg(test)]
#[path = "tests/operation.rs"]
mod tests;
