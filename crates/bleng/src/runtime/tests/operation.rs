use super::*;
use std::{
    future::{Future, poll_fn},
    task::Poll,
    time::Duration,
};

impl<T> OperationHandoff<T> {
    pub(in crate::runtime) fn result_slot(&self) -> &ResultSlot<T> {
        &self.result_slot
    }
}

pub(super) struct WaitPause {
    pub(super) after_result: bool,
    pub(super) entered: oneshot::Sender<()>,
    pub(super) release: oneshot::Receiver<()>,
}

pub(super) async fn pause_wait_slot(wait_pause: &StdMutex<Option<WaitPause>>, after_result: bool) {
    let pause = {
        let mut pause = wait_pause.lock().unwrap();
        if pause
            .as_ref()
            .is_some_and(|pause| pause.after_result == after_result)
        {
            pause.take()
        } else {
            None
        }
    };
    if let Some(pause) = pause {
        let _ = pause.entered.send(());
        let _ = pause.release.await;
    }
}

impl<T> ResultSlot<T> {
    pub(crate) fn pause_wait_for_test(
        &self,
        after_result: bool,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered, entered_rx) = oneshot::channel();
        let (release_tx, release) = oneshot::channel();
        *self.wait_pause.lock().unwrap() = Some(WaitPause {
            after_result,
            entered,
            release,
        });
        (entered_rx, release_tx)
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
        let claimed = self.claim_cancel_safe_wait_until(deadline)?;
        Ok(async move {
            match claimed {
                ClaimedWait::Ready(result) => result,
                ClaimedWait::Scheduled {
                    claim_id: _,
                    future,
                    delivery_rx,
                } => {
                    future.await;
                    delivery_rx
                        .await
                        .unwrap_or(Err(WaiterError::TransportFault))
                }
                ClaimedWait::Aborting(_) => Err(WaiterError::OperationResultConsumed),
            }
        })
    }

    pub(crate) async fn wait(&self, timeout: Duration) -> Result<T, WaiterError> {
        self.wait_until(Instant::now() + timeout).await
    }

    pub(crate) async fn wait_until(&self, deadline: Instant) -> Result<T, WaiterError> {
        self.claim_wait_until(deadline)?.await
    }
}

#[test]
fn closed_sender_before_typed_wait_returns_transport_fault() {
    let actor = ActorHandle::test_dummy();
    let lifecycle = Arc::new(RuntimeLifecycle::new());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (dummy_sender, _) = crate::waiter::WaiterSender::new();
        let submission = OperationSubmission::<()>::new(1.into(), dummy_sender, true);
        let (sender, receiver) = oneshot::channel();
        drop(sender);
        let mut ticket = WaiterTicket::new(1.into(), receiver, actor, lifecycle);
        ticket.submission = Some(submission.state);
        assert_eq!(
            ticket
                .wait_until(Instant::now() + Duration::from_secs(1))
                .await,
            Err(WaiterError::TransportFault)
        );
    });
}

