//! Runtime owner, operation admission, and caller-side waiter tickets.

use std::{
    future::Future,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::{Arc, OnceLock, Weak},
    task::{Context, Poll},
};

use bleng_core::{BackendCapabilities, BleBackend, CommandId};
use tokio::{
    runtime::{Builder, Runtime},
    sync::{Semaphore, mpsc, watch},
    task::JoinHandle,
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

#[cfg(test)]
use bleng_core::BleEvent;

use crate::{
    cleanup::{CleanupError, ResourceSnapshot},
    lanes::ObservationHub,
    waiter::{WaiterError, WaiterSender},
};

use super::{
    AssemblyError, BackendPort, BlengActor, IngressPermits, RuntimeLifecycle, RuntimePhase,
    actor::{ActorHandle, TrySendBeginError},
    messages::{BeginItem, OperationSpec},
    operation::{OperationControl, OperationHandoff, OperationTicket, WaiterTicket},
    shared::{IdGenerator, OperationSubmission, StartFailureTarget},
};

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::EventReadError;

/// Single worker thread for one owner's serialized actor and short-lived wait state machines;
/// native backend assembly, dispatch, and cancellation run on `spawn_blocking`.
const OWNER_WORKER_THREADS: usize = 1;
/// Bounded caller submission command queue.
const COMMAND_CHANNEL_CAPACITY: usize = 64;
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

struct FaultOnTaskDrop<F: Future> {
    future: Option<Pin<Box<F>>>,
    lifecycle: Arc<RuntimeLifecycle>,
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
    }
}

struct ShutdownCoordinator {
    shutdown_token: CancellationToken,
    lifecycle: Arc<RuntimeLifecycle>,
    observations: Arc<ObservationHub>,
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

/// Owns the single Tokio runtime, actor, backend assembly slot, and observation hub.
pub(crate) struct RuntimeOwner {
    runtime: Option<Runtime>,
    actor: ActorHandle,
    command_ids: Arc<IdGenerator>,
    lifecycle: Arc<RuntimeLifecycle>,
    observations: Arc<ObservationHub>,
    capabilities: Arc<OnceLock<BackendCapabilities>>,
    #[cfg(test)]
    public_event_rx: tokio::sync::Mutex<mpsc::Receiver<BleEvent>>,
    shutdown_result_rx: watch::Receiver<Option<Result<(), CleanupError>>>,
    #[cfg(test)]
    coordinator_abort: tokio::task::AbortHandle,
}

impl RuntimeOwner {
    pub(crate) fn new() -> io::Result<Self> {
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

        #[cfg(test)]
        let (public_event_tx, public_event_rx) = mpsc::channel(512);

        let (shutdown_result_tx, shutdown_result_rx) = watch::channel(None);
        let lifecycle = Arc::new(RuntimeLifecycle::new());
        let command_ids = Arc::new(IdGenerator::default());
        let observations = Arc::new(ObservationHub::new());
        let capabilities = Arc::new(OnceLock::new());

        let actor_impl = BlengActor::new(
            Arc::clone(&observations),
            #[cfg(test)]
            Some(public_event_tx),
            inbox_tx.clone(),
            Arc::clone(&lifecycle),
            #[cfg(test)]
            Arc::clone(&command_ids),
        );

        let actor = ActorHandle {
            inbox_tx,
            cmd_permits,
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
        #[cfg(not(test))]
        drop(coordinator_task);

        Ok(Self {
            runtime: Some(runtime),
            actor,
            command_ids,
            lifecycle,
            observations,
            capabilities,
            #[cfg(test)]
            public_event_rx: tokio::sync::Mutex::new(public_event_rx),
            shutdown_result_rx,
            #[cfg(test)]
            coordinator_abort: coordinator_task.abort_handle(),
        })
    }

    pub(crate) fn observations(&self) -> &Arc<ObservationHub> {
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
        make_message: impl FnOnce(OperationSubmission<M::Resource>) -> M,
    ) -> Result<OperationHandoff<M::Output>, WaiterError> {
        self.submit_operation_with_start_target(None, make_message)
    }

    pub(crate) fn submit_operation_with_start_target<M: OperationSpec>(
        &self,
        attach_target: Option<&mut dyn FnMut(CommandId) -> Weak<dyn StartFailureTarget>>,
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
        match self.actor.try_send_begin(item) {
            Ok(()) => {}
            Err(TrySendBeginError::Full) => {
                self.lifecycle.require_open()?;
                return Err(WaiterError::SubmissionQueueFull);
            }
            Err(TrySendBeginError::Closed) => {
                self.lifecycle.require_open()?;
                self.lifecycle.fault();
                return Err(WaiterError::TransportFault);
            }
        }
        let waiter = WaiterTicket::new(
            id,
            receiver,
            self.actor.clone(),
            Arc::clone(&self.lifecycle),
        );
        Ok(OperationTicket::from_spec::<M>(waiter, submission, correlation).into_handoff())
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

    pub(crate) async fn run_task<T: Send + 'static>(
        self: &Arc<Self>,
        future: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, TaskFailure> {
        let owner = Arc::clone(self);
        let mut guarded = FaultOnTaskDrop {
            future: Some(Box::pin(future)),
            lifecycle: Arc::clone(&self.lifecycle),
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
