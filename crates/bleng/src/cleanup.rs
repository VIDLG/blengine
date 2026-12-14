//! Single-slot `BackendGate` admission and asynchronous disposal coordination.
//!
//! # Execution model
//!
//! 1. Reserve under the lock: claim the single assembly admission slot while open.
//! 2. Assemble outside the lock: construct `BackendGate` without holding state mutexes.
//! 3. Commit under the lock: install the live gate if still open, or transfer it directly to a
//!    background disposal worker when close/fault raced assembly.
//! 4. Dispose outside the lock: run `BackendGate::dispose` + drop on an independent OS thread so
//!    late cleanup never depends on a shut-down Tokio blocking pool.
//! 5. Complete from state: require cleanup started, admission released, and any committed gate's
//!    disposal settled. `watch` notifications only wake rechecks; state is authoritative.

use std::{
    collections::BTreeMap,
    mem::ManuallyDrop,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, PoisonError},
};

use bleng_core::{BackendError, BackendGate};
use tokio::sync::watch;

/// Native resource counters reported after backend retirement.
pub type ResourceSnapshot = BTreeMap<String, u64>;

/// Verifies a retirement receipt without consuming it. Only residual resources
/// are returned on failure, so callers can still report the full snapshot.
pub fn verify_resource_zero<'a>(
    counts: impl IntoIterator<Item = (&'a String, &'a u64)>,
) -> Result<(), Vec<(String, u64)>> {
    let remaining: Vec<_> = counts
        .into_iter()
        .filter(|(_, count)| **count != 0)
        .map(|(name, count)| (name.clone(), *count))
        .collect();
    if remaining.is_empty() {
        Ok(())
    } else {
        Err(remaining)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CleanupError {
    Backend(BackendError),
    WorkerStopped,
}

/// Failure to enter or commit the single backend assembly slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AssemblyAdmissionError {
    /// Another backend or assembly attempt already occupies the slot.
    SlotOccupied,
    /// Cleanup has started or the runtime no longer accepts assembly.
    Closed,
}

#[derive(Default)]
struct CleanupState {
    /// Dispatchable gate while open and before cleanup starts.
    gate: Option<Arc<BackendGate>>,
    /// Whether the single gate slot has been committed (live or raced by close).
    gate_committed: bool,
    /// Settled disposal result for the committed gate, if any.
    disposal_result: Option<Result<ResourceSnapshot, CleanupError>>,
    /// Monotonic flag set once cleanup starts.
    started: bool,
    /// Whether an active `AssemblyAdmission` guard holds the assembly barrier.
    admission_reserved: bool,
    /// Failed rollback or unwind during assembly before a gate could be committed.
    assembly_failure: Option<CleanupError>,
}

enum CommitOutcome {
    Accepted,
    DisposeImmediately(Arc<BackendGate>),
}

enum CleanupStartResult {
    AlreadyStarted,
    Started { gate: Option<Arc<BackendGate>> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CleanupSignal {
    Initialized,
    AdmissionReserved,
    AdmissionReleased,
    GateCommitted,
    CleanupStarted,
    DisposalCompleted,
}

impl CleanupState {
    fn reserve_admission(&mut self, runtime_open: bool) -> Result<(), AssemblyAdmissionError> {
        if self.started || !runtime_open {
            return Err(AssemblyAdmissionError::Closed);
        }
        if self.admission_reserved || self.gate_committed {
            return Err(AssemblyAdmissionError::SlotOccupied);
        }
        self.admission_reserved = true;
        Ok(())
    }

    fn commit_gate(&mut self, gate: Arc<BackendGate>, runtime_open: bool) -> CommitOutcome {
        assert!(
            self.admission_reserved && !self.gate_committed,
            "backend gate committed without active single-slot admission"
        );
        self.gate_committed = true;
        if !self.started && runtime_open {
            self.gate = Some(gate);
            CommitOutcome::Accepted
        } else {
            CommitOutcome::DisposeImmediately(gate)
        }
    }

    fn release_admission(&mut self) {
        self.admission_reserved = false;
    }

    fn gate_for_dispatch(&self) -> Option<Arc<BackendGate>> {
        if self.started {
            None
        } else {
            self.gate.as_ref().map(Arc::clone)
        }
    }

    fn start_cleanup(&mut self) -> CleanupStartResult {
        if self.started {
            return CleanupStartResult::AlreadyStarted;
        }
        self.started = true;
        CleanupStartResult::Started {
            gate: self.gate.take(),
        }
    }

    fn is_cleanup_complete(&self) -> bool {
        self.started
            && !self.admission_reserved
            && (!self.gate_committed || self.disposal_result.is_some())
    }

    fn record_disposal_result(&mut self, result: Result<ResourceSnapshot, CleanupError>) {
        self.disposal_result = Some(result);
    }

    fn resource_counts(&self) -> ResourceSnapshot {
        self.disposal_result
            .as_ref()
            .and_then(|result| result.as_ref().ok().cloned())
            .unwrap_or_default()
    }

    fn completed_result(&self) -> Result<(), CleanupError> {
        if let Some(Err(error)) = &self.disposal_result {
            return Err(error.clone());
        }
        if let Some(error) = &self.assembly_failure {
            return Err(error.clone());
        }
        Ok(())
    }
}

struct CleanupCoordinator {
    state: Mutex<CleanupState>,
    cleanup_signal_tx: watch::Sender<CleanupSignal>,
}

impl CleanupCoordinator {
    fn signal(&self, signal: CleanupSignal) {
        self.cleanup_signal_tx.send_replace(signal);
    }

    fn record_disposal_result(&self, result: Result<ResourceSnapshot, CleanupError>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.record_disposal_result(result);
        self.signal(CleanupSignal::DisposalCompleted);
    }

    fn record_assembly_failure(&self, error: CleanupError) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.assembly_failure.get_or_insert(error);
    }

    fn release_admission(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.release_admission();
        self.signal(CleanupSignal::AdmissionReleased);
    }

    fn commit_gate(
        self: &Arc<Self>,
        gate: Arc<BackendGate>,
        is_open: impl FnOnce() -> bool,
    ) -> Result<(), AssemblyAdmissionError> {
        let outcome = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let runtime_open = is_open();
            state.commit_gate(gate, runtime_open)
        };
        self.signal(CleanupSignal::GateCommitted);
        match outcome {
            CommitOutcome::Accepted => Ok(()),
            CommitOutcome::DisposeImmediately(gate) => {
                self.schedule_disposal(gate);
                Err(AssemblyAdmissionError::Closed)
            }
        }
    }

    fn into_disposal_worker(
        self: Arc<Self>,
        gate: Arc<BackendGate>,
    ) -> impl FnOnce() + Send + 'static {
        // If OS thread creation fails, dropping the closure must not run blocking native Drop on
        // the caller; only an executing worker unwraps this root.
        let gate = ManuallyDrop::new(gate);
        move || {
            let result = dispose_owned_gate(ManuallyDrop::into_inner(gate));
            self.record_disposal_result(result);
        }
    }

    fn schedule_disposal(self: &Arc<Self>, gate: Arc<BackendGate>) {
        let result = std::thread::Builder::new()
            .name("bleng-disposal".to_owned())
            .spawn(Arc::clone(self).into_disposal_worker(gate));
        if result.is_err() {
            self.record_disposal_result(Err(CleanupError::WorkerStopped));
        }
    }
}

