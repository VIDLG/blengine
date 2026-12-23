//! Single-owner [`Central`] lifecycle state machine and FFI start/close receipts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError, Weak};
use std::time::Duration;

use bleng::{BackendChoice, Bleng, BlengError, ProviderError};
use bleng_core::{
    AdapterSnapshot, BackendCapabilities, BackendError, BackendEventIngressHandle, BleBackend,
    BleCommand, CancelOperationRequest, CancelOutcome, CommandDispatchError, FailureDomain,
    OperationFailure,
};
use thiserror::Error;
use tokio::sync::watch;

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

type RollbackResult = Option<Result<(), String>>;
type CreatedDisposalResult = Option<Result<Vec<ForeignResourceCount>, CentralFfiError>>;

#[derive(Clone)]
pub(crate) enum PendingDisposal {
    Flag(watch::Receiver<bool>),
    Created(watch::Receiver<CreatedDisposalResult>),
}

impl PendingDisposal {
    async fn wait(self) {
        match self {
            Self::Flag(mut rx) => {
                let _ = rx.wait_for(|done| *done).await;
            }
            Self::Created(mut rx) => {
                let _ = rx.wait_for(|res| res.is_some()).await;
            }
        }
    }
}

#[derive(Default)]
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios", target_os = "macos", test)),
    allow(dead_code)
)]
pub(crate) struct InFlightStart {
    /// Weak reference so normal failure/drop immediately triggers `AssemblyBackend::drop`, while
    /// an abandoned foreign `RustFuture` (still pinning its strong `Arc`) can be force-disposed.
    backend: Option<Weak<AssemblyBackend>>,
    bleng: Option<Arc<Bleng>>,
    rollback_done: Option<watch::Receiver<RollbackResult>>,
    force_retired: bool,
}

type ShutdownInFlightHandle = (Arc<Mutex<InFlightShutdown>>, Arc<watch::Sender<bool>>);

#[cfg_attr(
    not(any(target_os = "android", target_os = "ios", target_os = "macos", test)),
    allow(dead_code)
)]
pub(crate) struct InFlightShutdown {
    bleng: Option<Arc<Bleng>>,
    backend: Option<Weak<AssemblyBackend>>,
    rollback_done: Option<watch::Receiver<RollbackResult>>,
    disposal_done: Option<watch::Receiver<CreatedDisposalResult>>,
    settled: watch::Receiver<bool>,
    settled_tx: Arc<watch::Sender<bool>>,
    force_retired: bool,
}

impl InFlightShutdown {
    fn new(
        bleng: Option<Arc<Bleng>>,
        backend: Option<Weak<AssemblyBackend>>,
        rollback_done: Option<watch::Receiver<RollbackResult>>,
        disposal_done: Option<watch::Receiver<CreatedDisposalResult>>,
    ) -> (Arc<Mutex<Self>>, Arc<watch::Sender<bool>>) {
        let (settled_tx, settled_rx) = watch::channel(false);
        let settled_tx = Arc::new(settled_tx);
        let state = Arc::new(Mutex::new(Self {
            bleng,
            backend,
            rollback_done,
            disposal_done,
            settled: settled_rx,
            settled_tx: Arc::clone(&settled_tx),
            force_retired: false,
        }));
        (state, settled_tx)
    }

    #[cfg(test)]
    pub(crate) fn dummy() -> Arc<Mutex<Self>> {
        Self::new(None, None, None, None).0
    }
}

pub(crate) enum CentralState {
    Created {
        backend: Arc<dyn BleBackend>,
    },
    Starting {
        #[cfg_attr(
            not(any(target_os = "android", target_os = "ios", target_os = "macos", test)),
            allow(dead_code)
        )]
        in_flight: Arc<Mutex<InFlightStart>>,
    },
    Running {
        bleng: Arc<Bleng>,
        start_receipt: ForeignOwnerStart,
    },
    ShuttingDown {
        #[cfg_attr(
            not(any(target_os = "android", target_os = "ios", target_os = "macos", test)),
            allow(dead_code)
        )]
        in_flight: Arc<Mutex<InFlightShutdown>>,
    },
    Closed {
        // The projected receipt cannot reconstruct structured errors on repeat shutdown.
        error: Option<CentralFfiError>,
        /// Signalled once any background abort/disposal thread finishes releasing native leases.
        pending_disposal: Option<PendingDisposal>,
    },
}

