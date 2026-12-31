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
    sync::{OwnedSemaphorePermit, oneshot, watch},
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

/// A restored result is still unclaimed: apply the same owner and deadline precedence
/// as when polling the original ticket. Only normal close preserves a settlement.
fn check_wait(
    phase: RuntimePhase,
    expired: bool,
    retained: impl FnOnce() -> bool,
) -> Result<(), WaiterError> {
    match phase {
        RuntimePhase::Faulted => Err(WaiterError::TransportFault),
        RuntimePhase::Closed if !retained() => Err(WaiterError::Closed),
        _ if expired => Err(WaiterError::Timeout),
        _ => Ok(()),
    }
}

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
            check_wait(self.lifecycle.phase(), expired, || {
                match (&self.submission, &delivery) {
                    (None, _) => false,
                    (Some(_), Poll::Ready(result)) => result.is_ok(),
                    (Some(state), Poll::Pending) => state.is_completed(),
                }
            })?;
            delivery.map(|result| result.unwrap_or(Err(WaiterError::TransportFault)))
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
                operation: Arc::new(StdMutex::new(SlotInner {
                    lifecycle: Arc::clone(&self.waiter.lifecycle),
                    state: SlotState::Pending(self),
                    next_claim_id: 0,
                })),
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

struct SlotInner<T> {
    lifecycle: Arc<RuntimeLifecycle>,
    state: SlotState<T>,
    next_claim_id: u64,
}

enum SlotState<T> {
    Pending(OperationTicket<T>),
    Claimed(u64),
    /// The previous `wait_on` future was dropped while its private runtime task is still unwinding
    /// `ResultClaim`. Immediate retries await this signal instead of falsely seeing `Claimed`.
    Aborting(u64, watch::Sender<bool>),
    Ready(Result<T, WaiterError>),
    Consumed,
}

struct ResultClaim<T> {
    slot: Arc<StdMutex<SlotInner<T>>>,
    claim_id: u64,
    ticket: Option<OperationTicket<T>>,
}

fn stash_ready_slot<T>(
    slot: &StdMutex<SlotInner<T>>,
    claim_id: u64,
    result: Result<T, WaiterError>,
) {
    let notify = {
        let Ok(mut guard) = slot.lock() else {
            return;
        };
        let can_stash = match &guard.state {
            SlotState::Claimed(id) | SlotState::Aborting(id, _) => *id == claim_id,
            SlotState::Consumed => true,
            SlotState::Pending(_) | SlotState::Ready(_) => false,
        };
        if !can_stash {
            return;
        }
        match std::mem::replace(&mut guard.state, SlotState::Ready(result)) {
            SlotState::Aborting(_, tx) => Some(tx),
            _ => None,
        }
    };
    if let Some(tx) = notify {
        let _ = tx.send(true);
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
        stash_ready_slot(&self.slot, self.claim_id, result);
    }

    fn mark_consumed(&self) {
        let notify = {
            let Ok(mut slot) = self.slot.lock() else {
                return;
            };
            let matches_claim = matches!(
                slot.state,
                SlotState::Claimed(id) | SlotState::Aborting(id, _) if id == self.claim_id
            );
            if !matches_claim {
                return;
            }
            match std::mem::replace(&mut slot.state, SlotState::Consumed) {
                SlotState::Aborting(_, tx) => Some(tx),
                _ => None,
            }
        };
        if let Some(tx) = notify {
            let _ = tx.send(true);
        }
    }
}

