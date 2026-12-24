//! Local daemon for the desktop host: one shared, carrier-agnostic session loop.
//!
//! One `bleng-desktop serve` process owns one [`bleng::Bleng`] and one backend. Clients arrive from any
//! enabled carrier and share the same typed protocol and lease state:
//!
//! - Unix domain socket: **length-prefixed JSON frames** (a `u32` big-endian
//!   length followed by one UTF-8 JSON object).
//! - Loopback WebSocket (see `crate::http`): one JSON object per text message.
//!
//! A `Hello` handshake declares the protocol version and returns the daemon's
//! contract version and capabilities. Bytes on the wire are identical; only the
//! framing differs.
//!
//! Several clients may be connected at once. The physical scan is a backend-level
//! singleton owned by one client lease, and other leases may observe it.
//!
//! Two-phase contract: `ScanStarted` / `Watching` mean the command was accepted;
//! advertisements and the terminal arrive as later `Event` / `ScanDone` frames,
//! never as the acknowledgement.
//!
//! Lease/grace/reattach: a client identity is established with `Hello`. An abrupt
//! disconnect puts its lease into a grace window; a reconnect with the same id
//! inside the window reattaches (including scan ownership and observation). When
//! grace expires for a scan owner, the daemon stops that scan. A client whose
//! bounded queue overflows is evicted fail-closed.
//!
//! # In this module
//!
//! | File | Owns |
//! |---|---|
//! | `mod.rs` (this file) | `Daemon` and its state, `new`, the carrier entry points, the wire helpers, the frame codec glue |
//! | `dispatch.rs` | exhaustive request routing and failure projection |
//! | `connection.rs`, `subscription.rs` | resource handoff, publication and late cleanup |
//! | `gatt.rs`, `link.rs`, `devices.rs` | attribute I/O, link operations and device inventory |
//! | `operation.rs` | foreground cancellation slot |
//! | `session.rs` | one carrier session: the read loop, out-of-band `cancel`, `hello`, reattach |
//! | `scan.rs` | start/watch/stop, broadcast, eviction, overflow |
//! | `leases.rs` | what a lease owns, its bounded queue, connection/subscription bookkeeping, teardown |

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use axum::extract::ws::WebSocket;
use bleng::lanes::{
    AdapterDelivery, ConnectionLane, LaneSubmissionError, NotificationDelivery, NotificationEvent,
    ScanEvent, ScanHandoff,
};
use bleng::{BackendChoice, Bleng, BlengError, ProviderError, ResourceSnapshot};
use bleng_core::{
    AdapterSnapshot, AdvertisementObservation, BackendCapabilities, BackendError, BleBackend,
    ConnectionId, GattCharacteristicId, GattDescriptorId, GattSessionId, MAX_OPERATION_TIMEOUT_MS,
    MtuInfo, OperationFailure, PeripheralId, PhyInfo, ScanOptions, ScanSessionId, SubscriptionId,
};
use futures_util::{Stream, StreamExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_util::codec::Framed;

use crate::frame::ServerCodec;
use crate::protocol::{
    AdoptSource, CancelOutcome, ClientRequest, ErrorCategory, OperationKind, PROTOCOL_VERSION,
    ScanState, ServerFrame, Subscription, WireManufacturerData, WireServiceData, base64_decode,
    base64_encode, canonical_uuids, parse_id,
};

mod connection;
mod devices;
mod dispatch;
mod gatt;
mod leases;
mod link;
mod operation;
mod scan;
mod session;
mod subscription;
mod transport;
#[cfg(unix)]
mod unix;
#[cfg(not(unix))]
mod unix {
    use std::path::Path;
    use std::sync::Arc;

    use super::transport::{AbortTaskOnDrop, FileCleanup};
    use super::{Daemon, ServeError};

    pub(super) async fn start_uds(
        _daemon: Arc<Daemon>,
        _path: &Path,
    ) -> Result<(FileCleanup, AbortTaskOnDrop<Result<(), ServeError>>), ServeError> {
        Err(ServeError::Socket(
            "Unix domain sockets are only supported on Unix platforms".to_owned(),
        ))
    }
}

pub(crate) use transport::CloseFlag;
use transport::{AbortTaskOnDrop, write_framed, write_ws, ws_requests};
pub use transport::{
    HttpOptions, serve_config, serve_config_with_dashboard, serve_config_with_ready,
    serve_config_with_ready_and_shutdown, serve_stdio,
};
#[cfg(unix)]
pub use unix::{probe_owner, serve, serve_once, serve_once_with_options, serve_with};

use dispatch::{RequestError, SessionContext, resolve_timeout};

use operation::{InFlightOperation, OperationSlot};

const OPERATION_TIMEOUT_MS: u64 = 10_000;
const BOND_TIMEOUT_MS: u64 = 60_000;
const AUTO_CONNECT_TIMEOUT_MS: u64 = 86_400_000;
const MAX_SCAN_MILLIS: u64 = 86_400_000;
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT_SESSIONS: usize = 64;
const MAX_TOTAL_LEASES: usize = 128;
const MAX_AUTO_CONNECTS_PER_LEASE: usize = 16;
#[cfg(unix)]
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(50);
const MAX_CLIENT_ID_LEN: usize = 64;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const FLUSH_TIMEOUT: Duration = Duration::from_secs(2);
/// Requests a client may queue while one operation is in flight. The socket buffer already
/// queued them implicitly; this makes the bound explicit and refuses instead of growing.
const MAX_PENDING_REQUESTS: usize = 64;

/// Bound carrier endpoints announced once listeners are ready.
#[derive(Clone, Debug, Default)]
pub struct ServeAnnouncement {
    pub uds: Option<PathBuf>,
    pub http_origin: Option<String>,
    pub http_open_url: Option<String>,
    pub token_file: Option<PathBuf>,
}

/// One hashed dashboard file: its content type and its bytes.
pub type DashboardAsset = (&'static str, &'static [u8]);

/// The lookup a caller supplies: one path to one file, or `None` for a 404.
pub type DashboardLookup = fn(&str) -> Option<DashboardAsset>;

/// Where the daemon's one owner comes from.
///
/// `Production` names a backend `bleng::provider` can build directly (`BackendChoice::Apple` on macOS).
/// `Backend` is one the caller built: the in-memory double the samples and tests use, a device-lab
/// backend, or a platform stack a foreign host assembled. The daemon needs only the backend and
/// the label a report names — it never asks whether the radio is real, and it never carries a test
/// double of its own.
#[derive(Clone)]
pub enum OwnerSource {
    Production(BackendChoice),
    Backend(Arc<dyn BleBackend>, &'static str),
}

impl OwnerSource {
    /// A backend the caller built. `label` is the recovery identity (`fake`, `apple`, `android`).
    pub fn backend(backend: Arc<dyn BleBackend>, label: &'static str) -> Self {
        Self::Backend(backend, label)
    }

    /// The label this daemon reports and records in its recovery identity.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Production(choice) => choice.label(),
            Self::Backend(_, label) => label,
        }
    }

    async fn assemble(self) -> Result<(Arc<Bleng>, BackendCapabilities), ServeError> {
        let backend = match self {
            Self::Production(choice) => bleng::provider::backend(choice)?,
            Self::Backend(backend, _) => backend,
        };
        let (bleng, _) = Bleng::open(backend, Duration::from_secs(10)).await?;
        let Some(capabilities) = bleng.capabilities() else {
            let error = ServeError::Capabilities(BackendError::BackendAssembly {
                detail: "an opened owner reported no backend capabilities".to_owned(),
            });
            return with_shutdown(Err(error), bleng.shutdown_checked().await);
        };
        Ok((bleng, capabilities))
    }
}

