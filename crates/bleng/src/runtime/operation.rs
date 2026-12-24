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

use std::{
    future::poll_fn,
    pin::{Pin, pin},
    sync::{Arc, Mutex as StdMutex, Weak},
    task::Poll,
};

use bleng_core::{CancelOutcome, CommandId};
use tokio::{
    sync::{OwnedSemaphorePermit, oneshot},
    time::{Instant, sleep_until},
};

use super::{
    RuntimeLifecycle, RuntimePhase,
    actor::ActorHandle,
    messages::{InboxItem, OperationSpec},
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

    /// Waits by reference so a timed-out caller keeps the ticket: the receiver is untouched by a
    /// timeout, and the same result can still be claimed by a later wait.
    pub(super) async fn wait_until(&mut self, deadline: Instant) -> WaiterOutcome {
        let mut phase_rx = self.lifecycle.subscribe_phase();
        let mut timer = pin!(sleep_until(deadline));
        let mut wait = poll_fn(|cx| {
            // Polling a ready oneshot consumes it. Check the absolute deadline on
            // every poll, including a wake before the timer driver catches up.
            let expired = timer.as_mut().poll(cx).is_ready() || Instant::now() >= deadline;
            let delivery = if expired {
                Poll::Pending
            } else {
                Pin::new(&mut self.result_rx).poll(cx)
            };

            // Check the gate after polling. Only typed settlements survive normal
            // close, which can race ahead of the send for a confirmed completion.
            match self.lifecycle.phase() {
                RuntimePhase::Open => {}
                RuntimePhase::Faulted => return Poll::Ready(Err(WaiterError::TransportFault)),
                RuntimePhase::Closed => {
                    let retained = match (&self.submission, &delivery) {
                        (None, _) => false,
                        (Some(_), Poll::Ready(result)) => result.is_ok(),
                        (Some(state), Poll::Pending) => state.is_completed(),
                    };
                    if !retained {
                        return Poll::Ready(Err(WaiterError::Closed));
                    }
                }
            }
            if expired {
                Poll::Ready(Err(WaiterError::Timeout))
            } else {
                delivery.map(|result| result.unwrap_or(Err(WaiterError::TransportFault)))
            }
        });
        loop {
            tokio::select! {
                outcome = &mut wait => return outcome,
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
    pub(super) submission: Option<(Arc<SubmissionState>, Weak<OwnedSemaphorePermit>)>,
}

impl OperationControl {
    /// Requests cancellation and answers with the typed outcome.
    pub(crate) async fn cancel(&self, command_id: CommandId) -> Result<CancelOutcome, WaiterError> {
        self.lifecycle.require_open()?;
        if let Some((state, withdrawal)) = &self.submission {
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
                // Only the CAS winner can enqueue a notice. Sharing the original permit
                // bounds outstanding notices even if admission races this send.
                if let Some(permit) = withdrawal.upgrade() {
                    let _ = self.actor.inbox_tx.send(InboxItem::WithdrawParked(permit));
                }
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

    pub(super) fn into_submission(
        self,
        withdrawal: Weak<OwnedSemaphorePermit>,
    ) -> OperationHandoff<T> {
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
            submission: Some((Arc::clone(&submission_state), withdrawal)),
        };
        OperationHandoff {
            command_id,
            control,
            result_slot: ResultSlot {
                submission_state,
                operation: Arc::new(StdMutex::new(SlotState::Pending(self))),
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

enum SlotState<T> {
    Pending(OperationTicket<T>),
    Claimed,
    Ready(Result<T, WaiterError>),
    Consumed,
}

struct ResultClaim<T> {
    slot: Arc<StdMutex<SlotState<T>>>,
    ticket: Option<OperationTicket<T>>,
}

fn stash_ready_slot<T>(slot: &StdMutex<SlotState<T>>, result: Result<T, WaiterError>) {
    if let Ok(mut guard) = slot.lock()
        && matches!(*guard, SlotState::Claimed | SlotState::Consumed)
    {
        *guard = SlotState::Ready(result);
    }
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

    fn stash_ready(&self, result: Result<T, WaiterError>) {
        stash_ready_slot(&self.slot, result);
    }

    fn mark_consumed(&self) {
        if let Ok(mut slot) = self.slot.lock()
            && matches!(*slot, SlotState::Claimed)
        {
            *slot = SlotState::Consumed;
        }
    }
}

impl<T> Drop for ResultClaim<T> {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket.take()
            && let Ok(mut slot) = self.slot.lock()
            && matches!(*slot, SlotState::Claimed)
        {
            *slot = SlotState::Pending(ticket);
        }
    }
}

/// Lightweight completion observer detached from the typed `T` payload.
#[derive(Clone)]
pub(crate) struct CompletionProbe(Arc<SubmissionState>);

impl CompletionProbe {
    pub(crate) fn has_definitive_failure(&self) -> bool {
        self.0.is_cancelled() || self.0.result_tx.has_definitive_failure()
    }

    pub(crate) fn is_completed(&self) -> bool {
        self.0.is_completed()
    }
}

/// Single-consumer result ownership for a typed operation.
pub(crate) struct ResultSlot<T> {
    operation: Arc<StdMutex<SlotState<T>>>,
    submission_state: Arc<SubmissionState>,
    #[cfg(test)]
    wait_pause: Arc<StdMutex<Option<tests::WaitPause>>>,
}

impl<T> ResultSlot<T> {
    pub(crate) fn completion_probe(&self) -> CompletionProbe {
        CompletionProbe(Arc::clone(&self.submission_state))
    }

    fn stash_ready(&self, result: Result<T, WaiterError>) {
        stash_ready_slot(&self.operation, result);
    }
}

enum ClaimedWait<T, F> {
    Ready(Result<T, WaiterError>),
    Scheduled {
        future: F,
        delivery_rx: tokio::sync::oneshot::Receiver<Result<T, WaiterError>>,
    },
}

struct DeliveryGuard<T> {
    slot: ResultSlot<T>,
    rx: Option<tokio::sync::oneshot::Receiver<Result<T, WaiterError>>>,
}

impl<T> Drop for DeliveryGuard<T> {
    fn drop(&mut self) {
        if let Some(mut rx) = self.rx.take() {
            rx.close();
            if let Ok(result) = rx.try_recv()
                && !matches!(result, Err(WaiterError::Timeout))
            {
                self.slot.stash_ready(result);
            }
        }
    }
}

impl<T: Send + 'static> ResultSlot<T> {
    fn claim_cancel_safe_wait_until(
        &self,
        deadline: Instant,
    ) -> Result<
        ClaimedWait<T, impl std::future::Future<Output = ()> + Send + 'static + use<T>>,
        WaiterError,
    > {
        let operation = {
            let mut slot = self
                .operation
                .lock()
                .map_err(|_| WaiterError::TransportFault)?;
            match std::mem::replace(&mut *slot, SlotState::Claimed) {
                SlotState::Pending(ticket) => ticket,
                SlotState::Ready(ready) => {
                    *slot = SlotState::Consumed;
                    return Ok(ClaimedWait::Ready(ready));
                }
                prev @ (SlotState::Claimed | SlotState::Consumed) => {
                    *slot = prev;
                    return Err(WaiterError::OperationResultConsumed);
                }
            }
        };
        let (delivery_tx, delivery_rx) = tokio::sync::oneshot::channel();
        let mut claim = ResultClaim {
            slot: Arc::clone(&self.operation),
            ticket: Some(operation),
        };
        #[cfg(test)]
        let wait_pause = Arc::clone(&self.wait_pause);
        Ok(ClaimedWait::Scheduled {
            delivery_rx,
            future: async move {
                #[cfg(test)]
                tests::pause_wait_slot(&wait_pause, false).await;
                let result = claim.wait_until(deadline).await;
                #[cfg(test)]
                tests::pause_wait_slot(&wait_pause, true).await;
                if matches!(result, Err(WaiterError::Timeout)) {
                    let _ = delivery_tx.send(result);
                } else {
                    match delivery_tx.send(result) {
                        Ok(()) => claim.mark_consumed(),
                        Err(unsent) => claim.stash_ready(unsent),
                    }
                }
            },
        })
    }

    /// Runs the cancel-safe wait protocol on `owner`'s private runtime, preserving any completed
    /// result if the caller drops its future after settlement.
    pub(crate) async fn wait_on(
        &self,
        owner: &Arc<super::RuntimeOwner>,
        deadline: Instant,
    ) -> Result<T, crate::BlengError> {
        match self.claim_cancel_safe_wait_until(deadline)? {
            ClaimedWait::Ready(result) => result.map_err(crate::BlengError::from),
            ClaimedWait::Scheduled {
                future,
                delivery_rx,
            } => {
                let mut guard = DeliveryGuard {
                    slot: self.clone(),
                    rx: Some(delivery_rx),
                };
                owner.run_task(future).await?;
                let rx = guard
                    .rx
                    .take()
                    .expect("delivery receiver present until task finishes");
                match rx.await {
                    Ok(result) => result.map_err(crate::BlengError::from),
                    Err(_) => Err(crate::BlengError::WorkerStopped),
                }
            }
        }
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