#[tokio::test]
async fn cancellation_inbox_is_bounded_independently_and_progresses_before_native_receipts() {
    use std::task::{Context, Waker};

    let (inbox_tx, mut inbox_rx) = tokio::sync::mpsc::unbounded_channel();
    let actor = ActorHandle {
        inbox_tx,
        ..ActorHandle::test_dummy()
    };
    // A full Begin queue must not starve cancellation. The test handle has one slot per pool.
    let _begin = actor.cmd_permits.try_acquire().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut first = Box::pin(actor.request_cancellation(1.into()));
    assert!(first.as_mut().poll(&mut cx).is_pending());
    drop(first);
    // The enqueued message, not its caller, must still hold the only control permit.
    let mut duplicate = Box::pin(actor.request_cancellation(1.into()));
    let mut other = Box::pin(actor.request_cancellation(2.into()));
    assert!(duplicate.as_mut().poll(&mut cx).is_pending());
    assert!(other.as_mut().poll(&mut cx).is_pending());
    assert_eq!(inbox_rx.len(), 1);
    drop(inbox_rx.try_recv().unwrap());

    // Poll in reverse order: a newer request must not steal the released slot.
    assert!(other.as_mut().poll(&mut cx).is_pending());
    assert!(duplicate.as_mut().poll(&mut cx).is_pending());
    assert_eq!(inbox_rx.len(), 1);
    let (native, receipt) = watch::channel(None);
    match inbox_rx.try_recv().unwrap() {
        InboxItem::RequestCancellation {
            command_id, reply, ..
        } => {
            assert_eq!(command_id, 1.into());
            assert!(reply.send(Ok(CancellationStart::Pending(receipt))).is_ok());
        }
        _ => panic!("expected duplicate cancellation"),
    }
    // No native receipt and no caller polling the reply yet. The actor can still take #2.
    assert!(other.as_mut().poll(&mut cx).is_pending());
    match inbox_rx.try_recv().unwrap() {
        InboxItem::RequestCancellation {
            command_id, reply, ..
        } => {
            assert_eq!(command_id, 2.into());
            assert!(
                reply
                    .send(Ok(CancellationStart::Answered(CancelOutcome::NotInFlight)))
                    .is_ok()
            );
        }
        _ => panic!("expected independent cancellation"),
    }
    assert!(matches!(
        other.await,
        Ok(CancellationStart::Answered(CancelOutcome::NotInFlight))
    ));
    assert!(matches!(duplicate.await, Ok(CancellationStart::Pending(_))));
    drop(native);
}

#[test]
fn actor_ask_failure_distinguishes_close_from_unexpected_loss() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        for closing in [false, true] {
            let (inbox_tx, inbox_rx) = tokio::sync::mpsc::unbounded_channel();
            let actor = ActorHandle {
                inbox_tx,
                ..ActorHandle::test_dummy()
            };
            let lifecycle = Arc::new(RuntimeLifecycle::new());
            let control = OperationControl {
                actor,
                lifecycle: Arc::clone(&lifecycle),
                submission: None,
            };
            let mut cancel = Box::pin(control.cancel(1.into()));
            assert!(
                poll_fn(|cx| Poll::Ready(cancel.as_mut().poll(cx)))
                    .await
                    .is_pending()
            );
            if closing {
                lifecycle.request_close();
            }
            drop(inbox_rx);
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), cancel)
                    .await
                    .unwrap(),
                Err(if closing {
                    WaiterError::Closed
                } else {
                    WaiterError::TransportFault
                })
            );
            assert_eq!(
                lifecycle.phase(),
                if closing {
                    RuntimePhase::Closed
                } else {
                    RuntimePhase::Faulted
                }
            );
        }
    });
}

fn pending_operation() -> (OperationSubmission, OperationHandoff<WaiterSuccess>) {
    let (tx, rx) = crate::waiter::WaiterSender::new();
    let submission = OperationSubmission::<()>::new(1.into(), tx, true);
    let mut waiter = WaiterTicket::new(
        submission.id,
        rx,
        ActorHandle::test_dummy(),
        Arc::new(RuntimeLifecycle::new()),
    );
    waiter.submission = Some(Arc::clone(&submission.state));
    let ticket = OperationTicket {
        waiter,
        decode: Box::new(Some),
    };
    (submission, ticket.into_handoff())
}