/// The static files a front end wants the browser carrier to serve at `/`.
///
/// The library embeds no UI of its own: a caller (the sample CLI) generates this table
/// from its own dashboard build and passes it in. `None` serves a built-in placeholder
/// page that only explains how to build one, so a daemon without a front end still starts
/// and `/ws` still works.
#[derive(Clone, Copy, Debug)]
pub struct DashboardAssets {
    /// The root document.
    pub index: fn() -> &'static [u8],
    /// One hashed file, as `(content type, bytes)`.
    pub lookup: DashboardLookup,
}

/// Tunables for one daemon. Tests use a short grace window.
#[derive(Clone, Copy, Debug)]
pub struct ServeOptions {
    pub grace: Duration,
    pub queue_capacity: usize,
    /// One compact stderr line per lifecycle fact (client, scan, connection). Payloads and
    /// values are never logged: this exists to answer "what did the daemon see?" on a real
    /// problem, not to record traffic.
    pub verbose: bool,
}

impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            grace: Duration::from_secs(15),
            queue_capacity: 256,
            verbose: false,
        }
    }
}

#[derive(Debug)]
pub enum ServeError {
    Io(std::io::Error),
    Provider(ProviderError),
    Capabilities(BackendError),
    Bleng(BlengError),
    AdapterSubmission(LaneSubmissionError),
    Socket(String),
}