pub(crate) fn backend_detail(error: &mut BackendError) -> &mut String {
    match error {
        BackendError::BackendAssembly { detail }
        | BackendError::BackendCleanup { detail, .. }
        | BackendError::ResourceBusy { detail }
        | BackendError::InvalidConfiguration { detail, .. }
        | BackendError::ContractViolation { detail } => detail,
    }
}

fn dispose_owned_gate(gate: Arc<BackendGate>) -> Result<ResourceSnapshot, CleanupError> {
    match catch_unwind(AssertUnwindSafe(|| {
        let result = gate.dispose();
        let mut counts = ResourceSnapshot::new();
        for (name, count) in gate.active_resource_counts() {
            // A repeated counter name must never let a later zero hide a leak.
            let reported = counts.entry(name).or_default();
            *reported = (*reported).max(count);
        }
        (result, counts)
    })) {
        Ok((result, counts)) => {
            if catch_unwind(AssertUnwindSafe(|| drop(gate))).is_err() {
                return Err(CleanupError::WorkerStopped);
            }
            let Err(mut error) = result else {
                return Ok(counts);
            };
            if let Err(remaining) = verify_resource_zero(&counts) {
                // Keep the original failure code and any platform status alongside the leak.
                backend_detail(&mut error).push_str(&format!(
                    ", native resources remained after disposal: {remaining:?}"
                ));
            }
            Err(CleanupError::Backend(error))
        }
        Err(_) => {
            let _ = catch_unwind(AssertUnwindSafe(|| drop(gate)));
            Err(CleanupError::WorkerStopped)
        }
    }
}