async fn expire_pending_claim(
    slot: &ResultSlot<WaiterSuccess>,
) -> impl Future<Output = WaiterOutcome> {
    let deadline = Instant::now() + Duration::from_millis(50);
    let mut wait = Box::pin(slot.claim_wait_until(deadline).unwrap());
    assert!(
        poll_fn(|cx| Poll::Ready(wait.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    // Keep the claim off the executor until the test has staged the competing wake.
    sleep_until(deadline).await;
    assert!(Instant::now() >= deadline);
    wait
}

#[tokio::test]
async fn expired_pending_claim_preserves_ready_result_across_normal_close() {
    for close in [false, true] {
        let (submission, operation) = pending_operation();
        let (_, control, slot) = operation.into_parts();
        let wait = expire_pending_claim(&slot).await;
        submission.resolve(Err(WaiterError::NotInitialized));
        if close {
            control.lifecycle.request_close();
        }
        assert_eq!(wait.await, Err(WaiterError::Timeout));
        assert!(slot.completion_probe().has_definitive_failure());
        assert_eq!(
            slot.wait(Duration::from_secs(1)).await,
            Err(WaiterError::NotInitialized)
        );
        assert_eq!(
            slot.wait(Duration::from_secs(1)).await,
            Err(WaiterError::OperationResultConsumed)
        );
    }
}

#[tokio::test]
async fn expired_pending_claim_preserves_cancellation_evidence() {
    let (_, operation) = pending_operation();
    let (id, control, slot) = operation.into_parts();
    let wait = expire_pending_claim(&slot).await;
    assert_eq!(control.cancel(id).await, Ok(CancelOutcome::Requested));
    assert_eq!(wait.await, Err(WaiterError::Timeout));
    assert_eq!(control.cancel(id).await, Ok(CancelOutcome::AlreadyTerminal));
    assert!(slot.completion_probe().has_definitive_failure());
    assert_eq!(
        slot.wait(Duration::from_secs(1)).await,
        Err(WaiterError::Cancelled)
    );
}

#[tokio::test]
async fn expired_pending_claim_rechecks_close_and_fault() {
    for phase in [RuntimePhase::Closed, RuntimePhase::Faulted] {
        let (submission, operation) = pending_operation();
        let (_, control, slot) = operation.into_parts();
        let wait = expire_pending_claim(&slot).await;
        let error = if phase == RuntimePhase::Closed {
            control.lifecycle.request_close();
            WaiterError::Closed
        } else {
            submission.resolve(Err(WaiterError::NotInitialized));
            control.lifecycle.fault();
            WaiterError::TransportFault
        };
        assert_eq!(wait.await, Err(error));
        assert_eq!(
            slot.wait(Duration::from_secs(1)).await,
            Err(WaiterError::OperationResultConsumed)
        );
    }
}

#[tokio::test]
async fn expired_pending_claim_keeps_success_on_either_side_of_close() {
    for sent_before_close in [true, false] {
        let (submission, operation) = pending_operation();
        let (_, control, slot) = operation.into_parts();
        let completion = crate::runtime::shared::CompletionObserver::default();
        submission.observe_completion(completion.clone());
        assert!(submission.try_claim());
        let wait = expire_pending_claim(&slot).await;
        let success = WaiterSuccess::Disconnected(7.into());
        completion.confirm_completed();
        if sent_before_close {
            submission.state.result_tx.send(Ok(success.clone()));
        }
        control.lifecycle.request_close();
        assert_eq!(wait.await, Err(WaiterError::Timeout));
        if !sent_before_close {
            submission.state.result_tx.send(Ok(success.clone()));
        }
        assert_eq!(slot.wait(Duration::from_secs(1)).await, Ok(success));
        assert_eq!(
            slot.wait(Duration::from_secs(1)).await,
            Err(WaiterError::OperationResultConsumed)
        );
    }
}

#[tokio::test]
async fn dropped_wait_on_immediate_retry_awaits_unwind_without_spurious_consumed() {
    let owner = Arc::new(crate::runtime::RuntimeOwner::new().unwrap());
    let (submission, operation) = pending_operation();
    let (_, _, slot) = operation.into_parts();
    let (entered_rx, release_tx) = slot.pause_wait_for_test(false);

    // Start wait_on and pause inside the private runtime worker while `ResultClaim` is held.
    let wait_slot = slot.clone();
    let wait_owner = Arc::clone(&owner);
    let first = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        wait_slot.wait_on(&wait_owner, deadline).await
    });
    entered_rx.await.unwrap();

    // Cancel the caller task (dropping DeliveryGuard -> transitions Claimed to Aborting).
    first.abort();
    let _ = first.await;

    // Start a retry immediately while the previous private task is still paused before unwinding,
    // then release the pause and settle the operation.
    let retry_slot = slot.clone();
    let retry_owner = Arc::clone(&owner);
    let retry = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        retry_slot.wait_on(&retry_owner, deadline).await
    });
    tokio::task::yield_now().await;
    let _ = release_tx.send(());
    submission
        .state
        .result_tx
        .send(Ok(WaiterSuccess::Disconnected(42.into())));

    assert_eq!(
        retry.await.unwrap().unwrap(),
        WaiterSuccess::Disconnected(42.into())
    );
    owner.close().await.unwrap();
}