impl std::fmt::Display for ServeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Provider(error) => write!(formatter, "{error}"),
            Self::Capabilities(error) => write!(formatter, "capabilities query failed: {error}"),
            Self::Bleng(error) => write!(formatter, "Bleng: {error}"),
            Self::AdapterSubmission(error) => write!(formatter, "adapter observation: {error}"),
            Self::Socket(detail) => write!(formatter, "{detail}"),
        }
    }
}

impl std::error::Error for ServeError {}

impl From<std::io::Error> for ServeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ProviderError> for ServeError {
    fn from(error: ProviderError) -> Self {
        Self::Provider(error)
    }
}

impl From<BlengError> for ServeError {
    fn from(error: BlengError) -> Self {
        Self::Bleng(error)
    }
}

fn with_shutdown<T>(
    result: Result<T, ServeError>,
    shutdown: Result<ResourceSnapshot, BlengError>,
) -> Result<T, ServeError> {
    match (result, shutdown) {
        (result, Ok(_)) => result,
        (Ok(_), Err(error)) => Err(error.into()),
        (Err(primary), Err(cleanup)) => Err(ServeError::Socket(format!(
            "{primary}; host shutdown also failed: {cleanup}"
        ))),
    }
}

enum Control {
    Continue,
    Quit,
    Close,
    Abrupt,
}

enum Exit {
    Quit,
    Protocol,
    Abrupt,
    Shutdown,
}

enum LeaseSend {
    Sent,
    Overflowed,
    /// The lease exists but its connection is in grace; skip this value and keep
    /// pumping so a reattach resumes delivery.
    Unavailable,
    Gone,
}

enum SubscriptionRecord {
    Recorded(LeaseSend),
    /// The connection already ended and left the lease before `Subscribed` could be enqueued.
    ConnectionClosed,
}

struct Lease {
    sender: mpsc::Sender<ServerFrame>,
    close: Arc<CloseFlag>,
    /// Monotonic lease identity preserved across `reattach` and unique across newly created leases.
    lease_id: u64,
    /// Monotonic token uniquely identifying the currently attached carrier session.
    session_token: u64,
    /// True only once `ServerFrame::Hello` has been enqueued for the currently attached session.
    hello_completed: bool,
    observing: bool,
    owner: bool,
    /// None while attached; otherwise the start of the current carrier's grace window.
    grace_since: Option<tokio::time::Instant>,
    connections: HashMap<u64, LeaseConnection>,
    /// Subscriptions this lease enabled, by subscription id.
    subscriptions: HashMap<u64, LeaseSubscription>,
    /// Pending background `auto_connect` operations (keyed by monotonic id) so they never
    /// head-of-line block the client session and are cancelled cleanly on `cancel` or teardown.
    auto_connects: HashMap<u64, InFlightOperation>,
}

impl Lease {
    fn connected(&self) -> bool {
        self.grace_since.is_none()
    }

    pub(super) fn public_label(&self) -> String {
        format!("lease-{}", self.lease_id)
    }
}

#[derive(Default)]
struct LeaseConnection {
    /// A foreground change gets first claim on the end of the link or its old database.
    change: Arc<tokio::sync::Mutex<()>>,
    gatt: tokio::sync::watch::Sender<Option<(GattSessionId, bleng::lanes::GattSessionValidity)>>,
}

struct LeaseSubscription {
    target: Attribute,
    delivery: Arc<NotificationDelivery>,
}

