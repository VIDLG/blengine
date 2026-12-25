//! Single-owner [`Central`] lifecycle state machine and FFI start/close receipts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Duration;

use bleng::{BackendChoice, Bleng, BlengError, ProviderError};
use bleng_core::{AdapterSnapshot, BleBackend, FailureDomain, OperationFailure};
use thiserror::Error;
use tokio::sync::watch;

use crate::failure::{SubmitError, busy_failure, unavailable_failure};

mod retire;
mod rollback;
mod state;

use rollback::{AssemblyBackend, StartGuard, verify_zero_counts};
#[cfg(test)]
pub(crate) use state::InFlightStart;
pub(crate) use state::{CentralState, InFlightShutdown, PendingDisposal};
use state::{CreatedDisposalResult, RetireTarget, RollbackResult};

#[cfg(test)]
#[path = "tests/close.rs"]
mod close_tests;

const START_TIMEOUT: Duration = Duration::from_secs(10);

static NEXT_OWNER_ID: AtomicU64 = AtomicU64::new(1);

/// Evidence returned after the Rust-owned central has assembled its backend and initialized.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignOwnerStart {
    pub adapter_snapshot: AdapterSnapshot,
}

/// Terminal owner state and cleanup outcome. Closed does not imply resource-zero.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignOwnerClose {
    pub owner_closed: bool,
    pub failure: Option<OperationFailure>,
}

impl ForeignOwnerClose {
    pub(crate) fn busy() -> Self {
        Self::not_closed("central.busy", "central operation is already in progress")
    }

    pub(crate) fn unavailable() -> Self {
        Self::not_closed("central.unavailable", "central is unavailable")
    }

    pub(crate) fn from_error(owner_closed: bool, error: &CentralFfiError) -> Self {
        Self {
            owner_closed,
            failure: Some(central_error_failure(error)),
        }
    }

    fn not_closed(code: &str, message: &str) -> Self {
        Self {
            owner_closed: false,
            failure: Some(OperationFailure::new(
                FailureDomain::Lifecycle,
                code,
                message,
            )),
        }
    }
}

fn central_error_failure(error: &CentralFfiError) -> OperationFailure {
    let (code, message): (&str, String) = match error {
        CentralFfiError::AlreadyStarted => (
            "central.already_started",
            "central has already started its initial session".to_owned(),
        ),
        CentralFfiError::Closed => ("central.closed", "central is closed".to_owned()),
        CentralFfiError::Busy => (
            "central.busy",
            "central lifecycle operation is already in progress".to_owned(),
        ),
        CentralFfiError::Timeout { detail } => ("central.timeout", detail.clone()),
        CentralFfiError::ResourcesNotZero { resources } => {
            let summary = resources
                .iter()
                .map(|r| format!("{}={}", r.name, r.count))
                .collect::<Vec<_>>()
                .join(", ");
            (
                "central.resources_not_zero",
                format!("native resources remained after retirement: {summary}"),
            )
        }
        CentralFfiError::StartupCleanup { primary, cleanup } => (
            "central.startup_cleanup_failed",
            format!("{primary}; cleanup failed: {cleanup}"),
        ),
        CentralFfiError::RetirementCleanup {
            primary,
            additional,
        } => (
            "central.retirement_cleanup_failed",
            format!("{primary}; {additional}"),
        ),
        CentralFfiError::Platform { detail } => ("central.platform_failure", detail.clone()),
    };
    OperationFailure::new(FailureDomain::Lifecycle, code, message)
}

/// One native resource count returned after owner retirement.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignResourceCount {
    pub name: String,
    pub count: u64,
}

/// Errors crossing the native central lifecycle FFI boundary.
#[derive(Clone, Debug, PartialEq, Eq, Error, uniffi::Error)]
pub enum CentralFfiError {
    /// The initial start already happened; later starts are refused instead of rebuilding.
    #[error("central has already started its initial session")]
    AlreadyStarted,
    /// The central has already been closed.
    #[error("central is closed")]
    Closed,
    /// Another lifecycle operation currently holds the central.
    #[error("central operation is already in progress")]
    Busy,
    /// The bounded startup or shutdown wait expired.
    #[error("central operation timed out: {detail}")]
    Timeout { detail: String },
    /// Native resources remained after retirement.
    #[error("native resources remained after retirement: {resources:?}")]
    ResourcesNotZero {
        resources: Vec<ForeignResourceCount>,
    },
    /// Startup failed *and* its cleanup failed; both legs are reported.
    #[error("session startup failed: {primary}; cleanup failed: {cleanup}")]
    StartupCleanup { primary: String, cleanup: String },
    /// Owner retirement failed and further cleanup failures followed; both legs are reported.
    #[error("owner retirement failed: {primary}; additional failures: {additional}")]
    RetirementCleanup { primary: String, additional: String },
    /// A native platform call failed in a way it cannot classify further.
    #[error("native platform session failed: {detail}")]
    Platform { detail: String },
}