#[tokio::test]
async fn stale_delivery_guard_drop_cannot_overwrite_newer_claim() {
    let owner = Arc::new(crate::runtime::RuntimeOwner::new().unwrap());
    let (_submission, operation) = pending_operation();
    let (_, _, slot) = operation.into_parts();

    // Claim A times out and restores the slot to Pending, leaving DeliveryGuard A alive with
    // `claim_id = 1` and a buffered `Err(WaiterError::Timeout)` in `delivery_rx_a`.
    let ClaimedWait::Scheduled {
        claim_id: claim_a,
        future: future_a,
        delivery_rx: delivery_rx_a,
    } = slot
        .claim_cancel_safe_wait_until(Instant::now() + Duration::from_millis(10))
        .unwrap()
    else {
        panic!("expected scheduled claim A");
    };
    let guard_a = DeliveryGuard {
        slot: slot.clone(),
        claim_id: claim_a,
        rx: Some(delivery_rx_a),
    };
    future_a.await;

    // Claim B now legitimately owns the slot (`claim_id = 2`).
    let ClaimedWait::Scheduled {
        claim_id: claim_b,
        future: _future_b,
        delivery_rx: _delivery_rx_b,
    } = slot
        .claim_cancel_safe_wait_until(Instant::now() + Duration::from_secs(5))
        .unwrap()
    else {
        panic!("expected scheduled claim B");
    };
    assert_ne!(claim_a, claim_b);

    // Dropping stale DeliveryGuard A must NOT overwrite Claim B into `Aborting`: a third
    // concurrent caller must fail fast with `OperationResultConsumed`.
    drop(guard_a);
    assert!(matches!(
        slot.claim_cancel_safe_wait_until(Instant::now() + Duration::from_secs(5)),
        Err(WaiterError::OperationResultConsumed)
    ));
    owner.close().await.unwrap();
}

#[tokio::test]
async fn decode_panic_does_not_wedge_slot_in_aborting() {
    let owner = Arc::new(crate::runtime::RuntimeOwner::new().unwrap());
    let (tx, rx) = crate::waiter::WaiterSender::new();
    let submission = OperationSubmission::<()>::new(1.into(), tx, true);
    let mut waiter = WaiterTicket::new(
        submission.id,
        rx,
        ActorHandle::test_dummy(),
        Arc::new(RuntimeLifecycle::new()),
    );
    waiter.submission = Some(Arc::clone(&submission.state));
    let ticket: OperationTicket<WaiterSuccess> = OperationTicket {
        waiter,
        decode: Box::new(|_| panic!("synthetic decode panic")),
    };
    let (_, _, slot) = ticket.into_handoff().into_parts();

    submission
        .state
        .result_tx
        .send(Ok(WaiterSuccess::Disconnected(1.into())));
    let first = slot
        .wait_on(&owner, Instant::now() + Duration::from_secs(5))
        .await;
    assert!(first.is_err());

    // Subsequent waits must fail immediately with OperationResultConsumed instead of hanging
    // forever on an orphaned `SlotState::Aborting`.
    let second = slot
        .wait_on(&owner, Instant::now() + Duration::from_secs(5))
        .await;
    assert!(
        matches!(second, Err(crate::BlengError::OperationResultConsumed)),
        "{second:?}"
    );
    owner.close().await.unwrap();
}