enum RetireTarget {
    AlreadyClosed {
        error: Option<CentralFfiError>,
        pending_disposal: Option<PendingDisposal>,
    },
    Created {
        backend: Arc<dyn BleBackend>,
        in_flight: Arc<Mutex<InFlightShutdown>>,
        settled_tx: Arc<watch::Sender<bool>>,
        disposal_tx: watch::Sender<CreatedDisposalResult>,
        disposal_rx: watch::Receiver<CreatedDisposalResult>,
    },
    Running {
        bleng: Arc<Bleng>,
        in_flight: Arc<Mutex<InFlightShutdown>>,
        settled_tx: Arc<watch::Sender<bool>>,
    },
}

impl CentralState {
    fn is_active(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    #[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
    fn is_retirable_for_hold(&self) -> bool {
        matches!(
            self,
            Self::Created { .. } | Self::Starting { .. } | Self::Running { .. }
        )
    }

    fn active_start(&self) -> Option<ForeignOwnerStart> {
        match self {
            Self::Running { start_receipt, .. } => Some(start_receipt.clone()),
            _ => None,
        }
    }

    fn claim_retirement(&mut self) -> Option<RetireTarget> {
        match &*self {
            Self::Closed {
                error,
                pending_disposal,
            } => Some(RetireTarget::AlreadyClosed {
                error: error.clone(),
                pending_disposal: pending_disposal.clone(),
            }),
            Self::Starting { .. } | Self::ShuttingDown { .. } => None,
            Self::Created { backend } => {
                let backend = Arc::clone(backend);
                let (disposal_tx, disposal_rx) = watch::channel(None);
                let (in_flight, settled_tx) =
                    InFlightShutdown::new(None, None, None, Some(disposal_rx.clone()));
                *self = Self::ShuttingDown {
                    in_flight: Arc::clone(&in_flight),
                };
                Some(RetireTarget::Created {
                    backend,
                    in_flight,
                    settled_tx,
                    disposal_tx,
                    disposal_rx,
                })
            }
            Self::Running { bleng, .. } => {
                let bleng = Arc::clone(bleng);
                let (in_flight, settled_tx) =
                    InFlightShutdown::new(Some(Arc::clone(&bleng)), None, None, None);
                *self = Self::ShuttingDown {
                    in_flight: Arc::clone(&in_flight),
                };
                Some(RetireTarget::Running {
                    bleng,
                    in_flight,
                    settled_tx,
                })
            }
        }
    }
}

/// Only for the fresh, single-owner backend of a Central. The assembly worker can
/// outlive both the start future and shutdown, so it must carry the rollback right.
struct AssemblyBackend {
    backend: Arc<dyn BleBackend>,
    rollback: Mutex<Option<watch::Sender<RollbackResult>>>,
}

impl Drop for AssemblyBackend {
    fn drop(&mut self) {
        self.rollback_with(|job| {
            std::thread::Builder::new()
                .name("bleng-ffi-start-dispose".to_owned())
                .spawn(job)
                .map(drop)
        });
    }
}

impl AssemblyBackend {
    /// Synchronously claims and disposes the underlying backend if `BackendGate::new` never
    /// claimed it via [`BleBackend::capabilities`]. Used by host force-retirement when a foreign
    /// `start()` `RustFuture` is abandoned without being dropped.
    #[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
    fn force_dispose_if_unclaimed(&self) -> Option<Result<(), String>> {
        let tx = self
            .rollback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        let result = dispose_unstarted(self.backend.as_ref())
            .map(|_| ())
            .map_err(|err| err.to_string());
        let _ = tx.send(Some(result.clone()));
        Some(result)
    }