/// Product-facing BLE owner facade for mobile callers (`Central` over UniFFI/JSI).
#[derive(uniffi::Object)]
pub struct Central {
    owner_id: u64,
    inner: Mutex<CentralState>,
    close_view: Mutex<Option<ForeignOwnerClose>>,
}

impl Drop for Central {
    fn drop(&mut self) {
        crate::retention::unregister_live(self.owner_id);
    }
}

impl Central {
    /// Builds a [`Central`] over an injected Rust backend (for tests and Rust harnesses).
    pub fn from_backend(backend: Arc<dyn BleBackend>) -> Arc<Self> {
        let owner_id = NEXT_OWNER_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("central owner id space exhausted");
        let central = Arc::new(Self {
            owner_id,
            inner: Mutex::new(CentralState::Created { backend }),
            close_view: Mutex::new(None),
        });
        crate::retention::register_live(&central);
        central
    }

    /// Submits a synchronous bounded request against the live [`Bleng`] instance without blocking on lifecycle awaits.
    pub(crate) fn submit<T, E>(
        &self,
        f: impl FnOnce(&Arc<Bleng>) -> Result<T, E>,
    ) -> Result<T, Box<OperationFailure>>
    where
        E: SubmitError,
    {
        let bleng = {
            let guard = self.inner.try_lock().map_err(|error| match error {
                TryLockError::WouldBlock => Box::new(busy_failure()),
                TryLockError::Poisoned(_) => Box::new(unavailable_failure()),
            })?;
            match &*guard {
                CentralState::Running { bleng, .. } => Arc::clone(bleng),
                CentralState::Starting { .. } | CentralState::ShuttingDown { .. } => {
                    return Err(Box::new(busy_failure()));
                }
                CentralState::Created { .. } | CentralState::Closed { .. } => {
                    return Err(Box::new(unavailable_failure()));
                }
            }
        };
        f(&bleng).map_err(SubmitError::into_submission_failure)
    }

    pub(crate) fn is_retirable_for_hold(&self) -> bool {
        let Ok(guard) = self.inner.lock() else {
            return false;
        };
        guard.is_retirable_for_hold()
    }

    /// Non-blocking fast path for retention retirement after an already-completed explicit `close()`.
    pub(crate) fn settled_close_outcome(&self) -> Option<Result<(), ()>> {
        let Ok(guard) = self.inner.lock() else {
            return Some(Err(()));
        };
        guard.settled_close_outcome()
    }

    pub(crate) fn cached_close_view(&self) -> Option<ForeignOwnerClose> {
        self.close_view
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, CentralState>, CentralFfiError> {
        self.inner.lock().map_err(|_| CentralFfiError::Platform {
            detail: "central mutex is poisoned".to_owned(),
        })
    }

    fn seal_close(&self, error: Option<&CentralFfiError>) {
        self.seal_close_if_open(error, None);
    }

    fn seal_close_if_open(
        &self,
        error: Option<&CentralFfiError>,
        pending_disposal: Option<PendingDisposal>,
    ) {
        let view = match error {
            Some(error) => ForeignOwnerClose::from_error(true, error),
            None => ForeignOwnerClose {
                owner_closed: true,
                failure: None,
            },
        };
        let should_unregister = pending_disposal.is_none();
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if matches!(*inner, CentralState::Closed { .. }) {
                return;
            }
            self.close_view
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get_or_insert(view);
            *inner = CentralState::Closed {
                error: error.cloned(),
                pending_disposal,
            };
        }
        if should_unregister {
            crate::retention::unregister_live_now(self.owner_id);
        }
    }

    async fn await_pending_disposal(barrier: Option<PendingDisposal>) {
        if let Some(barrier) = barrier {
            barrier.wait().await;
        }
    }

    async fn await_rollback(mut rx: watch::Receiver<RollbackResult>) -> Result<(), String> {
        match rx.wait_for(|v| v.is_some()).await {
            Ok(guard) => guard.clone().expect("rollback status is_some"),
            Err(_) => Err("unattached backend disposal worker stopped".to_owned()),
        }
    }

    async fn await_created_disposal(
        mut rx: watch::Receiver<CreatedDisposalResult>,
    ) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        match rx.wait_for(|v| v.is_some()).await {
            Ok(guard) => guard.clone().expect("disposal status is_some"),
            Err(_) => Err(CentralFfiError::Platform {
                detail: "backend disposal thread panicked or dropped result".to_owned(),
            }),
        }
    }
}

#[uniffi::export]
impl Central {
    /// Assembles [`Central`] over the Android Rust backend (`backends/android`).
    ///
    /// Call `BlengSeam.initialize(context)` before calling this constructor.
    #[uniffi::constructor]
    pub fn native_android() -> Result<Arc<Self>, CentralFfiError> {
        build_native_central(BackendChoice::Android)
    }

