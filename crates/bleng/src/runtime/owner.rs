//! Runtime owner, operation admission, and caller-side waiter tickets.

use std::{
    future::Future,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};

use bleng_core::{BackendCapabilities, BleBackend, CommandId};
use tokio::{
    runtime::{Builder, Runtime},
    sync::{Semaphore, mpsc, watch},
    task::JoinHandle,
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use crate::{
    cleanup::{CleanupError, ResourceSnapshot},
    lanes::ObservationRouter,
    waiter::{WaiterError, WaiterSender},
};

use super::{
    AssemblyError, BackendPort, BlengActor, IngressPermits, RuntimeLifecycle, RuntimePhase,
    actor::{ActorHandle, TrySendBeginError},
    messages::{BeginItem, OperationSpec},
    operation::{OperationControl, OperationHandoff, OperationTicket, WaiterTicket},
    shared::{AttachStart, IdGenerator, OperationSubmission},
};

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;

/// Single worker thread for one owner's serialized actor and short-lived wait state machines;
/// native backend assembly, dispatch, and cancellation run on `spawn_blocking`.
const OWNER_WORKER_THREADS: usize = 1;
/// Bounded caller submission command queue.
const COMMAND_CHANNEL_CAPACITY: usize = 64;
/// Cancellation must progress even when parked submissions occupy every command slot.
const CANCELLATION_CHANNEL_CAPACITY: usize = 64;
/// Bounded backend callback ingress for control events (terminals, state, results).
const CONTROL_INGRESS_CAPACITY: usize = 512;
/// Bounded backend callback ingress for expendable data (advertisements, notification values).
const DATA_INGRESS_CAPACITY: usize = 1024;

/// Private task failure is distinct from the result returned by a BLE operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskFailure {
    Panicked,
    Cancelled,
    WorkerStopped,
}

const TASK_RUNNING: u8 = 0;
const TASK_FINISHED: u8 = 1;
const TASK_ABORTED: u8 = 2;

/// Tracks private-runtime tasks aborted by a dropped caller future until their destructors
/// (such as `PullGuard`) finish unwinding on `bleng-owner`.
pub(crate) struct AbortedTasks {
    pending: AtomicUsize,
    drained: watch::Sender<u64>,
}

impl AbortedTasks {
    fn new() -> Self {
        let (drained, _) = watch::channel(0);
        Self {
            pending: AtomicUsize::new(0),
            drained,
        }
    }

    fn mark_aborted(&self, state: &AtomicU8) {
        self.pending.fetch_add(1, Ordering::AcqRel);
        if state
            .compare_exchange(
                TASK_RUNNING,
                TASK_ABORTED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            self.finish_aborted();
        }
    }

    fn mark_finished(&self, state: &AtomicU8) {
        if state.swap(TASK_FINISHED, Ordering::AcqRel) == TASK_ABORTED {
            self.finish_aborted();
        }
    }