#[derive(Clone, Copy)]
struct Attribute {
    connection: u64,
    session: u64,
    characteristic: u64,
}

/// Native resources to release after a lease is gone: cancel pending background auto-connects,
/// disable its subscriptions first (they need the link), then disconnect its connections.
#[derive(Default)]
struct Teardown {
    connections: Vec<u64>,
    subscriptions: Vec<(u64, u64, u64)>,
    auto_connects: Vec<InFlightOperation>,
}

struct ActiveScan {
    session: ScanSessionId,
    owner: String,
    owner_lease_id: u64,
    owner_label: String,
    stop_requested: Arc<std::sync::atomic::AtomicBool>,
    stop_trigger: Arc<tokio::sync::Notify>,
    done: tokio::sync::watch::Receiver<bool>,
}

impl ActiveScan {
    fn new(
        session: ScanSessionId,
        owner: String,
        owner_lease_id: u64,
        owner_label: String,
    ) -> (
        Self,
        Arc<std::sync::atomic::AtomicBool>,
        Arc<tokio::sync::Notify>,
        tokio::sync::watch::Sender<bool>,
    ) {
        let stop_requested = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_trigger = Arc::new(tokio::sync::Notify::new());
        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        (
            Self {
                session,
                owner,
                owner_lease_id,
                owner_label,
                stop_requested: Arc::clone(&stop_requested),
                stop_trigger: Arc::clone(&stop_trigger),
                done: done_rx,
            },
            stop_requested,
            stop_trigger,
            done_tx,
        )
    }
}

#[derive(Default)]
struct TrackedTasks {
    closed: bool,
    handles: Vec<tokio::task::AbortHandle>,
}

#[derive(Default)]
struct DaemonState {
    leases: HashMap<String, Lease>,
    scan: Option<ActiveScan>,
    /// The latest adapter snapshot; `hello` reports it and every change is pushed.
    adapter: Option<AdapterSnapshot>,
    next_lease_id: u64,
    next_session_token: u64,
    next_auto_connect_id: u64,
}

pub(crate) struct Daemon {
    bleng: Arc<Bleng>,
    capabilities: BackendCapabilities,
    state: StdMutex<DaemonState>,
    options: ServeOptions,
    session_permits: Arc<Semaphore>,
    shutdown: Arc<CloseFlag>,
    grace_changed: tokio::sync::Notify,
    tasks: StdMutex<TrackedTasks>,
}