/// RAII guard acquired before backend construction and held until rollback or gate commit.
pub(crate) struct AssemblyAdmission {
    shared: Arc<CleanupCoordinator>,
}

impl AssemblyAdmission {
    pub(crate) fn record_failure(&self, error: CleanupError) {
        self.shared.record_assembly_failure(error);
    }

    pub(crate) fn commit(
        self,
        gate: Arc<BackendGate>,
        is_open: impl FnOnce() -> bool,
    ) -> Result<(), AssemblyAdmissionError> {
        self.shared.commit_gate(gate, is_open)
    }
}

impl Drop for AssemblyAdmission {
    fn drop(&mut self) {
        self.shared.release_admission();
    }
}

pub(crate) struct BackendCleanup {
    shared: Arc<CleanupCoordinator>,
}

impl BackendCleanup {
    pub(crate) fn new() -> Self {
        let (cleanup_signal_tx, _) = watch::channel(CleanupSignal::Initialized);
        Self {
            shared: Arc::new(CleanupCoordinator {
                state: Mutex::new(CleanupState::default()),
                cleanup_signal_tx,
            }),
        }
    }

    pub(crate) fn with_admission<T, E>(
        self: &Arc<Self>,
        is_open: impl FnOnce() -> bool,
        operation: impl FnOnce(AssemblyAdmission) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<AssemblyAdmissionError>,
    {
        let admission = self.begin_admission(is_open).map_err(E::from)?;
        operation(admission)
    }

    pub(crate) fn begin_admission(
        self: &Arc<Self>,
        is_open: impl FnOnce() -> bool,
    ) -> Result<AssemblyAdmission, AssemblyAdmissionError> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let runtime_open = is_open();
        state.reserve_admission(runtime_open)?;
        drop(state);
        self.shared.signal(CleanupSignal::AdmissionReserved);
        Ok(AssemblyAdmission {
            shared: Arc::clone(&self.shared),
        })
    }

    pub(crate) fn gate_for_dispatch(&self) -> Option<Arc<BackendGate>> {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.gate_for_dispatch()
    }

    pub(crate) fn resource_counts(&self) -> ResourceSnapshot {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.resource_counts()
    }

    pub(crate) fn start_cleanup(&self) {
        let start = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.start_cleanup()
        };
        if let CleanupStartResult::Started { gate } = start {
            self.shared.signal(CleanupSignal::CleanupStarted);
            if let Some(gate) = gate {
                self.shared.schedule_disposal(gate);
            }
        }
    }

    pub(crate) async fn wait_for_completion(&self) -> Result<(), CleanupError> {
        let mut cleanup_signal_rx = self.shared.cleanup_signal_tx.subscribe();
        loop {
            {
                let state = self
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if state.is_cleanup_complete() {
                    return state.completed_result();
                }
            }
            match cleanup_signal_rx.changed().await {
                Ok(()) => {
                    let signal = *cleanup_signal_rx.borrow_and_update();
                    tracing::trace!(
                        target: "bleng::cleanup",
                        ?signal,
                        "cleanup state changed"
                    );
                }
                Err(_) => return Err(CleanupError::WorkerStopped),
            }
        }
    }
}

impl Drop for BackendCleanup {
    fn drop(&mut self) {
        self.start_cleanup();
    }
}

#[cfg(test)]
#[path = "tests/cleanup_tests.rs"]
mod tests;
