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
                    future,
                    delivery_rx,
                } => {
                    future.await;
                    delivery_rx
                        .await
                        .unwrap_or(Err(WaiterError::TransportFault))
                }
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
                cmd_permits: Arc::new(tokio::sync::Semaphore::new(1)),
                ingress_permits: crate::runtime::IngressPermits::new(1, 1),
                shutdown_token: tokio_util::sync::CancellationToken::new(),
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