impl Daemon {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, DaemonState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn try_acquire_session(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.session_permits).try_acquire_owned().ok()
    }

    pub(crate) fn shutdown_flag(&self) -> Arc<CloseFlag> {
        Arc::clone(&self.shutdown)
    }

    pub(super) fn is_shutting_down(&self) -> bool {
        self.shutdown.is_closed()
    }

    pub(super) async fn wait_shutdown(&self) {
        self.shutdown.wait().await;
    }

    pub(crate) fn begin_shutdown(&self) {
        self.shutdown.signal();
        let state = self.lock_state();
        for lease in state.leases.values() {
            lease.close.signal();
        }
    }

    pub(super) fn spawn_tracked<F>(&self, future: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.spawn_tracked_on(&tokio::runtime::Handle::current(), future);
    }

    pub(super) fn spawn_tracked_on<F>(&self, runtime: &tokio::runtime::Handle, future: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let mut tasks = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if tasks.closed || self.is_shutting_down() {
            drop(tasks);
            drop(future);
            return;
        }
        let handle = runtime.spawn(future);
        tasks.handles.retain(|existing| !existing.is_finished());
        tasks.handles.push(handle.abort_handle());
    }

    /// A wait timeout releases the result claim. Only a terminal or owner retirement
    /// ends our responsibility, even if cancellation fails or never replies.
    async fn settle_orphan<T: Send + 'static>(
        &self,
        operation: &bleng::Operation<T>,
        wait_ms: u64,
    ) -> Option<T> {
        let settlement = async {
            loop {
                tokio::select! {
                    biased;
                    () = self.wait_shutdown() => return None,
                    result = operation.wait(wait_ms) => match result {
                        Err(BlengError::Timeout) => continue,
                        result => return result.ok(),
                    },
                }
            }
        };
        // Keep the same waiter across the cancellation reply. Restarting it can
        // lose a result consumed on the engine's private runtime.
        tokio::pin!(settlement);
        tokio::select! {
            biased;
            resource = &mut settlement => resource,
            _ = operation.cancel() => settlement.await,
        }
    }

    /// Awaits `operation.wait(timeout_ms)` inside a single tracked waiter task that is the sole
    /// owner of `ResultSlot::claim_wait_until`.
    ///
    /// If the caller's future is dropped at any instant (before, during, or after `operation.wait`
    /// completes) or times out and settles late, exactly one owner (either `ReapOnDrop::drop` via
    /// `oneshot::Receiver::close()` + `try_recv()`, or the waiter task on `send` failure / timeout
    /// late settlement) receives the resolved resource and invokes `reap(daemon, resource)` —
    /// preventing `BlengError::OperationResultConsumed` from ever orphaning physical BLE resources.
    async fn wait_operation_with_reaper<T, F, Fut>(
        self: &Arc<Self>,
        slot: &OperationSlot,
        operation: Arc<bleng::Operation<T>>,
        request_id: Option<String>,
        timeout_ms: u64,
        reap: F,
    ) -> Result<T, BlengError>
    where
        T: Send + 'static,
        F: Fn(Arc<Self>, T) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        struct ReapOnDrop<T, F, Fut>
        where
            T: Send + 'static,
            F: Fn(Arc<Daemon>, T) -> Fut + Send + Sync + 'static,
            Fut: std::future::Future<Output = ()> + Send + 'static,
        {
            daemon: Arc<Daemon>,
            runtime: tokio::runtime::Handle,
            cancel: bleng::CancelHandle,
            reap: Arc<F>,
            rx: Option<tokio::sync::oneshot::Receiver<Result<T, BlengError>>>,
        }

        impl<T, F, Fut> Drop for ReapOnDrop<T, F, Fut>
        where
            T: Send + 'static,
            F: Fn(Arc<Daemon>, T) -> Fut + Send + Sync + 'static,
            Fut: std::future::Future<Output = ()> + Send + 'static,
        {
            fn drop(&mut self) {
                let Some(mut rx) = self.rx.take() else {
                    return;
                };
                if self.daemon.is_shutting_down() {
                    return;
                }
                // Linearize with the waiter task's `result_tx.send(...)`:
                // - If `send` ran before `close`, `try_recv()` recovers `Ok(resource)` right here.
                // - If `close` ran before `send`, `send` returns `Err(Ok(resource))` to the waiter.
                rx.close();
                if let Ok(Ok(orphaned)) = rx.try_recv() {
                    let daemon = Arc::clone(&self.daemon);
                    let reap = Arc::clone(&self.reap);
                    self.daemon.spawn_tracked_on(&self.runtime, async move {
                        reap(daemon, orphaned).await;
                    });
                } else {
                    let cancel = self.cancel.clone();
                    self.daemon.spawn_tracked_on(&self.runtime, async move {
                        let _ = cancel.cancel().await;
                    });
                }
            }
        }

        let recorded = slot.record(&operation, request_id);
        let runtime = tokio::runtime::Handle::current();
        let reap = Arc::new(reap);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();

        let waiter_daemon = Arc::clone(self);
        let waiter_reap = Arc::clone(&reap);
        let waiter_op = Arc::clone(&operation);
        self.spawn_tracked_on(&runtime, async move {
            match waiter_op.wait(timeout_ms).await {
                Ok(resource) => {
                    if let Err(Ok(orphaned)) = result_tx.send(Ok(resource)) {
                        waiter_reap(waiter_daemon, orphaned).await;
                    }
                }
                Err(BlengError::Timeout) => {
                    let _ = result_tx.send(Err(BlengError::Timeout));
                    if let Some(late_resource) = waiter_daemon
                        .settle_orphan(&waiter_op, OPERATION_TIMEOUT_MS)
                        .await
                    {
                        waiter_reap(waiter_daemon, late_resource).await;
                    }
                }
                Err(error) => {
                    let _ = result_tx.send(Err(error));
                }
            }
        });

        let mut guard = ReapOnDrop {
            daemon: Arc::clone(self),
            runtime,
            cancel: operation.cancel_handle(),
            reap,
            rx: Some(result_rx),
        };
        let waited = match guard.rx.as_mut().expect("receiver present").await {
            Ok(outcome) => outcome,
            Err(_) => Err(BlengError::Closed),
        };
        guard.rx = None;
        drop(recorded);
        waited
    }

    pub(super) fn abort_tracked_tasks(&self) {
        let handles: Vec<_> = {
            let mut tasks = self
                .tasks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            tasks.closed = true;
            std::mem::take(&mut tasks.handles)
        };
        for handle in handles {
            handle.abort();
        }
    }

    /// Emits a structured lifecycle record via `tracing` and, when `--verbose` is requested,
    /// mirrors the compact `bleng: ` receipt line to stderr.
    fn log(&self, event: &str, fields: &str) {
        tracing::info!(target: "bleng_server", event, fields, "lifecycle");
        if !self.options.verbose {
            return;
        }
        if fields.is_empty() {
            eprintln!("bleng: {event}");
        } else {
            eprintln!("bleng: {event} {fields}");
        }
    }
    pub(crate) async fn new(
        source: OwnerSource,
        options: ServeOptions,
    ) -> Result<Arc<Self>, ServeError> {
        let backend_label = source.label();
        let (bleng, capabilities) = source.assemble().await?;
        let observation = match bleng.observe_adapter() {
            Ok(observation) => observation,
            Err(error) => {
                return with_shutdown(
                    Err(ServeError::AdapterSubmission(error)),
                    bleng.shutdown_checked().await,
                );
            }
        };
        let adapter = bleng.adapter_snapshot();
        let daemon = Arc::new(Self {
            bleng,
            capabilities,
            state: StdMutex::new(DaemonState {
                adapter: Some(adapter),
                ..DaemonState::default()
            }),
            options,
            session_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_SESSIONS)),
            shutdown: Arc::new(CloseFlag::new()),
            grace_changed: tokio::sync::Notify::new(),
            tasks: StdMutex::new(TrackedTasks::default()),
        });
        daemon.log(
            "daemon.start",
            &format!(
                "backend={backend_label} grace_ms={} queue={}",
                options.grace.as_millis(),
                options.queue_capacity
            ),
        );
        daemon.spawn_adapter_pump(observation);
        daemon.spawn_grace_reaper();
        Ok(daemon)
    }

    /// Fans every adapter snapshot out to connected leases and keeps the latest for
    /// `hello`. Observation only: this never changes the radio or the engine.
    fn spawn_adapter_pump(self: &Arc<Self>, delivery: Arc<AdapterDelivery>) {
        let daemon = Arc::clone(self);
        self.spawn_tracked(async move {
            loop {
                let snapshot = match delivery.next_event().await {
                    Ok(snapshot) => snapshot,
                    Err(_) => return,
                };
                let frame = adapter_frame(&snapshot);
                let overflowed = {
                    let mut state = daemon.lock_state();
                    state.adapter = Some(snapshot);
                    // Adapter state is global, so every connected post-hello lease hears it.
                    let mut overflowed = Vec::new();
                    for (id, lease) in &state.leases {
                        if matches!(lease.try_send(frame.clone()), LeaseSend::Overflowed) {
                            overflowed.push((id.clone(), lease.lease_id));
                        }
                    }
                    overflowed
                };
                daemon.handle_overflow(overflowed).await;
            }
        });
    }

    async fn finish_serving(&self, result: Result<(), ServeError>) -> Result<(), ServeError> {
        with_shutdown(result, self.shutdown_host().await)
    }

    /// Runs one byte-stream session (Unix socket, stdio or an in-process pipe) over
    /// the typed protocol.
    pub(crate) async fn serve_stream<T>(self: Arc<Self>, stream: T) -> Result<(), ServeError>
    where
        T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
    {
        let framed = Framed::new(stream, ServerCodec::new());
        let (sink, frames) = framed.split();
        let (tx, rx) = mpsc::channel(self.options.queue_capacity.max(1));
        let writer_closed = Arc::new(CloseFlag::new());
        let writer = AbortTaskOnDrop::new(tokio::spawn(write_framed(
            sink,
            rx,
            Arc::clone(&writer_closed),
        )));
        let requests = frames.map(|item| item.map_err(|error| error.to_string()));
        self.run_session(requests, tx, writer, writer_closed).await
    }

    /// Runs one WebSocket client session over the same lease/protocol machinery.
    ///
    /// The socket is split so a writer task drains the lease queue exactly like the
    /// byte-stream carrier: dispatch never competes with delivery, the bounded queue
    /// and fail-closed overflow contract are unchanged, and a stalled write still
    /// ends the session.
    pub(crate) async fn handle_ws(self: Arc<Self>, socket: WebSocket) -> Result<(), ServeError> {
        let (sink, stream) = socket.split();
        let (tx, rx) = mpsc::channel(self.options.queue_capacity.max(1));
        let writer_closed = Arc::new(CloseFlag::new());
        let writer =
            AbortTaskOnDrop::new(tokio::spawn(write_ws(sink, rx, Arc::clone(&writer_closed))));
        self.run_session(ws_requests(stream), tx, writer, writer_closed)
            .await
    }
}