    fn rollback_with(
        &mut self,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    ) {
        let Some(tx) = self.rollback.get_mut().unwrap().take() else {
            return;
        };
        // The last reference may drop on a runtime worker. Keep the cleanup right
        // until thread creation succeeds, even if the start future has gone away.
        let backend = Arc::clone(&self.backend);
        let state = Arc::new(Mutex::new(Some((backend, tx))));
        let dispose = move || {
            let Some((backend, tx)) = state.lock().unwrap().take() else {
                return;
            };
            let result = dispose_unstarted(backend.as_ref())
                .map(|_| ())
                .map_err(|err| err.to_string());
            drop(backend);
            let _ = tx.send(Some(result));
        };
        if spawn(Box::new(dispose.clone())).is_err() {
            // Only a failed spawn can block the dropping thread. Contain a backend
            // panic here just as a failed worker would close the result channel.
            if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispose)) {
                std::mem::forget(payload);
            }
        }
    }
}

impl BleBackend for AssemblyBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        // BackendGate::new calls this first, and owns even failed construction
        // from here on. Disarm before invoking any native code.
        if let Some(tx) = self.rollback.lock().unwrap().take() {
            let _ = tx.send(Some(Ok(())));
        }
        self.backend.capabilities()
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        self.backend.bind_event_ingress(ingress)
    }

    fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
        self.backend.dispatch(command)
    }

    fn cancel_operation(
        &self,
        request: CancelOperationRequest,
    ) -> Result<CancelOutcome, CommandDispatchError> {
        self.backend.cancel_operation(request)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.backend.dispose()
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        self.backend.active_resource_counts()
    }
}

/// Cancelling start requests owner shutdown independently of assembly progress.
struct StartGuard<'a> {
    central: &'a Central,
    in_flight: Arc<Mutex<InFlightStart>>,
    shutdown_in_flight: Option<ShutdownInFlightHandle>,
    /// Present once `Bleng::new()` succeeded so mid-await cancellation still drives `bleng.shutdown()`.
    bleng: Option<Arc<Bleng>>,
    /// Present until unattached backend disposal settles, so cancellation awaits its completion too.
    rollback: Option<watch::Receiver<RollbackResult>>,
    /// Keep a known startup error if the caller drops the future during rollback.
    rollback_primary: Option<String>,
    armed: bool,
}

fn spawn_abort_cleanup(
    thread_name: &str,
    bleng: Option<Arc<Bleng>>,
    rollback: Option<watch::Receiver<RollbackResult>>,
    disposal_done: Option<watch::Receiver<CreatedDisposalResult>>,
) -> Option<PendingDisposal> {
    let (done_tx, done_rx) = watch::channel(false);
    let spawned = std::thread::Builder::new()
        .name(thread_name.to_owned())
        .spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            {
                runtime.block_on(async {
                    if let Some(bleng) = bleng {
                        let _ =
                            tokio::time::timeout(Duration::from_secs(10), bleng.shutdown()).await;
                        drop(bleng);
                    }
                    if let Some(mut rollback) = rollback {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(10),
                            rollback.wait_for(|v| v.is_some()),
                        )
                        .await;
                    }
                    if let Some(mut disposal_done) = disposal_done {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(10),
                            disposal_done.wait_for(|v| v.is_some()),
                        )
                        .await;
                    }
                });
                runtime.shutdown_background();
            }
            let _ = done_tx.send(true);
        });
    spawned.ok().map(|_| PendingDisposal::Flag(done_rx))
}

impl Drop for StartGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let force_retired =
            self.in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .force_retired
                || self.shutdown_in_flight.as_ref().is_some_and(|(s, _)| {
                    s.lock().unwrap_or_else(|e| e.into_inner()).force_retired
                });
        if force_retired {
            if let Some((_, tx)) = self.shutdown_in_flight.take() {
                let _ = tx.send(true);
            }
            return;
        }
        let bleng = self.bleng.take();
        let rollback = self.rollback.take();
        let barrier = if bleng.is_some() || rollback.is_some() {
            spawn_abort_cleanup("bleng-ffi-start-abort", bleng, rollback, None)
        } else {
            None
        };
        let detail = match &self.rollback_primary {
            Some(primary) => {
                format!("{primary}; rollback interrupted; cleanup completion is unverified")
            }
            None => "startup was interrupted before completion".to_owned(),
        };
        self.central
            .seal_close_if_open(Some(&CentralFfiError::Platform { detail }), barrier);
        if let Some((_, tx)) = self.shutdown_in_flight.take() {
            let _ = tx.send(true);
        }
    }
}

