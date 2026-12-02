//! Native platform session: a session over an in-process `BleBackend`.
//!
//! [`PlatformOwnerSession`](crate::PlatformOwnerSession) is the seam the supervisor uses to talk to
//! a platform. A foreign host implements it in its own language; a host whose backend is Rust uses
//! [`NativeSessionFactory`] instead, so the session — including the task that drains the owner's
//! public event stream — runs in Rust and no object crosses a language boundary.
//!
//! Two backend sources, because two kinds of host exist:
//!
//! * [`NativeSessionFactory::from_backend`] takes a backend the caller already built. That is the
//!   desktop host: one backend, one owner, and a second `create` is refused rather than silently
//!   producing a different radio behind the same owner identity.
//! * [`NativeSessionFactory::from_constructor`] builds a backend per owner generation. That is a
//!   mobile image, whose platform crate can construct its own backend and whose recovery policy
//!   needs a **new** instance for a fresh owner (the retired one's native state is gone).

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use blehub::{BleBackend, BleHubError};
use bleng::{Bleng, BlengError};

use crate::{
    PlatformActionResult, PlatformOwnerSession, PlatformOwnerSessionFactory,
    PlatformRecoveryAction, RecoveryContext, ResourceSnapshot, SessionObservationProjection,
    SupervisorError,
};

type PlatformFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, SupervisorError>> + Send + 'a>>;
type ReaderTask = std::thread::JoinHandle<Result<(), SupervisorError>>;

/// Idle window for one public-stream read. Reaching it is not an error and does not end the
/// reader; only owner shutdown does.
const READ_TIMEOUT_MS: u64 = 5000;

/// The one synthetic native-resource name this session reports. The session owns no native
/// handles beyond the reader task, so retirement must observe zero.
const RESOURCE_NAME: &str = "callbacks";

fn platform_error(detail: impl Into<String>) -> SupervisorError {
    SupervisorError::Platform {
        detail: detail.into(),
    }
}

/// Where a native owner's backend comes from.
enum BackendSource {
    Owned(Mutex<Option<Arc<dyn BleBackend>>>),
    Constructor(Arc<dyn Fn() -> Result<Arc<dyn BleBackend>, BleHubError> + Send + Sync>),
}

struct OwnerSession {
    context: RecoveryContext,
    backend: Arc<dyn BleBackend>,
    reader: Arc<Mutex<Option<ReaderTask>>>,
}

impl OwnerSession {
    fn new(context: RecoveryContext, backend: Arc<dyn BleBackend>) -> Self {
        Self {
            context,
            backend,
            reader: Arc::new(Mutex::new(None)),
        }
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
        // A thread this session owns, not a task: the supervisor's `start`/retirement can run on a
        // foreign async executor that has no tokio runtime to spawn on (`tokio::spawn` there fails
        // with "no reactor running"). The owner's own worker drives `next_event`, so the reader
        // only needs a runtime to block on — a current-thread one of its own.
        *slot = Some(
            std::thread::Builder::new()
                .name("bleng-event-reader".to_owned())
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()
                        .map_err(|error| {
                            platform_error(format!(
                                "cannot start the event-reader runtime: {error}"
                            ))
                        })?;
                    runtime.block_on(drive_event_reader(owner, projection))
                })
                .map_err(|error| {
                    platform_error(format!("cannot start the event-reader thread: {error}"))
                })?,
        );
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
                // Joined, not awaited: the owner has already closed by the time a retirement asks
                // for this, and that close is what ends the reader.
                handle
                    .join()
                    .map_err(|_| platform_error("the event-reader thread panicked"))??;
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

/// Creates native platform sessions for Rust-supervised owner generations.
pub struct NativeSessionFactory {
    source: BackendSource,
    required: BTreeSet<String>,
}

impl NativeSessionFactory {
    /// One backend, one owner: the desktop host's shape.
    ///
    /// The backend is moved into the first session and no further session can be created, which is
    /// what makes `allow_fresh_owner` a refusal rather than a silent second backend.
    pub fn from_backend(backend: Arc<dyn BleBackend>) -> Self {
        Self {
            source: BackendSource::Owned(Mutex::new(Some(backend))),
            required: [RESOURCE_NAME.to_owned()].into_iter().collect(),
        }
    }

    /// A new backend per owner generation: a mobile image's shape.
    ///
    /// `make` must build a backend that is ready to receive commands, because the supervisor calls
    /// it while assembling the owner. Its error becomes the session's creation failure, with the
    /// platform's own message kept.
    pub fn from_constructor(
        make: impl Fn() -> Result<Arc<dyn BleBackend>, BleHubError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: BackendSource::Constructor(Arc::new(make)),
            required: [RESOURCE_NAME.to_owned()].into_iter().collect(),
        }
    }
}

impl PlatformOwnerSessionFactory for NativeSessionFactory {
    fn required_zero_resource_names(&self) -> BTreeSet<String> {
        self.required.clone()
    }

    fn create(
        &self,
        requested: &RecoveryContext,
    ) -> Result<Box<dyn PlatformOwnerSession>, SupervisorError> {
        let backend = match &self.source {
            BackendSource::Owned(slot) => {
                let mut slot = slot
                    .lock()
                    .map_err(|_| platform_error("the backend slot was poisoned"))?;
                slot.take().ok_or_else(|| {
                    platform_error(
                        "this host can only create the initial owner; fresh-owner recovery is not \
                         wired for an owned backend",
                    )
                })?
            }
            BackendSource::Constructor(make) => {
                make().map_err(|error| platform_error(error.to_string()))?
            }
        };
        Ok(Box::new(OwnerSession::new(requested.clone(), backend)))
    }
}

/// Drains the owner's public event stream into the supervisor projection.
///
/// An idle window (`Timeout`) is not an error; the reader keeps waiting until the owner closes.
/// Only a fault or an unexpected BLeng error ends it with failure.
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

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