async fn send_frame(tx: &mpsc::Sender<ServerFrame>, frame: &ServerFrame) {
    let _ = tx.send(frame.clone()).await;
}

/// One host refusal, projected by the table every surface renders from.
///
/// The category is always [`ErrorCategory::Host`]: every caller is a request the daemon handed to
/// the host, and the path (`domain`), the finer word (`code`) and the platform's own `platform`
/// record come from [`OperationFailure`], so a socket client reads the same fields a Tauri window
/// or the React Native bridge reports for the same failure.
async fn send_host_error(tx: &mpsc::Sender<ServerFrame>, error: impl Into<OperationFailure>) {
    let failure = error.into();
    send_frame(tx, &ServerFrame::error(ErrorCategory::Host, failure)).await;
}

async fn send_request_error(tx: &mpsc::Sender<ServerFrame>, message: impl Into<String>) {
    send_frame(tx, &ServerFrame::request_error(message)).await;
}

/// Parses the decimal ids one request names, reporting the **first field** that was not decimal.
///
/// A request that names three ids has three ways to be wrong, and one sentence listing all three
/// ("connection, session and characteristic must be decimal u64") told a client nothing about the
/// one it got wrong. The plugin and the CLI read the same per-field sentence from
/// [`bleng_core::parse_id`].
pub(crate) fn parse_ids<const N: usize>(fields: [(&str, &str); N]) -> Result<[u64; N], String> {
    let mut ids = [0u64; N];
    for (index, (field, value)) in fields.into_iter().enumerate() {
        ids[index] = parse_id(field, value)?;
    }
    Ok(ids)
}