    fn finish_aborted(&self) {
        self.pending.fetch_sub(1, Ordering::AcqRel);
        self.drained.send_modify(|seq| *seq = seq.wrapping_add(1));
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire) > 0
    }

    pub(crate) async fn wait_drained(&self) {
        if !self.has_pending() {
            return;
        }
        let mut rx = self.drained.subscribe();
        while self.has_pending() {
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

struct RunTaskAbortGuard {
    aborted_tasks: Arc<AbortedTasks>,
    state: Arc<AtomicU8>,
    armed: bool,
}

impl Drop for RunTaskAbortGuard {
    fn drop(&mut self) {
        if self.armed {
            self.aborted_tasks.mark_aborted(&self.state);
        }
    }
}

struct FaultOnTaskDrop<F: Future> {
    future: Option<Pin<Box<F>>>,
    lifecycle: Arc<RuntimeLifecycle>,
    aborted_tasks: Arc<AbortedTasks>,
    task_state: Arc<AtomicU8>,
}

impl<F: Future> FaultOnTaskDrop<F> {
    fn poll_catching_panic(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Result<F::Output, TaskFailure>> {
        match catch_unwind(AssertUnwindSafe(|| {
            self.future.as_mut().expect("task future").as_mut().poll(cx)
        })) {
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(_) => Poll::Ready(Err(TaskFailure::Panicked)),
        }
    }

    fn drop_future_catching_panic(&mut self) -> Result<(), TaskFailure> {
        if catch_unwind(AssertUnwindSafe(|| drop(self.future.take()))).is_err() {
            self.lifecycle.fault();
            return Err(TaskFailure::Panicked);
        }
        Ok(())
    }
}

impl<F: Future> Drop for FaultOnTaskDrop<F> {
    fn drop(&mut self) {
        let _ = self.drop_future_catching_panic();
        self.aborted_tasks.mark_finished(&self.task_state);
    }
}

struct ShutdownCoordinator {
    shutdown_token: CancellationToken,
    lifecycle: Arc<RuntimeLifecycle>,
    observations: Arc<ObservationRouter>,
    finished: bool,
}

impl ShutdownCoordinator {
    async fn coordinate_shutdown(
        self,
        mut actor_task: JoinHandle<()>,
        sender: watch::Sender<Option<Result<(), CleanupError>>>,
    ) {
        let mut phase_rx = self.lifecycle.subscribe_phase();
        let actor_join_outcome = tokio::select! {
            outcome = &mut actor_task => outcome,
            _ = async {
                let _ = phase_rx.wait_for(|phase| *phase != RuntimePhase::Open).await;
            } => {
                self.observations.revoke();
                self.lifecycle.start_cleanup();
                self.shutdown_token.cancel();
                actor_task.await
            }
        };
        let actor_stopped = actor_join_outcome.is_ok();
        if !actor_stopped {
            self.lifecycle.fault();
        }
        self.observations.revoke();
        self.lifecycle.start_cleanup();
        let cleanup_outcome = self.lifecycle.wait_for_cleanup().await;
        if !actor_stopped {
            self.finish(Err(CleanupError::WorkerStopped), sender);
            return;
        }
        self.finish(cleanup_outcome, sender);
    }

    fn finish(
        mut self,
        shutdown_outcome: Result<(), CleanupError>,
        sender: watch::Sender<Option<Result<(), CleanupError>>>,
    ) {
        self.finished = true;
        sender.send_replace(Some(shutdown_outcome));
    }
}

impl Drop for ShutdownCoordinator {
    fn drop(&mut self) {
        if !self.finished {
            self.lifecycle.fault();
            self.observations.revoke();
            self.lifecycle.start_cleanup();
            self.shutdown_token.cancel();
        }
    }
}

/// Owns the single Tokio runtime, actor, backend assembly slot, and observation router.
pub(crate) struct RuntimeOwner {
    runtime: Option<Runtime>,
    actor: ActorHandle,
    command_ids: Arc<IdGenerator>,
    lifecycle: Arc<RuntimeLifecycle>,
    observations: Arc<ObservationRouter>,
    capabilities: Arc<OnceLock<BackendCapabilities>>,
    aborted_tasks: Arc<AbortedTasks>,
    shutdown_result_rx: watch::Receiver<Option<Result<(), CleanupError>>>,
}

impl RuntimeOwner {
    pub(crate) fn new() -> io::Result<Self> {
        Self::with_resource_ids(Arc::default())
    }

    pub(crate) fn with_resource_ids(resource_ids: Arc<IdGenerator>) -> io::Result<Self> {
        Self::build_owner(resource_ids).map(|(owner, _)| owner)
    }

    fn build_owner(resource_ids: Arc<IdGenerator>) -> io::Result<(Self, tokio::task::AbortHandle)> {
        // One owner needs very little scheduling: a single actor, short-lived waits and the blocking
        // pool for backend dispatch. Default worker count (one per CPU) multiplied by every owner and
        // every host runtime (Tauri, RN) is pure overhead, so one named worker is enough.
        let runtime = Builder::new_multi_thread()
            .worker_threads(OWNER_WORKER_THREADS)
            .thread_name("bleng-owner")
            .enable_time()
            .build()?;
        let (inbox_tx, inbox_rx) = mpsc::unbounded_channel();
        let cmd_permits = Arc::new(Semaphore::new(COMMAND_CHANNEL_CAPACITY));
        let ingress_permits = IngressPermits::new(CONTROL_INGRESS_CAPACITY, DATA_INGRESS_CAPACITY);
        let shutdown_token = CancellationToken::new();

        let (shutdown_result_tx, shutdown_result_rx) = watch::channel(None);
        let lifecycle = Arc::new(RuntimeLifecycle::new());
        let command_ids = Arc::new(IdGenerator::default());
        let observations = Arc::new(ObservationRouter::new());
        let capabilities = Arc::new(OnceLock::new());

        let actor_impl = BlengActor::new(
            Arc::clone(&observations),
            inbox_tx.clone(),
            Arc::clone(&lifecycle),
            resource_ids,
        );

        let actor = ActorHandle {
            inbox_tx,
            cmd_permits,
            cancel_permits: Arc::new(Semaphore::new(CANCELLATION_CHANNEL_CAPACITY)),
            ingress_permits,
            shutdown_token: shutdown_token.clone(),
        };

        let actor_task = runtime
            .handle()
            .spawn(actor_impl.run(inbox_rx, shutdown_token.clone()));

        let guard = ShutdownCoordinator {
            shutdown_token,
            lifecycle: Arc::clone(&lifecycle),
            observations: Arc::clone(&observations),
            finished: false,
        };
        let coordinator_task = runtime
            .handle()
            .spawn(guard.coordinate_shutdown(actor_task, shutdown_result_tx));
        let coordinator_abort = coordinator_task.abort_handle();

        Ok((
            Self {
                runtime: Some(runtime),
                actor,
                command_ids,
                lifecycle,
                observations,
                capabilities,
                aborted_tasks: Arc::new(AbortedTasks::new()),
                shutdown_result_rx,
            },
            coordinator_abort,
        ))
    }

    pub(crate) fn observations(&self) -> &Arc<ObservationRouter> {
        &self.observations
    }

    pub(crate) fn capabilities(&self) -> Option<BackendCapabilities> {
        self.capabilities.get().cloned()
    }

    pub(crate) fn resource_counts(&self) -> ResourceSnapshot {
        self.lifecycle.resource_counts()
    }

    pub(crate) fn request_close(&self) {
        self.observations.revoke();
        self.lifecycle.request_close();
    }

    pub(crate) async fn close(&self) -> Result<(), CleanupError> {
        let mut shutdown_result_rx = self.shutdown_result_rx.clone();
        self.request_close();
        let outcome = shutdown_result_rx
            .wait_for(Option::is_some)
            .await
            .map_err(|_| CleanupError::WorkerStopped)?;
        outcome.clone().unwrap_or(Err(CleanupError::WorkerStopped))
    }

    pub(crate) fn submit_operation<M: OperationSpec>(
        &self,
        attach_target: Option<AttachStart<'_>>,
        make_message: impl FnOnce(OperationSubmission<M::Resource>) -> M,
    ) -> Result<OperationHandoff<M::Output>, WaiterError> {
        self.lifecycle.require_submission_ready()?;
        let id = self.command_ids.allocate()?.into();
        let (sender, receiver) = WaiterSender::new();
        let cancellable = M::is_cancellable();
        let submission = OperationSubmission::new(id, sender, cancellable);
        if let Some(attach) = attach_target {
            submission.attach_start_target(attach(id));
        }
        let message = make_message(submission.clone());
        let correlation = message.correlation();
        let scope = message.admission_scope();
        let cancel_submission = submission.clone();
        let item = BeginItem {
            command_id: id,
            scope,
            cancellable,
            cancel: Box::new(move || cancel_submission.state.try_cancel_before_claim()),
            run: Box::new(move |actor| message.handle_begin(actor)),
        };
        let withdrawal = match self.actor.submit_begin(item) {
            Ok(withdrawal) => withdrawal,
            Err(TrySendBeginError::Full) => {
                self.lifecycle.require_open()?;
                return Err(WaiterError::SubmissionQueueFull);
            }
            Err(TrySendBeginError::Closed) => {
                self.lifecycle.require_open()?;
                self.lifecycle.fault();
                return Err(WaiterError::TransportFault);
            }
        };
        let waiter = WaiterTicket::new(
            id,
            receiver,
            self.actor.clone(),
            Arc::clone(&self.lifecycle),
        );
        let ticket = OperationTicket::from_spec::<M>(waiter, submission, correlation);
        Ok(ticket.into_submission(withdrawal))
    }

    pub(crate) async fn cancel_operation(
        &self,
        command_id: CommandId,
    ) -> Result<bleng_core::CancelOutcome, WaiterError> {
        OperationControl {
            actor: self.actor.clone(),
            lifecycle: Arc::clone(&self.lifecycle),
            submission: None,
        }
        .cancel(command_id)
        .await
    }

    fn backend_port(&self) -> Arc<BackendPort> {
        Arc::new(BackendPort::new(
            self.actor.inbox_tx.clone(),
            self.actor.ingress_permits.clone(),
            Arc::clone(&self.lifecycle),
            Arc::clone(&self.observations),
            Arc::clone(&self.capabilities),
        ))
    }

    pub(crate) async fn assemble_backend(
        &self,
        backend: Arc<dyn BleBackend>,
    ) -> Result<(), AssemblyError> {
        let port = self.backend_port();
        let handle = self.runtime.as_ref().expect("runtime is open").handle();
        match handle
            .spawn_blocking(move || port.assemble_backend(backend))
            .await
        {
            Ok(result) => result,
            Err(_) => {
                self.lifecycle.fault();
                Err(AssemblyError::WorkerStopped)
            }
        }
    }

    pub(crate) fn aborted_tasks(&self) -> Arc<AbortedTasks> {
        Arc::clone(&self.aborted_tasks)
    }

    pub(crate) async fn run_task<T: Send + 'static>(
        self: &Arc<Self>,
        future: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, TaskFailure> {
        let owner = Arc::clone(self);
        let task_state = Arc::new(AtomicU8::new(TASK_RUNNING));
        let mut abort_guard = RunTaskAbortGuard {
            aborted_tasks: Arc::clone(&self.aborted_tasks),
            state: Arc::clone(&task_state),
            armed: true,
        };
        let mut guarded = FaultOnTaskDrop {
            future: Some(Box::pin(future)),
            lifecycle: Arc::clone(&self.lifecycle),
            aborted_tasks: Arc::clone(&self.aborted_tasks),
            task_state,
        };
        let join_outcome = AbortOnDropHandle::new(owner.handle().spawn(async move {
            let task_outcome = std::future::poll_fn(|cx| guarded.poll_catching_panic(cx)).await;
            if task_outcome.is_err() {
                guarded.lifecycle.fault();
            }
            guarded.drop_future_catching_panic()?;
            task_outcome
        }))
        .await;
        abort_guard.armed = false;
        drop(owner);
        match join_outcome {
            Ok(task_outcome) => task_outcome,
            Err(error) => {
                self.lifecycle.fault();
                Err(if error.is_panic() {
                    TaskFailure::Panicked
                } else if error.is_cancelled() {
                    TaskFailure::Cancelled
                } else {
                    TaskFailure::WorkerStopped
                })
            }
        }
    }

    pub(crate) fn handle(&self) -> tokio::runtime::Handle {
        self.runtime
            .as_ref()
            .expect("runtime is open")
            .handle()
            .clone()
    }
}

impl Drop for RuntimeOwner {
    fn drop(&mut self) {
        self.request_close();
        self.actor.shutdown_token.cancel();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
