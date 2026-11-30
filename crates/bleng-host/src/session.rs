//! Native platform session for a host.
//!
//! `SessionSupervisor` owns recovery, assembly and shutdown; the platform half is
//! this session. On macOS the backend is the Swift `AppleBleBackend` (linked by
//! `apple.rs`); a mobile host supplies its own `BleBackend` through
//! `Host::assemble_with`. The session itself only needs a `BleBackend` and a task that
//! drains the owner's public event stream into the supervisor projection, so it is
//! identical for the fake backend and a real one.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use blehub::BleBackend;
use bleng::{Bleng, BlengError};
use bleng_supervisor::{
    PlatformActionResult, PlatformOwnerSession, PlatformOwnerSessionFactory,
    PlatformRecoveryAction, RecoveryContext, ResourceSnapshot, SessionObservationProjection,
    SupervisorError,
};
use tokio::task::JoinHandle;

type PlatformFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, SupervisorError>> + Send + 'a>>;
type ReaderTask = JoinHandle<Result<(), SupervisorError>>;

/// Idle window for one public-stream read. Reaching it is not an error and does
/// not end the reader; only owner shutdown does.
const READ_TIMEOUT_MS: u64 = 5000;

/// The one synthetic native-resource name this session reports. The session owns
/// no native handles beyond the reader task, so retirement must observe zero.
const RESOURCE_NAME: &str = "callbacks";

fn platform_error(detail: impl Into<String>) -> SupervisorError {
    SupervisorError::Platform {
        detail: detail.into(),
    }
}

pub(crate) struct OwnerSession {
    context: RecoveryContext,
    backend: Arc<dyn BleBackend>,
    reader: Arc<Mutex<Option<ReaderTask>>>,
}

impl OwnerSession {
    pub(crate) fn new(context: RecoveryContext, backend: Arc<dyn BleBackend>) -> Self {
        Self {
            context,
            backend,
            reader: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn context(&self) -> &RecoveryContext {
        &self.context
    }
}

impl PlatformOwnerSession for OwnerSession {
    fn context(&self) -> &RecoveryContext {
        &self.context
    }

    fn backend(&self) -> Arc<dyn BleBackend> {
        Arc::clone(&self.backend)
    }

    fn dispose_unassembled(&self) -> Result<(), SupervisorError> {
        self.backend
            .dispose()
            .map_err(|error| platform_error(error.to_string()))
    }

    fn start_event_reader(
        &self,
        owner: Arc<Bleng>,
        projection: Arc<SessionObservationProjection>,
    ) -> Result<(), SupervisorError> {
        let mut slot = self
            .reader
            .lock()
            .map_err(|_| platform_error("the event-reader slot was poisoned"))?;
        if slot.is_some() {
            return Err(platform_error("the event reader was already started"));
        }
        *slot = Some(tokio::spawn(drive_event_reader(owner, projection)));
        Ok(())
    }

    fn wait_event_reader_drained(&self) -> PlatformFuture<'_, ()> {
        Box::pin(async move {
            let handle = {
                let mut guard = self
                    .reader
                    .lock()
                    .map_err(|_| platform_error("the event-reader slot was poisoned"))?;
                guard.take()
            };
            if let Some(handle) = handle {
                handle.await.map_err(|error| {
                    platform_error(format!("the event reader failed to join: {error}"))
                })??;
            }
            Ok(())
        })
    }

    fn resource_counts(&self) -> PlatformFuture<'_, ResourceSnapshot> {
        Box::pin(async move { Ok([(RESOURCE_NAME.to_owned(), 0u64)].into_iter().collect()) })
    }

    fn execute_recovery_action(
        &self,
        _sequence: u64,
        action: PlatformRecoveryAction,
    ) -> PlatformFuture<'_, PlatformActionResult> {
        Box::pin(async move {
            Err(platform_error(format!(
                "the host has no platform recovery action for {action:?}"
            )))
        })
    }
}

/// One-shot factory: the host assembles exactly one owner. A recovery
/// fresh-owner transition would need a new backend and is intentionally refused
/// until that policy is wired.
pub(crate) struct OwnerSessionFactory {
    session: Mutex<Option<OwnerSession>>,
}

impl OwnerSessionFactory {
    pub(crate) fn new(session: OwnerSession) -> Self {
        Self {
            session: Mutex::new(Some(session)),
        }
    }
}

impl PlatformOwnerSessionFactory for OwnerSessionFactory {
    fn required_zero_resource_names(&self) -> BTreeSet<String> {
        [RESOURCE_NAME.to_owned()].into_iter().collect()
    }

    fn create(
        &self,
        requested: &RecoveryContext,
    ) -> Result<Box<dyn PlatformOwnerSession>, SupervisorError> {
        let session = self
            .session
            .lock()
            .map_err(|_| platform_error("the session slot was poisoned"))?
            .take()
            .ok_or_else(|| {
                platform_error(
                    "the factory can only create the initial owner; fresh-owner recovery is not wired",
                )
            })?;
        if session.context() != requested {
            return Err(platform_error(
                "the requested owner context does not match the session",
            ));
        }
        Ok(Box::new(session))
    }
}

/// Drains the owner's public event stream into the supervisor projection.
///
/// An idle window (`Timeout`) is not an error; the reader keeps waiting until the
/// owner closes. Only a fault or an unexpected BLeng error ends it with failure.
async fn drive_event_reader(
    owner: Arc<Bleng>,
    projection: Arc<SessionObservationProjection>,
) -> Result<(), SupervisorError> {
    loop {
        match owner.next_event(READ_TIMEOUT_MS).await {
            Ok(Some(event)) => {
                let _ = projection.project(event);
            }
            Ok(None) | Err(BlengError::Closed) => return Ok(()),
            Err(BlengError::Timeout) => continue,
            Err(error) => {
                return Err(platform_error(format!(
                    "the event reader stopped on a BLeng error: {error}"
                )));
            }
        }
    }
}
