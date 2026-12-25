//! Cooperative and forced retirement execution for [`Central`].

use std::sync::{Arc, Weak};
use std::time::Duration;

use bleng::{Bleng, BlengError};
use tokio::sync::watch;

use super::rollback::{
    AssemblyBackend, ForceRetireGuard, ShutdownGuard, dispose_unstarted, verify_zero_counts,
};
use super::state::{
    CentralState, CreatedDisposalResult, InFlightShutdown, PendingDisposal, RetireTarget,
    RollbackResult,
};
use super::{Central, CentralFfiError, ForeignResourceCount};

impl Central {
    pub(super) async fn shutdown_bleng(
        bleng: &Bleng,
        cleanup_primary: &str,
    ) -> Result<Vec<ForeignResourceCount>, CentralFfiError> {
        match bleng.shutdown().await {
            Ok(counts) => verify_zero_counts(counts),
            Err(BlengError::Cleanup { error: cleanup }) => {
                Err(CentralFfiError::RetirementCleanup {
                    primary: cleanup_primary.to_owned(),
                    additional: cleanup.to_string(),
                })
            }
            Err(error) => Err(CentralFfiError::Platform {
                detail: error.to_string(),
            }),
        }
    }

    pub(super) async fn drain_unclaimed_backend(
        backend: Option<Weak<AssemblyBackend>>,
        rollback_done: Option<watch::Receiver<RollbackResult>>,
    ) -> Result<(), CentralFfiError> {
        if let Some(assembly_backend) = backend.and_then(|weak| weak.upgrade()) {
            assembly_backend.trigger_rollback();
        }
        let result = match rollback_done {
            Some(rx) => Self::await_rollback(rx).await,
            None => Ok(()),
        };
        result.map_err(|detail| CentralFfiError::RetirementCleanup {
            primary: "forced unattached backend disposal failed".to_owned(),
            additional: detail,
        })
    }

    /// Host/runtime forced retirement used exclusively by process-level retention teardown
    /// (React Native reload/invalidate, Flutter Hot Restart/detach, Dart NativeFinalizer).
    ///
    /// Unlike caller-facing `shutdown()` (which returns `Busy` during `Starting`/`ShuttingDown`),
    /// `force_retire()` actively aborts and drains any in-flight startup or shutdown even if the
    /// foreign `RustFuture` that initiated it was abandoned by a destroyed Hermes/Dart VM.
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
            ForceAction::Normal(active) => self.execute_retirement(active).await,
            ForceAction::AbortStart {
                bleng,
                backend,
                rollback_done,
                settled_tx,
            } => {
                let mut guard = ForceRetireGuard {
                    central: self,
                    settled_tx: Some(Arc::clone(&settled_tx)),
                    bleng: bleng.clone(),
                    backend: backend.clone(),
                    rollback_done: rollback_done.clone(),
                    disposal_done: None,
                    armed: true,
                };
                let owner_cleanup = match bleng {
                    Some(bleng) => {
                        Self::shutdown_bleng(&bleng, "forced startup abort cleanup failed")
                            .await
                            .map(|_| ())
                    }
                    None => Ok(()),
                };
                guard.bleng = None;
                let backend_cleanup = Self::drain_unclaimed_backend(backend, rollback_done).await;
                guard.backend = None;
                guard.rollback_done = None;
                let cleanup_error = owner_cleanup.err().or_else(|| backend_cleanup.err());
                guard.armed = false;
                self.seal_close_if_open(cleanup_error.as_ref(), None);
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
                let mut guard = ForceRetireGuard {
                    central: self,
                    settled_tx: Some(Arc::clone(&settled_tx)),
                    bleng: bleng.clone(),
                    backend: backend.clone(),
                    rollback_done: rollback_done.clone(),
                    disposal_done: disposal_done.clone(),
                    armed: true,
                };
                let has_work = bleng.is_some()
                    || backend.is_some()
                    || rollback_done.is_some()
                    || disposal_done.is_some();
                let mut cleanup_error: Option<CentralFfiError> = None;
                if let Some(bleng) = bleng
                    && let Err(err) =
                        Self::shutdown_bleng(&bleng, "forced retirement cleanup failed").await
                {
                    cleanup_error = Some(err);
                }
                guard.bleng = None;
                if let Err(err) = Self::drain_unclaimed_backend(backend, rollback_done).await {
                    cleanup_error.get_or_insert(err);
                }
                guard.backend = None;
                guard.rollback_done = None;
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

    pub(super) async fn execute_retirement(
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
                let owner_id = self.owner_id;
                let spawn_result = std::thread::Builder::new()
                    .name("bleng-ffi-dispose".to_owned())
                    .spawn(move || {
                        let outcome = dispose_unstarted(backend.as_ref());
                        drop(backend);
                        let _ = worker_tx.send(Some(outcome));
                        crate::retention::unregister_live_now(owner_id);
                    });
                match spawn_result {
                    Ok(_) => {
                        // Drop our extra sender reference so the worker owns the sole sender; if
                        // `dispose_unstarted` panics, `disposal_rx` closes instead of deadlocking.
                        drop(disposal_tx);
                        Self::await_created_disposal(disposal_rx).await
                    }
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
                Self::shutdown_bleng(&bleng, "owner retirement cleanup failed").await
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
