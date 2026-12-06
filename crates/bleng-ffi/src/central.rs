//! Single-owner [`Central`] lifecycle state machine and FFI start/close receipts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Duration;

use bleng::{BackendChoice, Bleng, BlengError, ProviderError};
use bleng_core::{AdapterSnapshot, BleBackend, FailureDomain, OperationFailure};
use thiserror::Error;

use crate::failure::{SubmitError, busy_failure, unavailable_failure};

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

pub(crate) enum CentralState {
    Created {
        backend: Arc<dyn BleBackend>,
    },
    Starting,
    Running {
        bleng: Arc<Bleng>,
        start_receipt: ForeignOwnerStart,
    },
    ShuttingDown,
    Closed {
        receipt: ForeignOwnerClose,
    },
}

enum RetireTarget {
    AlreadyClosed(ForeignOwnerClose),
    Created(Arc<dyn BleBackend>),
    Running(Arc<Bleng>),
}

impl CentralState {
    fn is_active(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    fn active_start(&self) -> Option<ForeignOwnerStart> {
        match self {
            Self::Running { start_receipt, .. } => Some(start_receipt.clone()),
            _ => None,
        }
    }

    fn claim_retirement(&mut self) -> Option<RetireTarget> {
        match &*self {
            Self::Closed { receipt } => Some(RetireTarget::AlreadyClosed(receipt.clone())),
            Self::Starting | Self::ShuttingDown => None,
            Self::Created { backend } => {
                let backend = Arc::clone(backend);
                *self = Self::ShuttingDown;
                Some(RetireTarget::Created(backend))
            }
            Self::Running { bleng, .. } => {
                let bleng = Arc::clone(bleng);
                *self = Self::ShuttingDown;
                Some(RetireTarget::Running(bleng))
            }
        }
    }
}

/// Ensures cancelling or dropping `start()` mid-await disposes the backend (and shuts down `Bleng`
/// if already constructed) before closing the central.
struct StartGuard<'a> {
    central: &'a Central,
    /// Only present while the backend has not yet been handed off to `Bleng`'s `BackendGate`.
    backend: Option<Arc<dyn BleBackend>>,
    /// Present once `Bleng::new()` succeeded so mid-await cancellation still drives `bleng.shutdown()`.
    bleng: Option<Arc<Bleng>>,
    armed: bool,
}

impl Drop for StartGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Some(bleng) = self.bleng.take() {
            let unattached_backend = self.backend.take();
            let _ = std::thread::Builder::new()
                .name("bleng-ffi-start-abort".to_owned())
                .spawn(move || {
                    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()
                    {
                        let _ = runtime.block_on(async {
                            tokio::time::timeout(Duration::from_secs(10), bleng.shutdown()).await
                        });
                        runtime.shutdown_background();
                    }
                    if let Some(backend) = unattached_backend {
                        let _ = backend.dispose();
                    }
                });
        } else if let Some(backend) = self.backend.take() {
            let _ = backend.dispose();
        }
        let error = CentralFfiError::Platform {
            detail: "startup was interrupted before completion".to_owned(),
        };
        let receipt = self.central.record_close_view(true, Some(&error));
        if let Ok(mut guard) = self.central.inner.lock() {
            *guard = CentralState::Closed { receipt };
        }
    }
}

/// Ensures cancelling or dropping `shutdown()` mid-await never leaves `CentralState::ShuttingDown` stuck.
struct ShutdownGuard<'a> {
    central: &'a Central,
    armed: bool,
}

