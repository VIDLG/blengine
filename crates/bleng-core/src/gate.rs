use std::sync::{Arc, Condvar, Mutex, RwLock};

use crate::{
    BackendCapabilities, BackendError, BackendEventIngressHandle, BleBackend, BleCommand,
    BleEventSink, CancelOperationRequest, CancelOutcome, CommandDispatchError, CommandId,
    ingress::EventIngressState,
};

pub struct BackendGate {
    backend: RwLock<Option<Arc<dyn BleBackend>>>,
    capabilities: BackendCapabilities,
    ingress: Arc<EventIngressState>,
    lifecycle: (Mutex<LifecycleState>, Condvar),
}

#[derive(Clone)]
enum LifecycleState {
    Open,
    Closing,
    Closed {
        error: Option<BackendError>,
        counts: Vec<(String, u64)>,
    },
}

fn dispose_and_count(backend: &dyn BleBackend) -> (Result<(), BackendError>, Vec<(String, u64)>) {
    let result = backend.dispose();
    // A failed disposal can still release some resources. Always sample after it returns.
    (result, backend.active_resource_counts())
}

fn dispose_after_assembly_failure(
    backend: &dyn BleBackend,
    stage: &'static str,
    primary: BackendError,
) -> BackendError {
    let (disposed, mut remaining) = dispose_and_count(backend);
    remaining.retain(|(_, count)| *count != 0);
    if disposed.is_ok() && remaining.is_empty() {
        return primary;
    }
    let mut detail = format!("assembly rollback at {stage} failed after `{primary}`");
    if let Err(error) = &disposed {
        detail.push_str(&format!(": `{error}`"));
    }
    if !remaining.is_empty() {
        detail.push_str(&format!(
            ", native resources remained after disposal: {remaining:?}"
        ));
    }
    let platform_details = match disposed {
        Err(BackendError::BackendCleanup {
            platform_details: Some(details),
            ..
        }) => Some(details),
        _ => match primary {
            BackendError::BackendCleanup {
                platform_details, ..
            } => platform_details,
            _ => None,
        },
    };
    tracing::error!(
        target: "bleng_core::lifecycle",
        diagnostic = "assembly_rollback_failed",
        stage,
        error_class = "backend_cleanup",
        "backend cleanup failed while rolling back BackendGate assembly"
    );
    BackendError::BackendCleanup {
        detail,
        platform_details,
    }
}

impl BackendGate {
    /// Holds the command-gate read guard through the backend call so dispose's
    /// write guard cannot remove or dispose the backend during dispatch.
    fn with_backend<T>(
        &self,
        dispatch: impl FnOnce(&dyn BleBackend) -> Result<T, CommandDispatchError>,
    ) -> Result<T, CommandDispatchError> {
        let backend = self.backend.read().map_err(|_error| {
            tracing::error!(
                target: "bleng_core::lifecycle",
                diagnostic = "command_gate_poisoned",
                error_class = "mutex_poisoned",
                "failed to acquire BackendGate command gate"
            );
            CommandDispatchError::BackendUnavailable {
                detail: "command gate is poisoned".to_owned(),
                platform_details: None,
            }
        })?;
        let backend = backend.as_deref().ok_or(CommandDispatchError::Closed)?;
        dispatch(backend)
    }

    pub fn new(
        backend: Arc<dyn BleBackend>,
        downstream: Arc<dyn BleEventSink>,
    ) -> Result<Arc<Self>, BackendError> {
        let capabilities = match backend
            .capabilities()
            .and_then(BackendCapabilities::validated)
        {
            Ok(capabilities) => capabilities,
            Err(error) => {
                return Err(dispose_after_assembly_failure(
                    backend.as_ref(),
                    "capabilities",
                    error,
                ));
            }
        };

        let ingress = Arc::new(EventIngressState::new(downstream));
        let ingress_handle = Arc::new(BackendEventIngressHandle::new(Arc::downgrade(&ingress)));

        // Move the sole long-lived handle root into the backend. BackendGate retains
        // only the separate ingress state; callback work may clone temporarily.
        if let Err(error) = backend.bind_event_ingress(ingress_handle) {
            ingress.close();
            return Err(dispose_after_assembly_failure(
                backend.as_ref(),
                "bind_event_ingress",
                error,
            ));
        }
        if let Err(detail) = ingress.activate() {
            ingress.close();
            return Err(dispose_after_assembly_failure(
                backend.as_ref(),
                "activate_ingress",
                BackendError::ContractViolation {
                    detail: detail.to_owned(),
                },
            ));
        }

        Ok(Arc::new(Self {
            backend: RwLock::new(Some(backend)),
            capabilities,
            ingress,
            lifecycle: (Mutex::new(LifecycleState::Open), Condvar::new()),
        }))
    }

