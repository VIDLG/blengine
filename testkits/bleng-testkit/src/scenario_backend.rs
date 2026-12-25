use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use bleng_core::{
    BackendCapabilities, BackendError, BackendEventIngressHandle, BleBackend, BleCommand, BleEvent,
    CancelOperationRequest, CancelOutcome, CommandDispatchError, EventIngressStatus, Platform,
};

use crate::{
    BackendContractViolation, CompletionExpectation, EventScenario, RecordedCommand,
    runner::ScenarioRunner,
};

struct ScenarioBackendState {
    capabilities: BackendCapabilities,
    ingress: Mutex<Option<Arc<BackendEventIngressHandle>>>,
    runner: ScenarioRunner,
    cancellation_policy: CancellationPolicy,
    disposed: AtomicBool,
    dispose_count: AtomicUsize,
}

pub struct ScenarioBackend {
    state: Arc<ScenarioBackendState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancellationPolicy {
    Reject,
    Accept,
}

#[derive(Clone)]
pub struct ScenarioBackendHandle {
    state: Arc<ScenarioBackendState>,
}

impl ScenarioBackend {
    pub fn scripted(
        scenarios: impl IntoIterator<Item = EventScenario>,
    ) -> (Self, ScenarioBackendHandle) {
        Self::scripted_with_cancellation(scenarios, CancellationPolicy::Reject)
    }

    pub fn scripted_with_cancellation(
        scenarios: impl IntoIterator<Item = EventScenario>,
        cancellation_policy: CancellationPolicy,
    ) -> (Self, ScenarioBackendHandle) {
        Self::scripted_with_capabilities_and_cancellation(
            BackendCapabilities::new(Platform::Test),
            scenarios,
            cancellation_policy,
        )
    }

    pub fn scripted_with_capabilities(
        capabilities: BackendCapabilities,
        scenarios: impl IntoIterator<Item = EventScenario>,
    ) -> (Self, ScenarioBackendHandle) {
        Self::scripted_with_capabilities_and_cancellation(
            capabilities,
            scenarios,
            CancellationPolicy::Reject,
        )
    }

    pub fn scripted_with_capabilities_and_cancellation(
        capabilities: BackendCapabilities,
        scenarios: impl IntoIterator<Item = EventScenario>,
        cancellation_policy: CancellationPolicy,
    ) -> (Self, ScenarioBackendHandle) {
        let state = Arc::new(ScenarioBackendState {
            capabilities,
            ingress: Mutex::new(None),
            runner: ScenarioRunner::new(scenarios),
            cancellation_policy,
            disposed: AtomicBool::new(false),
            dispose_count: AtomicUsize::new(0),
        });
        (
            Self {
                state: Arc::clone(&state),
            },
            ScenarioBackendHandle { state },
        )
    }

    fn dispatch_recorded(&self, command: RecordedCommand) -> Result<(), CommandDispatchError> {
        self.state.runner.dispatch(
            command,
            self.state.disposed.load(Ordering::Acquire),
            |event| {
                let ingress = self.state.ingress.lock().unwrap().clone().ok_or_else(|| {
                    CommandDispatchError::InvalidState {
                        detail: "event ingress is not bound".to_owned(),
                    }
                })?;
                Ok(ingress.push(event))
            },
        )
    }
}

impl BleBackend for ScenarioBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        Ok(self.state.capabilities)
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        let mut current = self.state.ingress.lock().unwrap();
        if self.state.disposed.load(Ordering::Acquire) {
            return Err(BackendError::BackendAssembly {
                detail: "event ingress cannot be bound after disposal".to_owned(),
            });
        }
        if current.is_some() {
            return Err(BackendError::BackendAssembly {
                detail: "event ingress is already bound".to_owned(),
            });
        }
        *current = Some(ingress);
        Ok(())
    }

    fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
        self.dispatch_recorded(command)
    }

    fn cancel_operation(
        &self,
        _request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        if self.state.disposed.load(Ordering::Acquire) {
            return Err(CommandDispatchError::Closed);
        }
        match self.state.cancellation_policy {
            CancellationPolicy::Accept => Ok(CancelOutcome::Requested),
            CancellationPolicy::Reject => Ok(CancelOutcome::NotCancellable),
        }
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.state.ingress.lock().unwrap().take();
        if !self.state.disposed.swap(true, Ordering::AcqRel) {
            self.state.dispose_count.fetch_add(1, Ordering::AcqRel);
        }
        Ok(())
    }
}

impl ScenarioBackendHandle {
    pub fn advance(&self) -> Option<EventIngressStatus> {
        self.state.runner.advance(|event| {
            self.state
                .ingress
                .lock()
                .unwrap()
                .clone()
                .map_or(EventIngressStatus::Closed, |ingress| ingress.push(event))
        })
    }

    pub fn advance_all(&self) -> Vec<EventIngressStatus> {
        std::iter::from_fn(|| self.advance()).collect()
    }

    pub fn pending_event_count(&self) -> usize {
        self.state.runner.pending_event_count()
    }

    pub fn emit(&self, event: BleEvent) -> EventIngressStatus {
        self.state.runner.emit(event, |event| {
            self.state
                .ingress
                .lock()
                .unwrap()
                .clone()
                .map_or(EventIngressStatus::Closed, |ingress| ingress.push(event))
        })
    }

    /// Captures a temporary callback reference. Tests must call this before
    /// dispose when they need to model queued native work completing late.
    pub fn ingress_for_callback(&self) -> Option<Arc<BackendEventIngressHandle>> {
        self.state.ingress.lock().unwrap().clone()
    }

    pub fn push_statuses(&self) -> Vec<EventIngressStatus> {
        self.state.runner.push_statuses()
    }

    pub fn commands(&self) -> Vec<RecordedCommand> {
        self.state.runner.commands()
    }

    pub fn dispose_count(&self) -> usize {
        self.state.dispose_count.load(Ordering::Acquire)
    }

    pub fn finish_completion(
        &self,
        command_id: bleng_core::CommandId,
        expected: CompletionExpectation,
    ) {
        self.state.runner.finish_completion(command_id, expected);
    }

    pub fn terminal_attempted(&self, command_id: bleng_core::CommandId) -> bool {
        self.state.runner.terminal_attempted(command_id)
    }

    pub fn contract_violations(&self) -> Vec<BackendContractViolation> {
        self.state.runner.contract_violations()
    }
}