impl Drop for ShutdownGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let error = CentralFfiError::Platform {
            detail: "lifecycle operation interrupted; cleanup completion is unverified".to_owned(),
        };
        let receipt = self.central.record_close_view(true, Some(&error));
        if let Ok(mut guard) = self.central.inner.lock() {
            *guard = CentralState::Closed { receipt };
        }
    }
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
                CentralState::Starting | CentralState::ShuttingDown => {
                    return Err(Box::new(busy_failure()));
                }
                CentralState::Created { .. } | CentralState::Closed { .. } => {
                    return Err(Box::new(unavailable_failure()));
                }
            }
        };
        f(&bleng).map_err(SubmitError::into_submission_failure)
    }

    pub(crate) fn cached_close_view(&self) -> Option<ForeignOwnerClose> {
        self.close_view
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn record_close_view(
        &self,
        owner_closed: bool,
        error: Option<&CentralFfiError>,
    ) -> ForeignOwnerClose {
        let view = match error {
            Some(error) => ForeignOwnerClose::from_error(owner_closed, error),
            None => ForeignOwnerClose {
                owner_closed,
                failure: None,
            },
        };
        crate::retention::unregister_live_now(self.owner_id);
        self.close_view
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get_or_insert(view)
            .clone()
    }

    fn close_after_start_failure(&self, ffi_error: &CentralFfiError) {
        let cleanup_failed = matches!(ffi_error, CentralFfiError::StartupCleanup { .. });
        let receipt = self.record_close_view(true, cleanup_failed.then_some(ffi_error));
        if let Ok(mut inner) = self.inner.lock() {
            *inner = CentralState::Closed { receipt };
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

    /// Initializes the backend and starts the BLeng actor once.
    pub async fn start(&self) -> Result<ForeignOwnerStart, CentralFfiError> {
        let backend = {
            let mut inner = self.lock_inner()?;
            match &*inner {
                CentralState::Running { .. } => return Err(CentralFfiError::AlreadyStarted),
                CentralState::Starting | CentralState::ShuttingDown => {
                    return Err(CentralFfiError::Busy);
                }
                CentralState::Closed { .. } => return Err(CentralFfiError::Closed),
                CentralState::Created { backend } => {
                    let cloned = Arc::clone(backend);
                    *inner = CentralState::Starting;
                    cloned
                }
            }
        };

        let mut guard = StartGuard {
            central: self,
            backend: Some(Arc::clone(&backend)),
            bleng: None,
            armed: true,
        };

        let bleng = match Bleng::new() {
            Ok(bleng) => bleng,
            Err(error) => {
                guard.armed = false;
                let ffi_error = finish_failed_start_unattached(&backend, error);
                self.close_after_start_failure(&ffi_error);
                return Err(ffi_error);
            }
        };
        guard.bleng = Some(Arc::clone(&bleng));

        // `Bleng::assemble_backend` hands `backend` to `BackendGate::new` on its blocking pool,
        // which disposes `backend` on assembly failure or owns it on commit; `StartGuard` must not
        // race `assemble_backend` with a concurrent `backend.dispose()`.
        guard.backend = None;
        if let Err(error) = bleng.assemble_backend(Arc::clone(&backend)).await {
            let shutdown_result = bleng
                .shutdown()
                .await
                .map(|_| ())
                .map_err(|err| err.to_string());
            let dispose_result = backend.dispose().map_err(|err| err.to_string());
            let cleanup = match (shutdown_result, dispose_result) {
                (Ok(()), Ok(())) => Ok(()),
                (Err(shutdown_err), Ok(())) => Err(shutdown_err),
                (Ok(()), Err(dispose_err)) => Err(dispose_err),
                (Err(shutdown_err), Err(dispose_err)) => {
                    Err(format!("{shutdown_err}; backend dispose: {dispose_err}"))
                }
            };
            let ffi_error = finish_failed_start_with_cleanup(error, cleanup);
            guard.armed = false;
            self.close_after_start_failure(&ffi_error);
            return Err(ffi_error);
        }

        let timeout_ms = u64::try_from(START_TIMEOUT.as_millis()).unwrap_or(u64::MAX);
        let init_result = async { bleng.begin_initialize()?.wait(timeout_ms).await }.await;
        match init_result {
            Ok(adapter_snapshot) => {
                guard.armed = false;
                let start_receipt = ForeignOwnerStart { adapter_snapshot };
                let mut inner = self.lock_inner()?;
                *inner = CentralState::Running {
                    bleng,
                    start_receipt: start_receipt.clone(),
                };
                Ok(start_receipt)
            }
            Err(error) => {
                let cleanup = bleng
                    .shutdown()
                    .await
                    .map(|_| ())
                    .map_err(|err| err.to_string());
                let ffi_error = finish_failed_start_with_cleanup(error, cleanup);
                guard.armed = false;
                self.close_after_start_failure(&ffi_error);
                Err(ffi_error)
            }
        }
    }

    /// Retires the running central, verifies native resources returned to zero, and closes cleanly.
    pub async fn shutdown(&self) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        let target = {
            let mut inner = self.lock_inner()?;
            inner.claim_retirement().ok_or(CentralFfiError::Busy)?
        };
        match target {
            RetireTarget::AlreadyClosed(receipt) => match receipt.failure {
                None => Ok(vec![]),
                Some(failure) => Err(CentralFfiError::Platform {
                    detail: format!("{}: {}", failure.code, failure.message),
                }),
            },
            active => self.execute_retirement(active).await,
        }
    }

    /// Returns the first terminal close outcome, including failed cleanup, without blocking on contention.
    pub async fn shutdown_receipt(&self) -> ForeignOwnerClose {
        if let Some(view) = self.cached_close_view() {
            return view;
        }
        let target = {
            let mut inner = match self.inner.try_lock() {
                Ok(inner) => inner,
                Err(TryLockError::WouldBlock) => return ForeignOwnerClose::busy(),
                Err(TryLockError::Poisoned(_)) => return ForeignOwnerClose::unavailable(),
            };
            if let Some(view) = self.cached_close_view() {
                return view;
            }
            match inner.claim_retirement() {
                Some(target) => target,
                None => return ForeignOwnerClose::busy(),
            }
        };
        match target {
            RetireTarget::AlreadyClosed(receipt) => receipt,
            active => {
                let _ = self.execute_retirement(active).await;
                self.cached_close_view()
                    .unwrap_or_else(ForeignOwnerClose::unavailable)
            }
        }
    }
}

impl Central {
    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, CentralState>, CentralFfiError> {
        self.inner.lock().map_err(|_| CentralFfiError::Platform {
            detail: "central mutex is poisoned".to_owned(),
        })
    }

    async fn execute_retirement(
        &self,
        target: RetireTarget,
    ) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        let mut guard = ShutdownGuard {
            central: self,
            armed: true,
        };
        let result = match target {
            RetireTarget::AlreadyClosed(_) => unreachable!("handled by caller"),
            RetireTarget::Created(backend) => {
                // UniFFI polls `Central`'s async methods without an ambient Tokio runtime, so
                // run unstarted backend disposal on a dedicated OS thread with a runtime-free
                // oneshot channel rather than `tokio::task::spawn_blocking`.
                let (tx, rx) = tokio::sync::oneshot::channel();
                let spawn_result = std::thread::Builder::new()
                    .name("bleng-ffi-dispose".to_owned())
                    .spawn(move || {
                        let dispose_res = backend.dispose();
                        let counts = backend.active_resource_counts();
                        let _ = tx.send((dispose_res, counts));
                    });
                let outcome = match spawn_result {
                    Ok(_) => rx.await.ok(),
                    Err(spawn_err) => {
                        return {
                            guard.armed = false;
                            self.finish_shutdown(Err(CentralFfiError::Platform {
                                detail: format!("failed to spawn disposal thread: {spawn_err}"),
                            }))
                        };
                    }
                };
                match outcome {
                    Some((Ok(()), counts)) => verify_zero_counts(counts),
                    Some((Err(cleanup), _)) => Err(CentralFfiError::RetirementCleanup {
                        primary: "unstarted backend disposal failed".to_owned(),
                        additional: cleanup.to_string(),
                    }),
                    None => Err(CentralFfiError::Platform {
                        detail: "backend disposal thread panicked or dropped result".to_owned(),
                    }),
                }
            }
            RetireTarget::Running(bleng) => match bleng.shutdown().await {
                Ok(snapshot) => verify_zero_counts(snapshot),
                Err(BlengError::Cleanup { error: cleanup }) => {
                    Err(CentralFfiError::RetirementCleanup {
                        primary: "owner retirement cleanup failed".to_owned(),
                        additional: cleanup.to_string(),
                    })
                }
                Err(error) => Err(CentralFfiError::Platform {
                    detail: error.to_string(),
                }),
            },
        };
        guard.armed = false;
        self.finish_shutdown(result)
    }

    fn finish_shutdown(
        &self,
        result: Result<Vec<ForeignResourceCount>, CentralFfiError>,
    ) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        let receipt = match &result {
            Ok(_) => self.record_close_view(true, None),
            Err(error) => self.record_close_view(true, Some(error)),
        };
        if let Ok(mut inner) = self.inner.lock() {
            *inner = CentralState::Closed { receipt };
        }
        result
    }
}

fn verify_zero_counts(
    counts: impl IntoIterator<Item = (String, u64)>,
) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
    let counts: Vec<ForeignResourceCount> = counts
        .into_iter()
        .map(|(name, count)| ForeignResourceCount { name, count })
        .collect();
    let nonzero: Vec<ForeignResourceCount> = counts
        .iter()
        .filter(|item| item.count != 0)
        .cloned()
        .collect();
    if !nonzero.is_empty() {
        return Err(CentralFfiError::ResourcesNotZero { resources: nonzero });
    }
    Ok(counts)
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

fn finish_failed_start_unattached(
    backend: &Arc<dyn BleBackend>,
    error: BlengError,
) -> CentralFfiError {
    finish_failed_start_with_cleanup(error, backend.dispose().map_err(|err| err.to_string()))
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