    pub fn capabilities(&self) -> BackendCapabilities {
        self.capabilities
    }

    /// Validates and dispatches one fire-and-forget BLE command to the bound backend.
    pub fn dispatch(&self, command: impl Into<BleCommand>) -> Result<(), CommandDispatchError> {
        let command = command.into().validated()?;
        self.with_backend(|backend| backend.dispatch(command))
    }

    pub fn cancel_operation(
        &self,
        target_command_id: CommandId,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        match self.with_backend(|backend| {
            backend.cancel_operation(CancelOperationRequest { target_command_id })
        }) {
            Err(CommandDispatchError::Closed) => Ok(CancelOutcome::OwnerUnavailable),
            result => result,
        }
    }

    /// Reads the backend's live resource counters while open, waits for disposal if closing, or
    /// returns the cached post-disposal counters once closed.
    pub fn active_resource_counts(&self) -> Vec<(String, u64)> {
        let mut lifecycle = self
            .lifecycle
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            match &*lifecycle {
                LifecycleState::Open => {
                    // Lock order is strictly `lifecycle -> backend`: `dispose` drops `lifecycle`
                    // before taking `backend.write()`, and `with_backend` never locks `lifecycle`.
                    // Because `lifecycle` is `Open`, `dispose` cannot have taken the backend yet.
                    let backend = self
                        .backend
                        .read()
                        .unwrap_or_else(|error| error.into_inner());
                    drop(lifecycle);
                    return backend
                        .as_deref()
                        .map_or_else(Vec::new, BleBackend::active_resource_counts);
                }
                LifecycleState::Closing => {
                    lifecycle = self
                        .lifecycle
                        .1
                        .wait(lifecycle)
                        .unwrap_or_else(|error| error.into_inner());
                }
                LifecycleState::Closed { counts, .. } => return counts.clone(),
            }
        }
    }

    /// Stops dispatch, drains admitted sink calls, and performs backend cleanup once.
    /// Concurrent callers wait for the same cached result, including cleanup errors.
    pub fn dispose(&self) -> Result<(), BackendError> {
        let mut lifecycle = self
            .lifecycle
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            match &*lifecycle {
                LifecycleState::Open => {
                    *lifecycle = LifecycleState::Closing;
                    break;
                }
                LifecycleState::Closing => {
                    lifecycle = self
                        .lifecycle
                        .1
                        .wait(lifecycle)
                        .unwrap_or_else(|error| error.into_inner());
                }
                LifecycleState::Closed { error, .. } => return error.clone().map_or(Ok(()), Err),
            }
        }
        drop(lifecycle);

        // Armed before taking `backend` so even on unwind `backend` is dropped BEFORE this guard
        // transitions `lifecycle` to `Closed` and wakes concurrent `dispose()` callers.
        let lifecycle = &self.lifecycle;
        let panic_guard = scopeguard::guard((), |()| {
            let mut guard = lifecycle
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if matches!(*guard, LifecycleState::Closing) {
                *guard = LifecycleState::Closed {
                    error: Some(BackendError::BackendCleanup {
                        detail: "backend dispose panicked".to_owned(),
                        platform_details: None,
                    }),
                    counts: Vec::new(),
                };
                lifecycle.1.notify_all();
            }
        });

        let backend = {
            let mut backend_slot = match self.backend.write() {
                Ok(backend_slot) => backend_slot,
                Err(error) => {
                    tracing::error!(
                        target: "bleng_core::lifecycle",
                        diagnostic = "command_gate_poisoned",
                        operation = "dispose",
                        error_class = "mutex_poisoned",
                        "recovered poisoned BackendGate command gate"
                    );
                    error.into_inner()
                }
            };
            backend_slot
                .take()
                .expect("open lifecycle must own the backend")
        };

        self.ingress.close();
        let (backend_result, counts) = dispose_and_count(backend.as_ref());
        if let Err(_error) = &backend_result {
            tracing::error!(
                target: "bleng_core::lifecycle",
                diagnostic = "backend_dispose_failed",
                error_class = "backend_cleanup",
                "backend cleanup failed during BackendGate dispose"
            );
        }
        drop(backend);
        scopeguard::ScopeGuard::into_inner(panic_guard);

        let mut lifecycle = self
            .lifecycle
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *lifecycle = LifecycleState::Closed {
            error: backend_result.clone().err(),
            counts,
        };
        self.lifecycle.1.notify_all();
        backend_result
    }
}

impl Drop for BackendGate {
    fn drop(&mut self) {
        let _ = self.dispose();
    }
}

#[cfg(test)]
#[path = "tests/gate_tests.rs"]
mod tests;