/// Ensures cancelling or dropping `shutdown()` mid-await never leaves `CentralState::ShuttingDown` stuck,
/// while retaining a completion barrier on in-flight disposal so callers wait for native lease release.
struct ShutdownGuard<'a> {
    central: &'a Central,
    in_flight: Arc<Mutex<InFlightShutdown>>,
    settled_tx: Option<Arc<watch::Sender<bool>>>,
    bleng: Option<Arc<Bleng>>,
    disposal_barrier: Option<PendingDisposal>,
    armed: bool,
}

impl Drop for ShutdownGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let force_retired = self
            .in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .force_retired;
        if force_retired {
            if let Some(tx) = self.settled_tx.take() {
                let _ = tx.send(true);
            }
            return;
        }
        let barrier = self.disposal_barrier.take().or_else(|| {
            self.bleng.take().and_then(|bleng| {
                spawn_abort_cleanup("bleng-ffi-shutdown-abort", Some(bleng), None, None)
            })
        });
        let error = CentralFfiError::Platform {
            detail: "lifecycle operation interrupted; cleanup completion is unverified".to_owned(),
        };
        self.central.seal_close_if_open(Some(&error), barrier);
        if let Some(tx) = self.settled_tx.take() {
            let _ = tx.send(true);
        }
    }
}

/// Ensures timing out or dropping `force_retire()` mid-await never leaves `CentralState::ShuttingDown`
/// permanently wedged (even when `StartGuard` / `ShutdownGuard` yielded ownership to `force_retire`).
#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
struct ForceRetireGuard<'a> {
    central: &'a Central,
    settled_tx: Option<Arc<watch::Sender<bool>>>,
    bleng: Option<Arc<Bleng>>,
    rollback_done: Option<watch::Receiver<RollbackResult>>,
    disposal_done: Option<watch::Receiver<CreatedDisposalResult>>,
    armed: bool,
}