    /// Assembles [`Central`] over the Apple Rust CoreBluetooth backend (`backends/apple`).
    #[uniffi::constructor]
    pub fn native_apple() -> Result<Arc<Self>, CentralFfiError> {
        build_native_central(BackendChoice::Apple)
    }

    /// Process-unique monotonic identifier for this [`Central`] instance (used for safe retention).
    pub fn owner_id(&self) -> u64 {
        self.owner_id
    }

    pub fn is_active(&self) -> Result<bool, CentralFfiError> {
        let inner = self.lock_inner()?;
        Ok(inner.is_active())
    }

    pub fn active_owner_start(&self) -> Result<Option<ForeignOwnerStart>, CentralFfiError> {
        let inner = self.lock_inner()?;
        Ok(inner.active_start())
    }

    pub fn last_close(&self) -> Option<ForeignOwnerClose> {
        self.cached_close_view()
    }

    /// Initializes the backend and starts the Bleng actor once.
    pub async fn start(&self) -> Result<ForeignOwnerStart, CentralFfiError> {
        self.start_with(async |bleng, backend| bleng.assemble_backend(backend).await)
            .await
    }

    /// Retires the running central, verifies native resources returned to zero, and closes cleanly.
    pub async fn shutdown(&self) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        let target = {
            let mut inner = self.lock_inner()?;
            inner.claim_retirement().ok_or(CentralFfiError::Busy)?
        };
        match target {
            RetireTarget::AlreadyClosed {
                error,
                pending_disposal,
            } => {
                Self::await_pending_disposal(pending_disposal).await;
                error.map_or_else(|| Ok(vec![]), Err)
            }
            active => self.execute_retirement(active).await,
        }
    }

    /// Returns the first terminal close outcome, including failed cleanup, without blocking on contention.
    pub async fn shutdown_receipt(&self) -> ForeignOwnerClose {
        let target = {
            let mut inner = match self.inner.try_lock() {
                Ok(inner) => inner,
                Err(TryLockError::WouldBlock) => return ForeignOwnerClose::busy(),
                Err(TryLockError::Poisoned(_)) => {
                    return self
                        .cached_close_view()
                        .unwrap_or_else(ForeignOwnerClose::unavailable);
                }
            };
            match inner.claim_retirement() {
                Some(target) => target,
                None => return ForeignOwnerClose::busy(),
            }
        };
        match target {
            RetireTarget::AlreadyClosed {
                pending_disposal, ..
            } => {
                Self::await_pending_disposal(pending_disposal).await;
            }
            active => {
                let _ = self.execute_retirement(active).await;
            }
        }
        self.cached_close_view()
            .unwrap_or_else(ForeignOwnerClose::unavailable)
    }
}