impl<T> Drop for ResultClaim<T> {
    fn drop(&mut self) {
        let notify = {
            let Ok(mut slot) = self.slot.lock() else {
                return;
            };
            let matches_claim = matches!(
                slot.state,
                SlotState::Claimed(id) | SlotState::Aborting(id, _) if id == self.claim_id
            );
            if !matches_claim {
                None
            } else if let Some(ticket) = self.ticket.take() {
                match std::mem::replace(&mut slot.state, SlotState::Pending(ticket)) {
                    SlotState::Aborting(_, tx) => Some(tx),
                    _ => None,
                }
            } else {
                // Ticket was already consumed (e.g., decode panicked or task aborted after taking
                // the ticket): clear `Claimed`/`Aborting` to `Consumed` so no `DeliveryGuard` can
                // ever wedge the slot in `Aborting`.
                match std::mem::replace(&mut slot.state, SlotState::Consumed) {
                    SlotState::Aborting(_, tx) => Some(tx),
                    _ => None,
                }
            }
        };
        if let Some(tx) = notify {
            let _ = tx.send(true);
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
    operation: Arc<StdMutex<SlotInner<T>>>,
    submission_state: Arc<SubmissionState>,
    #[cfg(test)]
    wait_pause: Arc<StdMutex<Option<tests::WaitPause>>>,
}

impl<T> ResultSlot<T> {
    pub(crate) fn completion_probe(&self) -> CompletionProbe {
        CompletionProbe(Arc::clone(&self.submission_state))
    }

    fn stash_ready(&self, claim_id: u64, result: Result<T, WaiterError>) {
        stash_ready_slot(&self.operation, claim_id, result);
    }
}

enum ClaimedWait<T, F> {
    Ready(Result<T, WaiterError>),
    Aborting(watch::Receiver<bool>),
    Scheduled {
        claim_id: u64,
        future: F,
        delivery_rx: tokio::sync::oneshot::Receiver<Result<T, WaiterError>>,
    },
}

struct DeliveryGuard<T> {
    slot: ResultSlot<T>,
    claim_id: u64,
    rx: Option<tokio::sync::oneshot::Receiver<Result<T, WaiterError>>>,
}

impl<T> Drop for DeliveryGuard<T> {
    fn drop(&mut self) {
        if let Some(mut rx) = self.rx.take() {
            rx.close();
            if let Ok(result) = rx.try_recv()
                && !matches!(result, Err(WaiterError::Timeout))
            {
                self.slot.stash_ready(self.claim_id, result);
                return;
            }
            if let Ok(mut guard) = self.slot.operation.lock()
                && matches!(guard.state, SlotState::Claimed(id) if id == self.claim_id)
            {
                let (tx, _) = watch::channel(false);
                guard.state = SlotState::Aborting(self.claim_id, tx);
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
        let (claim_id, operation) = {
            let mut slot = self
                .operation
                .lock()
                .map_err(|_| WaiterError::TransportFault)?;
            let next_id = slot.next_claim_id.wrapping_add(1);
            match std::mem::replace(&mut slot.state, SlotState::Claimed(next_id)) {
                SlotState::Pending(ticket) => {
                    slot.next_claim_id = next_id;
                    (next_id, ticket)
                }
                SlotState::Ready(ready) => {
                    let status =
                        check_wait(slot.lifecycle.phase(), Instant::now() >= deadline, || {
                            !matches!(ready, Err(WaiterError::Closed))
                        });
                    if matches!(status, Err(WaiterError::Timeout)) {
                        slot.state = SlotState::Ready(ready);
                        return Ok(ClaimedWait::Ready(Err(WaiterError::Timeout)));
                    }
                    slot.state = SlotState::Consumed;
                    return Ok(ClaimedWait::Ready(status.and(ready)));
                }
                SlotState::Aborting(id, tx) => {
                    let rx = tx.subscribe();
                    slot.state = SlotState::Aborting(id, tx);
                    return Ok(ClaimedWait::Aborting(rx));
                }
                prev @ (SlotState::Claimed(_) | SlotState::Consumed) => {
                    slot.state = prev;
                    return Err(WaiterError::OperationResultConsumed);
                }
            }
        };
        let (delivery_tx, delivery_rx) = tokio::sync::oneshot::channel();
        let mut claim = ResultClaim {
            slot: Arc::clone(&self.operation),
            claim_id,
            ticket: Some(operation),
        };
        #[cfg(test)]
        let wait_pause = Arc::clone(&self.wait_pause);
        Ok(ClaimedWait::Scheduled {
            claim_id,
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
        loop {
            match self.claim_cancel_safe_wait_until(deadline)? {
                ClaimedWait::Ready(result) => return result.map_err(crate::BlengError::from),
                ClaimedWait::Aborting(mut rx) => {
                    owner
                        .run_task(async move {
                            tokio::time::timeout_at(deadline, rx.wait_for(|done| *done))
                                .await
                                .map_err(|_| crate::BlengError::Timeout)
                                .map(|_| ())
                        })
                        .await??;
                }
                ClaimedWait::Scheduled {
                    claim_id,
                    future,
                    delivery_rx,
                } => {
                    let mut guard = DeliveryGuard {
                        slot: self.clone(),
                        claim_id,
                        rx: Some(delivery_rx),
                    };
                    owner.run_task(future).await?;
                    let rx = guard
                        .rx
                        .take()
                        .expect("delivery receiver present until task finishes");
                    return match rx.await {
                        Ok(result) => result.map_err(crate::BlengError::from),
                        Err(_) => Err(crate::BlengError::WorkerStopped),
                    };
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