/// One MTU/payload snapshot. `None` means the platform did not report it, not `0`.
fn mtu_frame(connection_id: u64, info: MtuInfo) -> ServerFrame {
    ServerFrame::Mtu {
        connection: connection_id.to_string(),
        info,
    }
}

/// One active TX/RX PHY snapshot.
fn phy_frame(connection_id: u64, info: PhyInfo) -> ServerFrame {
    ServerFrame::Phy {
        connection: connection_id.to_string(),
        info,
    }
}

fn adapter_frame(snapshot: &AdapterSnapshot) -> ServerFrame {
    ServerFrame::Adapter {
        adapter: snapshot.clone(),
    }
}

/// How many predicates a client asked the platform to apply.
///
/// Only the count reaches the verbose lifecycle line: filter values are caller input
/// (peer names and UUIDs), so the daemon reports that a scan was filtered without
/// echoing what it filtered on.
fn filter_predicate_count(options: &ScanOptions) -> usize {
    usize::from(!options.service_uuids.is_empty())
        + usize::from(options.name_prefix.is_some())
        + usize::from(options.exact_name.is_some())
        + usize::from(options.min_rssi.is_some())
        + usize::from(options.company_id.is_some())
        + usize::from(options.manufacturer_data.is_some())
}

#[cfg(all(test, unix))]
#[path = "../serve_tests.rs"]
mod tests;