impl Central {
    async fn start_with<F: Future<Output = Result<(), BlengError>>>(
        &self,
        assemble: impl FnOnce(Arc<Bleng>, Arc<dyn BleBackend>) -> F,
    ) -> Result<ForeignOwnerStart, CentralFfiError> {
        let (tx, rollback) = watch::channel(None);
        let (backend, in_flight) = {
            let mut inner = self.lock_inner()?;
            match &*inner {
                CentralState::Running { .. } => return Err(CentralFfiError::AlreadyStarted),
                CentralState::Starting { .. } | CentralState::ShuttingDown { .. } => {
                    return Err(CentralFfiError::Busy);
                }
                CentralState::Closed { .. } => return Err(CentralFfiError::Closed),
                CentralState::Created { backend } => {
                    let assembly_backend = Arc::new(AssemblyBackend {
                        backend: Arc::clone(backend),
                        rollback: Mutex::new(Some(tx)),
                    });
                    let in_flight = Arc::new(Mutex::new(state::InFlightStart {
                        backend: Some(Arc::downgrade(&assembly_backend)),
                        bleng: None,
                        rollback_done: Some(rollback.clone()),
                        force_retired: false,
                    }));
                    *inner = CentralState::Starting {
                        in_flight: Arc::clone(&in_flight),
                    };
                    (assembly_backend, in_flight)
                }
            }
        };

        let mut guard = StartGuard {
            central: self,
            in_flight: Arc::clone(&in_flight),
            shutdown_in_flight: None,
            bleng: None,
            rollback: Some(rollback),
            rollback_primary: None,
            armed: true,
        };
        let startup = async {
            let bleng = Bleng::new()?;
            let already_forced = {
                let mut state = in_flight.lock().unwrap_or_else(|e| e.into_inner());
                if state.force_retired {
                    true
                } else {
                    state.bleng = Some(Arc::clone(&bleng));
                    false
                }
            };
            if already_forced {
                let _ = bleng.shutdown().await;
                return Err(BlengError::Closed);
            }
            guard.bleng = Some(Arc::clone(&bleng));
            assemble(Arc::clone(&bleng), backend).await?;
            let timeout_ms = u64::try_from(START_TIMEOUT.as_millis()).unwrap_or(u64::MAX);
            let snapshot = bleng.begin_initialize()?.wait(timeout_ms).await?;
            Ok::<_, BlengError>((bleng, snapshot))
        }
        .await;
        match startup {
            Ok((bleng, adapter_snapshot)) => {
                let start_receipt = ForeignOwnerStart { adapter_snapshot };
                let committed = {
                    let mut inner = self.lock_inner()?;
                    let forced = in_flight
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .force_retired;
                    if !forced && matches!(*inner, CentralState::Starting { .. }) {
                        *inner = CentralState::Running {
                            bleng: Arc::clone(&bleng),
                            start_receipt: start_receipt.clone(),
                        };
                        true
                    } else {
                        false
                    }
                };
                guard.armed = false;
                if committed {
                    Ok(start_receipt)
                } else {
                    let _ = bleng.shutdown().await;
                    Err(CentralFfiError::Closed)
                }
            }
            Err(error) => {
                let (forced, remaining_backend) = {
                    let state = in_flight.lock().unwrap_or_else(|e| e.into_inner());
                    (state.force_retired, state.backend.clone())
                };
                if forced {
                    guard.armed = false;
                    return Err(CentralFfiError::Closed);
                }
                guard.rollback_primary = Some(error.to_string());
                let (shutdown_state, settled_tx) = InFlightShutdown::new(
                    guard.bleng.clone(),
                    remaining_backend,
                    guard.rollback.clone(),
                    None,
                );
                let transitioned = {
                    let mut inner = self
                        .inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if matches!(*inner, CentralState::Starting { .. })
                        && !in_flight
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .force_retired
                    {
                        *inner = CentralState::ShuttingDown {
                            in_flight: Arc::clone(&shutdown_state),
                        };
                        true
                    } else {
                        false
                    }
                };
                if !transitioned {
                    guard.armed = false;
                    return Err(CentralFfiError::Closed);
                }
                guard.shutdown_in_flight = Some((shutdown_state, settled_tx));
                let cleanup = match &guard.bleng {
                    Some(bleng) => match bleng.shutdown().await {
                        Ok(counts) => verify_zero_counts(counts)
                            .map(|_| ())
                            .map_err(|err| err.to_string()),
                        // The gate has already recorded the original error, disposal failure
                        // and residual counters in one diagnosis. Keep the failure sealed.
                        Err(err) if err.replays_assembly_failure(&error) => Err(
                            "backend rollback failed during assembly (details in primary)"
                                .to_owned(),
                        ),
                        Err(err) => Err(err.to_string()),
                    },
                    None => Ok(()),
                };
                guard.bleng = None;
                let unattached = match guard.rollback.clone() {
                    Some(rx) => Self::await_rollback(rx).await,
                    None => Ok(()),
                };
                guard.rollback = None;
                let cleanup = match (cleanup, unattached) {
                    (Err(owner), Err(backend)) => Err(format!("{owner}; {backend}")),
                    (owner, backend) => owner.and(backend),
                };
                let ffi_error = finish_failed_start_with_cleanup(error, cleanup);
                guard.armed = false;
                let cleanup_failed = matches!(ffi_error, CentralFfiError::StartupCleanup { .. });
                self.seal_close(cleanup_failed.then_some(&ffi_error));
                if let Some((_, tx)) = guard.shutdown_in_flight.take() {
                    let _ = tx.send(true);
                }
                Err(ffi_error)
            }
        }
    }
}

fn build_native_central(choice: BackendChoice) -> Result<Arc<Central>, CentralFfiError> {
    match bleng::provider::backend(choice) {
        Ok(backend) => Ok(Central::from_backend(backend)),
        Err(ProviderError::NotLinked(_)) => Err(CentralFfiError::Platform {
            detail: format!("this image carries no native {} owner", choice.label()),
        }),
        Err(error) => Err(CentralFfiError::Platform {
            detail: error.to_string(),
        }),
    }
}

fn finish_failed_start_with_cleanup(
    error: BlengError,
    cleanup: Result<(), String>,
) -> CentralFfiError {
    let is_timeout = matches!(error, BlengError::Timeout);
    let primary = if is_timeout {
        "central startup timed out".to_owned()
    } else {
        error.to_string()
    };
    match cleanup {
        Ok(()) if is_timeout => CentralFfiError::Timeout { detail: primary },
        Ok(()) => CentralFfiError::Platform { detail: primary },
        Err(cleanup) => CentralFfiError::StartupCleanup { primary, cleanup },
    }
}
