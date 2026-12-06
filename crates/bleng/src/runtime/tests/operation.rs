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

impl<T> ResultSlot<T> {
    pub(super) async fn pause_wait(&self, after_result: bool) {
        let pause = {
            let mut pause = self.wait_pause.lock().unwrap();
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

#[test]
fn wait_until_timer_arm_delivers_settled_result_and_rechecks_completed_before_close() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        // Case 1: Operation completes + runtime closes after select! was entered, before timer fires.
        // Because `select! { biased; ... }` checks `timer` before `phase_rx`, polling once both
        // are ready enters the timer arm directly; recomputing `completed_before_close` fresh
        // returns Timeout instead of clobbering the settled operation with Closed.
        let actor = ActorHandle::test_dummy();
        let lifecycle = Arc::new(RuntimeLifecycle::new());
        let (waiter_tx, waiter_rx) = crate::waiter::WaiterSender::new();
        let submission = OperationSubmission::<()>::new(1.into(), waiter_tx, true);
        let completion = crate::runtime::shared::CompletionObserver::default();
        submission.observe_completion(completion.clone());
        let mut ticket = WaiterTicket::new(1.into(), waiter_rx, actor, Arc::clone(&lifecycle));
        ticket.submission = Some(Arc::clone(&submission.state));

        let deadline = Instant::now() + Duration::from_millis(15);
        let mut wait = Box::pin(ticket.wait_until(deadline));
        assert!(
            poll_fn(|cx| Poll::Ready(wait.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
        completion.confirm_completed();
        lifecycle.request_close();
        assert_eq!(wait.await, Err(WaiterError::Timeout));

        // Case 2: Settled result is placed in result_rx as the timer expires; wait_until
        // must deliver the settled result rather than discarding it as Timeout.
        let actor = ActorHandle::test_dummy();
        let lifecycle = Arc::new(RuntimeLifecycle::new());
        let (waiter_tx, waiter_rx) = crate::waiter::WaiterSender::new();
        let submission = OperationSubmission::<()>::new(2.into(), waiter_tx.clone(), true);
        let mut ticket = WaiterTicket::new(2.into(), waiter_rx, actor, Arc::clone(&lifecycle));
        ticket.submission = Some(Arc::clone(&submission.state));

        let deadline = Instant::now() + Duration::from_millis(15);
        let mut wait = Box::pin(ticket.wait_until(deadline));
        assert!(
            poll_fn(|cx| Poll::Ready(wait.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
        waiter_tx.send(Ok(crate::waiter::WaiterSuccess::Disconnected(7.into())));
        assert_eq!(
            wait.await,
            Ok(crate::waiter::WaiterSuccess::Disconnected(7.into()))
        );
    });
}