#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
impl Drop for ForceRetireGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let bleng = self.bleng.take();
        let rollback = self.rollback_done.take();
        let disposal = self.disposal_done.take();
        let barrier = if bleng.is_some() || rollback.is_some() || disposal.is_some() {
            spawn_abort_cleanup("bleng-ffi-force-abort", bleng, rollback, disposal)
        } else {
            None
        };
        let error = CentralFfiError::Platform {
            detail: "forced retirement interrupted; cleanup completion is unverified".to_owned(),
        };
        self.central.seal_close_if_open(Some(&error), barrier);
        if let Some(tx) = self.settled_tx.take() {
            let _ = tx.send(true);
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

    #[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
    pub(crate) fn is_retirable_for_hold(&self) -> bool {
        let Ok(guard) = self.inner.lock() else {
            return false;
        };
        guard.is_retirable_for_hold()
    }

    pub(crate) fn cached_close_view(&self) -> Option<ForeignOwnerClose> {
        self.close_view
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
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
        crate::retention::unregister_live_now(self.owner_id);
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
                    let in_flight = Arc::new(Mutex::new(InFlightStart {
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
                crate::retention::unregister_live_now(self.owner_id);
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

#[uniffi::export]
impl Central {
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
            active => {
                crate::retention::unregister_live_now(self.owner_id);
                self.execute_retirement(active).await
            }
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
                crate::retention::unregister_live_now(self.owner_id);
                let _ = self.execute_retirement(active).await;
            }
        }
        self.cached_close_view()
            .unwrap_or_else(ForeignOwnerClose::unavailable)
    }
}

impl Central {
    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, CentralState>, CentralFfiError> {
        self.inner.lock().map_err(|_| CentralFfiError::Platform {
            detail: "central mutex is poisoned".to_owned(),
        })
    }

    /// Host/runtime forced retirement used exclusively by process-level retention teardown
    /// (React Native reload/invalidate, Flutter Hot Restart/detach, Dart NativeFinalizer).
    ///
    /// Unlike caller-facing `shutdown()` (which returns `Busy` during `Starting`/`ShuttingDown`),
    /// `force_retire()` actively aborts and drains any in-flight startup or shutdown even if the
    /// foreign `RustFuture` that initiated it was abandoned by a destroyed Hermes/Dart VM.
    #[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
    pub(crate) async fn force_retire(&self) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        enum ForceAction {
            Normal(RetireTarget),
            AbortStart {
                bleng: Option<Arc<Bleng>>,
                backend: Option<Weak<AssemblyBackend>>,
                rollback_done: Option<watch::Receiver<RollbackResult>>,
                settled_tx: Arc<watch::Sender<bool>>,
            },
            JoinOrDriveShutdown {
                bleng: Option<Arc<Bleng>>,
                backend: Option<Weak<AssemblyBackend>>,
                rollback_done: Option<watch::Receiver<RollbackResult>>,
                disposal_done: Option<watch::Receiver<CreatedDisposalResult>>,
                settled: watch::Receiver<bool>,
                settled_tx: Arc<watch::Sender<bool>>,
            },
        }

        let action = {
            let mut inner = self.lock_inner()?;
            match &*inner {
                CentralState::Created { .. }
                | CentralState::Running { .. }
                | CentralState::Closed { .. } => {
                    ForceAction::Normal(inner.claim_retirement().expect("state is claimable"))
                }
                CentralState::Starting { in_flight } => {
                    let (bleng, backend, rollback_done) = {
                        let mut start = in_flight.lock().unwrap_or_else(|e| e.into_inner());
                        start.force_retired = true;
                        (
                            start.bleng.take(),
                            start.backend.take(),
                            start.rollback_done.clone(),
                        )
                    };
                    let (shutdown_state, settled_tx) = InFlightShutdown::new(
                        bleng.clone(),
                        backend.clone(),
                        rollback_done.clone(),
                        None,
                    );
                    shutdown_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .force_retired = true;
                    *inner = CentralState::ShuttingDown {
                        in_flight: shutdown_state,
                    };
                    ForceAction::AbortStart {
                        bleng,
                        backend,
                        rollback_done,
                        settled_tx,
                    }
                }
                CentralState::ShuttingDown { in_flight } => {
                    let mut active = in_flight.lock().unwrap_or_else(|e| e.into_inner());
                    active.force_retired = true;
                    ForceAction::JoinOrDriveShutdown {
                        bleng: active.bleng.clone(),
                        backend: active.backend.clone(),
                        rollback_done: active.rollback_done.clone(),
                        disposal_done: active.disposal_done.clone(),
                        settled: active.settled.clone(),
                        settled_tx: Arc::clone(&active.settled_tx),
                    }
                }
            }
        };

        match action {
            ForceAction::Normal(RetireTarget::AlreadyClosed {
                error,
                pending_disposal,
            }) => {
                Self::await_pending_disposal(pending_disposal).await;
                error.map_or_else(|| Ok(vec![]), Err)
            }
            ForceAction::Normal(active) => {
                crate::retention::unregister_live_now(self.owner_id);
                self.execute_retirement(active).await
            }
            ForceAction::AbortStart {
                bleng,
                backend,
                rollback_done,
                settled_tx,
            } => {
                crate::retention::unregister_live_now(self.owner_id);
                let mut guard = ForceRetireGuard {
                    central: self,
                    settled_tx: Some(Arc::clone(&settled_tx)),
                    bleng: bleng.clone(),
                    rollback_done: rollback_done.clone(),
                    disposal_done: None,
                    armed: true,
                };
                let owner_cleanup = match bleng {
                    Some(bleng) => match bleng.shutdown().await {
                        Ok(counts) => verify_zero_counts(counts).map(|_| ()),
                        Err(BlengError::Cleanup { error: cleanup }) => {
                            Err(CentralFfiError::RetirementCleanup {
                                primary: "forced startup abort cleanup failed".to_owned(),
                                additional: cleanup.to_string(),
                            })
                        }
                        Err(error) => Err(CentralFfiError::Platform {
                            detail: error.to_string(),
                        }),
                    },
                    None => Ok(()),
                };
                guard.bleng = None;
                let direct_backend_cleanup = backend
                    .and_then(|weak| weak.upgrade())
                    .and_then(|b| b.force_dispose_if_unclaimed());
                let rollback_cleanup = match rollback_done {
                    Some(rx) => Self::await_rollback(rx).await,
                    None => direct_backend_cleanup.unwrap_or(Ok(())),
                };
                guard.rollback_done = None;
                let backend_cleanup =
                    rollback_cleanup.map_err(|detail| CentralFfiError::RetirementCleanup {
                        primary: "forced unattached backend disposal failed".to_owned(),
                        additional: detail,
                    });
                let cleanup_error = owner_cleanup.err().or_else(|| backend_cleanup.err());
                let seal_error =
                    cleanup_error
                        .clone()
                        .unwrap_or_else(|| CentralFfiError::Platform {
                            detail: "startup was interrupted by runtime teardown".to_owned(),
                        });
                guard.armed = false;
                self.seal_close_if_open(Some(&seal_error), None);
                let _ = settled_tx.send(true);
                match cleanup_error {
                    Some(err) => Err(err),
                    None => Ok(vec![]),
                }
            }
            ForceAction::JoinOrDriveShutdown {
                bleng,
                backend,
                rollback_done,
                disposal_done,
                mut settled,
                settled_tx,
            } => {
                crate::retention::unregister_live_now(self.owner_id);
                let mut guard = ForceRetireGuard {
                    central: self,
                    settled_tx: Some(Arc::clone(&settled_tx)),
                    bleng: bleng.clone(),
                    rollback_done: rollback_done.clone(),
                    disposal_done: disposal_done.clone(),
                    armed: true,
                };
                let has_work = bleng.is_some()
                    || backend.is_some()
                    || rollback_done.is_some()
                    || disposal_done.is_some();
                let mut cleanup_error: Option<CentralFfiError> = None;
                if let Some(bleng) = bleng {
                    match bleng.shutdown().await {
                        Ok(counts) => {
                            if let Err(err) = verify_zero_counts(counts) {
                                cleanup_error = Some(err);
                            }
                        }
                        Err(BlengError::Cleanup { error: cleanup }) => {
                            cleanup_error = Some(CentralFfiError::RetirementCleanup {
                                primary: "forced retirement cleanup failed".to_owned(),
                                additional: cleanup.to_string(),
                            });
                        }
                        Err(error) => {
                            cleanup_error = Some(CentralFfiError::Platform {
                                detail: error.to_string(),
                            });
                        }
                    }
                }
                guard.bleng = None;
                let direct_backend_cleanup = backend
                    .and_then(|weak| weak.upgrade())
                    .and_then(|b| b.force_dispose_if_unclaimed());
                let rollback_result = match rollback_done {
                    Some(rx) => Self::await_rollback(rx).await,
                    None => direct_backend_cleanup.unwrap_or(Ok(())),
                };
                guard.rollback_done = None;
                if let Err(detail) = rollback_result {
                    cleanup_error.get_or_insert_with(|| CentralFfiError::RetirementCleanup {
                        primary: "forced unattached backend disposal failed".to_owned(),
                        additional: detail,
                    });
                }
                if let Some(done_rx) = disposal_done {
                    if let Err(err) = Self::await_created_disposal(done_rx).await {
                        cleanup_error.get_or_insert(err);
                    }
                    guard.disposal_done = None;
                } else if !has_work {
                    // Synthetic state with no tracked native barrier: wait briefly for an active
                    // caller to settle before sealing fallback.
                    let _ = tokio::time::timeout(
                        Duration::from_millis(50),
                        settled.wait_for(|done| *done),
                    )
                    .await;
                }
                let already_closed = {
                    let inner = self.lock_inner()?;
                    match &*inner {
                        CentralState::Closed {
                            error,
                            pending_disposal,
                        } => Some((error.clone(), pending_disposal.clone())),
                        _ => None,
                    }
                };
                if let Some((error, pending_disposal)) = already_closed {
                    guard.armed = false;
                    Self::await_pending_disposal(pending_disposal).await;
                    let _ = settled_tx.send(true);
                    return error.map_or_else(|| Ok(vec![]), Err);
                }
                guard.armed = false;
                self.seal_close_if_open(cleanup_error.as_ref(), None);
                let _ = settled_tx.send(true);
                match cleanup_error {
                    Some(err) => Err(err),
                    None => Ok(vec![]),
                }
            }
        }
    }

    async fn execute_retirement(
        &self,
        target: RetireTarget,
    ) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        let (in_flight, settled_tx) = match &target {
            RetireTarget::AlreadyClosed { .. } => unreachable!("handled by caller"),
            RetireTarget::Created {
                in_flight,
                settled_tx,
                ..
            }
            | RetireTarget::Running {
                in_flight,
                settled_tx,
                ..
            } => (Arc::clone(in_flight), Arc::clone(settled_tx)),
        };
        let mut guard = ShutdownGuard {
            central: self,
            in_flight: Arc::clone(&in_flight),
            settled_tx: Some(settled_tx),
            bleng: None,
            disposal_barrier: None,
            armed: true,
        };
        let result = match target {
            RetireTarget::AlreadyClosed { .. } => unreachable!("handled by caller"),
            RetireTarget::Created {
                backend,
                disposal_tx,
                disposal_rx,
                ..
            } => {
                // UniFFI polls `Central`'s async methods without an ambient Tokio runtime, so
                // run unstarted backend disposal on a dedicated OS thread whose watch channel
                // was installed under `self.inner` lock before unlocking.
                guard.disposal_barrier = Some(PendingDisposal::Created(disposal_rx.clone()));
                let disposal_tx = Arc::new(disposal_tx);
                let worker_tx = Arc::clone(&disposal_tx);
                let spawn_result = std::thread::Builder::new()
                    .name("bleng-ffi-dispose".to_owned())
                    .spawn(move || {
                        let outcome = dispose_unstarted(backend.as_ref());
                        drop(backend);
                        let _ = worker_tx.send(Some(outcome));
                    });
                match spawn_result {
                    Ok(_) => Self::await_created_disposal(disposal_rx).await,
                    Err(spawn_err) => {
                        let err = CentralFfiError::Platform {
                            detail: format!("failed to spawn disposal thread: {spawn_err}"),
                        };
                        let _ = disposal_tx.send(Some(Err(err.clone())));
                        guard.disposal_barrier = None;
                        guard.armed = false;
                        let finished = self.finish_shutdown(Err(err));
                        if let Some(tx) = guard.settled_tx.take() {
                            let _ = tx.send(true);
                        }
                        return finished;
                    }
                }
            }
            RetireTarget::Running { bleng, .. } => {
                guard.bleng = Some(Arc::clone(&bleng));
                match bleng.shutdown().await {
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
                }
            }
        };
        guard.armed = false;
        let finished = self.finish_shutdown(result);
        if let Some(tx) = guard.settled_tx.take() {
            let _ = tx.send(true);
        }
        finished
    }

    fn finish_shutdown(
        &self,
        result: Result<Vec<ForeignResourceCount>, CentralFfiError>,
    ) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        self.seal_close(result.as_ref().err());
        result
    }
}

fn dispose_unstarted(
    backend: &dyn BleBackend,
) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
    let disposed = backend.dispose();
    let counts = verify_zero_counts(backend.active_resource_counts());
    match disposed {
        Ok(()) => counts,
        Err(cleanup) => Err(CentralFfiError::RetirementCleanup {
            primary: "unstarted backend disposal failed".to_owned(),
            additional: match counts {
                Ok(_) => cleanup.to_string(),
                Err(remaining) => format!("{cleanup}, {remaining}"),
            },
        }),
    }
}

fn verify_zero_counts(
    counts: impl IntoIterator<Item = (String, u64)>,
) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
    let counts: Vec<ForeignResourceCount> = counts
        .into_iter()
        .map(|(name, count)| ForeignResourceCount { name, count })
        .collect();
    bleng::verify_resource_zero(counts.iter().map(|item| (&item.name, &item.count))).map_err(
        |remaining| CentralFfiError::ResourcesNotZero {
            resources: remaining
                .into_iter()
                .map(|(name, count)| ForeignResourceCount { name, count })
                .collect(),
        },
    )?;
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
