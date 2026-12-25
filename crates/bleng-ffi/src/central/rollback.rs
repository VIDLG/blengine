//! Assembly rollback, RAII abort guards, and unstarted backend disposal for [`Central`].

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use bleng::Bleng;
use bleng_core::{
    BackendCapabilities, BackendError, BackendEventIngressHandle, BleBackend, BleCommand,
    CancelOperationRequest, CancelOutcome, CommandDispatchError,
};
use tokio::sync::watch;

use super::state::{
    CreatedDisposalResult, InFlightShutdown, InFlightStart, PendingDisposal, RollbackResult,
    ShutdownInFlightHandle,
};
use super::{Central, CentralFfiError, ForeignResourceCount};

/// Only for the fresh, single-owner backend of a Central. The assembly worker can
/// outlive both the start future and shutdown, so it must carry the rollback right.
pub(super) struct AssemblyBackend {
    pub(super) backend: Arc<dyn BleBackend>,
    pub(super) rollback: Mutex<Option<watch::Sender<RollbackResult>>>,
}

impl Drop for AssemblyBackend {
    fn drop(&mut self) {
        self.trigger_rollback();
    }
}

impl AssemblyBackend {
    /// Claims and offloads disposal of the underlying backend onto a dedicated worker thread if
    /// `BackendGate::new` never claimed it via [`BleBackend::capabilities`]. Non-blocking on the
    /// normal path so `force_retire()` stays cancellable by `SHUTDOWN_BUDGET` even if `dispose()`
    /// stalls.
    pub(super) fn trigger_rollback(&self) {
        self.rollback_with(|job| {
            std::thread::Builder::new()
                .name("bleng-ffi-start-dispose".to_owned())
                .spawn(job)
                .map(drop)
        });
    }

    pub(super) fn rollback_with(
        &self,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    ) {
        let Some(tx) = self
            .rollback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        else {
            return;
        };
        // The last reference may drop on a runtime worker. Keep the cleanup right
        // until thread creation succeeds, even if the start future has gone away.
        let backend = Arc::clone(&self.backend);
        let state = Arc::new(Mutex::new(Some((backend, tx))));
        let dispose = move || {
            let Some((backend, tx)) = state.lock().unwrap_or_else(|e| e.into_inner()).take() else {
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
        if let Some(tx) = self
            .rollback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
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
pub(super) struct StartGuard<'a> {
    pub(super) central: &'a Central,
    pub(super) in_flight: Arc<Mutex<InFlightStart>>,
    pub(super) shutdown_in_flight: Option<ShutdownInFlightHandle>,
    /// Present once `Bleng::new()` succeeded so mid-await cancellation still drives `bleng.shutdown()`.
    pub(super) bleng: Option<Arc<Bleng>>,
    /// Present until unattached backend disposal settles, so cancellation awaits its completion too.
    pub(super) rollback: Option<watch::Receiver<RollbackResult>>,
    /// Keep a known startup error if the caller drops the future during rollback.
    pub(super) rollback_primary: Option<String>,
    pub(super) armed: bool,
}

fn spawn_abort_cleanup(
    thread_name: &str,
    owner_id: u64,
    bleng: Option<Arc<Bleng>>,
    backend: Option<Weak<AssemblyBackend>>,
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
                    if let Some(assembly_backend) = backend.and_then(|weak| weak.upgrade()) {
                        assembly_backend.trigger_rollback();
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
            crate::retention::unregister_live_now(owner_id);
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
        let backend = self
            .in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .backend
            .clone();
        let rollback = self.rollback.take();
        let barrier = if bleng.is_some() || backend.is_some() || rollback.is_some() {
            spawn_abort_cleanup(
                "bleng-ffi-start-abort",
                self.central.owner_id,
                bleng,
                backend,
                rollback,
                None,
            )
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
pub(super) struct ShutdownGuard<'a> {
    pub(super) central: &'a Central,
    pub(super) in_flight: Arc<Mutex<InFlightShutdown>>,
    pub(super) settled_tx: Option<Arc<watch::Sender<bool>>>,
    pub(super) bleng: Option<Arc<Bleng>>,
    pub(super) disposal_barrier: Option<PendingDisposal>,
    pub(super) armed: bool,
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
                spawn_abort_cleanup(
                    "bleng-ffi-shutdown-abort",
                    self.central.owner_id,
                    Some(bleng),
                    None,
                    None,
                    None,
                )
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
pub(super) struct ForceRetireGuard<'a> {
    pub(super) central: &'a Central,
    pub(super) settled_tx: Option<Arc<watch::Sender<bool>>>,
    pub(super) bleng: Option<Arc<Bleng>>,
    pub(super) backend: Option<Weak<AssemblyBackend>>,
    pub(super) rollback_done: Option<watch::Receiver<RollbackResult>>,
    pub(super) disposal_done: Option<watch::Receiver<CreatedDisposalResult>>,
    pub(super) armed: bool,
}

impl Drop for ForceRetireGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let bleng = self.bleng.take();
        let backend = self.backend.take();
        let rollback = self.rollback_done.take();
        let disposal = self.disposal_done.take();
        let barrier =
            if bleng.is_some() || backend.is_some() || rollback.is_some() || disposal.is_some() {
                spawn_abort_cleanup(
                    "bleng-ffi-force-abort",
                    self.central.owner_id,
                    bleng,
                    backend,
                    rollback,
                    disposal,
                )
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

pub(super) fn dispose_unstarted(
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

pub(super) fn verify_zero_counts(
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
