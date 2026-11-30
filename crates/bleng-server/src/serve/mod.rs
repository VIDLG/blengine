//! Local daemon for the desktop host: one shared, carrier-agnostic session loop.
//!
//! One `bleng-desktop serve` process owns exactly one [`Host`] — therefore one
//! `SessionSupervisor`, one BLeng runtime and one backend. Clients arrive from any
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
//! | `dispatch.rs` | one `match` over every `ClientRequest`, i.e. the whole request vocabulary |
//! | `session.rs` | one carrier session: the read loop, out-of-band `cancel`, `hello`, reattach |
//! | `scan.rs` | start/watch/stop, broadcast, eviction, overflow |
//! | `leases.rs` | what a lease owns, its bounded queue, connection/subscription bookkeeping, teardown |
//!
//! The split is by *reason to change*, not by size: a new request touches `dispatch.rs` (and the
//! protocol), a lease policy change touches `leases.rs`, a carrier change touches this file. Nothing
//! here is public API — `serve::*` re-exports what callers use.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use blehub::{
    AdapterSnapshot, AdvertisementObservation, DeviceQueryKind, MtuInfo, ScanOptions, ScanSessionId,
};
use bleng_host::{
    AdapterDelivery, BackendChoice, BleBackend, ConnectionEndBy, ConnectionLane, Host, HostError,
    NotificationDelivery, NotificationEvent, OperationSlot, ScanEvent, ScanHandle,
    connection_end_by, notification_end_reason,
};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, Stream, StreamExt};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc};
use tokio_util::codec::Framed;

use crate::frame::{ClientCodec, ServerCodec};
use crate::protocol::{
    AdapterDto, AdoptSourceDto, ClientRequest, DeviceDto, ErrorCategoryDto, OperationKindDto,
    PROTOCOL_VERSION, PlatformDto, ScanState, ServerFrame, SubscriptionDto, base64_decode,
    base64_encode, canonical_uuids, parse_id, parse_request, project_gatt, to_json,
};

mod dispatch;
mod leases;
mod scan;
mod session;

const OPERATION_TIMEOUT_MS: u64 = 10_000;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const FLUSH_TIMEOUT: Duration = Duration::from_secs(2);
/// Requests a client may queue while one operation is in flight. The socket buffer already
/// queued them implicitly; this makes the bound explicit and refuses instead of growing.
const MAX_PENDING_REQUESTS: usize = 64;

/// One hashed dashboard file: its content type and its bytes.
pub type DashboardAsset = (&'static str, &'static [u8]);

/// The lookup a caller supplies: one path to one file, or `None` for a 404.
pub type DashboardLookup = fn(&str) -> Option<DashboardAsset>;

/// Where the daemon's one owner comes from.
///
/// `Production` names a backend this crate can build (the Swift Apple backend today). `Backend` is
/// one the caller built: the in-memory double the samples and tests use, a device-lab backend, or a
/// platform stack a foreign host assembled. The daemon needs only the backend and the label a
/// report names — it never asks whether the radio is real, and it never carries a test double of
/// its own.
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

    async fn assemble(self) -> Result<Host, HostError> {
        match self {
            Self::Production(choice) => Host::assemble(choice).await,
            Self::Backend(backend, label) => Host::assemble_with(backend, label).await,
        }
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
    Host(HostError),
    Socket(String),
}

impl std::fmt::Display for ServeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Host(error) => write!(formatter, "{error}"),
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

impl From<HostError> for ServeError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

enum Control {
    Continue,
    Quit,
    Close,
}

enum Exit {
    Quit,
    Protocol,
    Abrupt,
}

enum LeaseSend {
    Sent,
    Overflowed,
    /// The lease exists but its connection is in grace; skip this value and keep
    /// pumping so a reattach resumes delivery.
    Unavailable,
    Gone,
}

struct Lease {
    sender: mpsc::Sender<ServerFrame>,
    close: Arc<Notify>,
    observing: bool,
    owner: bool,
    connected: bool,
    generation: u64,
    /// Connections this lease opened (torn down on grace expiry / eviction).
    connections: HashSet<u64>,
    /// Subscriptions this lease enabled, by subscription id.
    subscriptions: HashMap<u64, SubscriptionRecord>,
}

#[derive(Clone, Copy)]
struct SubscriptionRecord {
    connection: u64,
    session: u64,
    characteristic: u64,
}

/// Native resources to release after a lease is gone: disable its subscriptions
/// first (they need the link), then disconnect its connections.
struct Teardown {
    connections: Vec<u64>,
    subscriptions: Vec<(u64, u64, u64)>,
}

struct ActiveScan {
    session: ScanSessionId,
    owner: String,
}

/// Whether a request awaits one host operation.
///
/// These are dispatched one at a time across all leases (see `Daemon::dispatch_guard`),
/// so the operation slot always belongs to exactly one session. Everything else —
/// `hello`, `status`, watching a scan, `cancel`, `quit` — neither touches the host nor
/// can own an operation. Unknown requests default to "yes": taking the guard is the
/// conservative side.
fn awaits_operation(request: &ClientRequest) -> bool {
    !matches!(
        request,
        ClientRequest::Hello { .. }
            | ClientRequest::Status
            | ClientRequest::ScanWatch
            | ClientRequest::Cancel { .. }
            | ClientRequest::Quit
    )
}

#[derive(Default)]
struct DaemonState {
    leases: HashMap<String, Lease>,
    scan: Option<ActiveScan>,
    /// The latest adapter snapshot; `hello` reports it and every change is pushed.
    adapter: Option<AdapterSnapshot>,
    next_client: u64,
}

pub(crate) struct Daemon {
    host: AsyncMutex<Host>,
    state: StdMutex<DaemonState>,
    options: ServeOptions,
    /// The operation the host is waiting on. A clone lives here so `cancel` does not have
    /// to take `host`, which the waiting operation itself holds.
    slot: OperationSlot,
    /// Serializes requests that await an operation. The host mutex already did that, so
    /// this changes no observable timing; it makes "the operation in flight" belong to
    /// exactly one lease, which is what stops one client cancelling another's connect.
    dispatch_guard: AsyncMutex<()>,
}

impl Daemon {
    /// One compact line per lifecycle fact, on stderr, only when `--verbose` asked for it.
    fn log(&self, event: &str, fields: &str) {
        if !self.options.verbose {
            return;
        }
        if fields.is_empty() {
            eprintln!("blehub: {event}");
        } else {
            eprintln!("blehub: {event} {fields}");
        }
    }
    pub(crate) async fn new(
        source: OwnerSource,
        options: ServeOptions,
    ) -> Result<Arc<Self>, ServeError> {
        let backend_label = source.label();
        let host = AsyncMutex::new(source.assemble().await?);
        let (adapter, observation, slot) = {
            let host = host.lock().await;
            let adapter = host.adapter_snapshot().clone();
            let observation = host.begin_observe_adapter()?;
            (adapter, observation, host.operation_slot())
        };
        let daemon = Arc::new(Self {
            host,
            state: StdMutex::new(DaemonState {
                adapter: Some(adapter),
                ..DaemonState::default()
            }),
            options,
            slot,
            dispatch_guard: AsyncMutex::new(()),
        });
        daemon.log(
            "daemon.start",
            &format!(
                "backend={backend_label} grace_ms={} queue={}",
                options.grace.as_millis(),
                options.queue_capacity
            ),
        );
        daemon.spawn_adapter_pump(observation.delivery);
        Ok(daemon)
    }

    /// Fans every adapter snapshot out to connected leases and keeps the latest for
    /// `hello`. Observation only: this never changes the radio or the engine.
    fn spawn_adapter_pump(self: &Arc<Self>, delivery: Arc<AdapterDelivery>) {
        let daemon = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let snapshot = match delivery.next_event().await {
                    Ok(snapshot) => snapshot,
                    Err(_) => return,
                };
                let frame = adapter_frame(&snapshot);
                let overflowed = {
                    let mut state = daemon.state.lock().unwrap();
                    state.adapter = Some(snapshot);
                    // Adapter state is global, so every connected lease hears it.
                    let mut overflowed = Vec::new();
                    for (id, lease) in &state.leases {
                        if !lease.connected {
                            continue;
                        }
                        match lease.sender.try_send(frame.clone()) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Full(_)) => overflowed.push(id.clone()),
                            Err(mpsc::error::TrySendError::Closed(_)) => {}
                        }
                    }
                    overflowed
                };
                daemon.handle_overflow(overflowed).await;
            }
        });
    }

    #[cfg(unix)]
    async fn handle(self: Arc<Self>, stream: UnixStream) -> Result<(), ServeError> {
        self.serve_stream(stream).await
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
        let writer = tokio::spawn(write_framed(sink, rx));
        let requests = frames.map(|item| item.map_err(|error| error.to_string()));
        self.run_session(requests, tx, writer).await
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
        let writer = tokio::spawn(write_ws(sink, rx));
        self.run_session(ws_requests(stream), tx, writer).await
    }
}

/// Drains one byte-stream client's queue as length-prefixed JSON frames.
async fn write_framed<T>(
    mut sink: SplitSink<Framed<T, ServerCodec>, ServerFrame>,
    mut rx: mpsc::Receiver<ServerFrame>,
) where
    T: tokio::io::AsyncWrite + Send + Unpin,
{
    while let Some(frame) = rx.recv().await {
        match tokio::time::timeout(WRITE_TIMEOUT, sink.send(frame)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) | Err(_) => return,
        }
    }
}

async fn send_frame(tx: &mpsc::Sender<ServerFrame>, frame: &ServerFrame) {
    let _ = tx.send(frame.clone()).await;
}

/// Adapts the WebSocket message stream to the request stream the byte carriers produce.
///
/// Ping/Pong are answered by the WebSocket layer itself and never become requests; a
/// transport error ends the stream (the session then enters its grace window), exactly as
/// before this carrier shared the session loop.
fn ws_requests(
    stream: futures_util::stream::SplitStream<WebSocket>,
) -> std::pin::Pin<Box<dyn Stream<Item = Result<ClientRequest, String>> + Send>> {
    Box::pin(futures_util::stream::unfold(
        stream,
        |mut stream| async move {
            loop {
                match stream.next().await {
                    Some(Ok(Message::Text(text))) => {
                        let request =
                            parse_request(text.as_str()).map_err(|error| error.to_string());
                        return Some((request, stream));
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        let request = std::str::from_utf8(&bytes)
                            .map_err(|_| "binary message is not UTF-8".to_owned())
                            .and_then(|text| {
                                parse_request(text).map_err(|error| error.to_string())
                            });
                        return Some((request, stream));
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => return None,
                    Some(Err(error)) => {
                        eprintln!("serve: websocket error: {error}");
                        return None;
                    }
                }
            }
        },
    ))
}

/// Drains one WebSocket client's queue as text frames, then closes the socket.
async fn write_ws(mut sink: SplitSink<WebSocket, Message>, mut rx: mpsc::Receiver<ServerFrame>) {
    while let Some(frame) = rx.recv().await {
        let message = Message::Text(to_json(&frame).into());
        match tokio::time::timeout(WRITE_TIMEOUT, sink.send(message)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) | Err(_) => return,
        }
    }
    let close = sink.send(Message::Close(None));
    let _ = tokio::time::timeout(WRITE_TIMEOUT, close).await;
}

async fn send_host_error(tx: &mpsc::Sender<ServerFrame>, error: &HostError) {
    send_frame(
        tx,
        &ServerFrame::Error {
            category: ErrorCategoryDto::Host,
            code: None,
            message: error.to_string(),
        },
    )
    .await;
}

async fn send_request_error(tx: &mpsc::Sender<ServerFrame>, message: impl Into<String>) {
    send_frame(
        tx,
        &ServerFrame::Error {
            category: ErrorCategoryDto::Request,
            code: None,
            message: message.into(),
        },
    )
    .await;
}

/// Parses the decimal ids one request names, reporting the **first field** that was not decimal.
///
/// A request that names three ids has three ways to be wrong, and one sentence listing all three
/// ("connection, session and characteristic must be decimal u64") told a client nothing about the
/// one it got wrong. The plugin and the CLI read the same per-field sentence from
/// [`bleng_protocol::parse_id`].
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
        mtu: info.mtu,
        max_write_with_response: info.maximum_write_with_response,
        max_write_without_response: info.maximum_write_without_response,
    }
}

fn adapter_frame(snapshot: &AdapterSnapshot) -> ServerFrame {
    ServerFrame::Adapter {
        adapter: AdapterDto::from(snapshot),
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

/// Binds the socket, failing closed on a stale/in-use path instead of deleting it.
///
/// A missing parent directory is created `0700` (this is how the Linux default
/// `$XDG_RUNTIME_DIR/blehub/desktop.sock` comes into being). The socket file is
/// forced to `0600`: connecting to a Unix socket needs write permission on it, so
/// this is the access boundary that replaces the HTTP carrier's token. It matters
/// on systems where the parent directory is shared (`/tmp` on Linux); macOS
/// already keeps `temp_dir()` per user.
///
/// A path that is already in use is not a dead end: the daemon asks the owner who it
/// is, so the second start can say "there is already an owner, use it" instead of
/// leaving the caller to guess whether the file is stale.
#[cfg(unix)]
async fn bind(socket: &Path) -> Result<UnixListener, ServeError> {
    use std::os::unix::fs::PermissionsExt;

    if let Some(parent) = socket
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        && !parent.exists()
    {
        std::fs::create_dir_all(parent).map_err(ServeError::Io)?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
            .map_err(ServeError::Io)?;
    }

    let listener = match UnixListener::bind(socket) {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            let detail = match probe_owner(socket).await {
                Some(owner) => format!(
                    "{} is already in use by a running `bleng-desktop serve` ({owner}); \
                     use that daemon instead of starting a second owner",
                    socket.display()
                ),
                None => format!(
                    "{} is already in use but nothing answered there; another \
                     `bleng-desktop serve` may own it, or the file is stale (remove it or pass --socket)",
                    socket.display()
                ),
            };
            return Err(ServeError::Socket(detail));
        }
        Err(error) => return Err(ServeError::Io(error)),
    };
    if let Err(error) = std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600)) {
        // Never keep listening on a socket whose permissions we could not tighten.
        let _ = std::fs::remove_file(socket);
        return Err(ServeError::Socket(format!(
            "cannot restrict {} to 0600: {error}",
            socket.display()
        )));
    }
    Ok(listener)
}

/// Asks the daemon that already owns `socket` who it is.
///
/// Read-only and bounded: one `hello`, no BLE command, then `quit`. It answers only
/// "is a live daemon here, and what does it think it is" — a stale socket file (or a
/// non-daemon listener) yields `None`, so the caller keeps the plain in-use error.
/// `bleng-desktop agent status` uses the same probe, so "installed" and "answering" stay two
/// separate facts instead of one guess.
#[cfg(unix)]
pub async fn probe_owner(socket: &Path) -> Option<String> {
    let stream = tokio::net::UnixStream::connect(socket).await.ok()?;
    let mut framed = Framed::new(stream, ClientCodec::new());
    framed
        .send(ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await
        .ok()?;
    let frame = tokio::time::timeout(Duration::from_millis(500), framed.next())
        .await
        .ok()??
        .ok()?;
    let _ = framed.send(ClientRequest::Quit).await;
    match frame {
        ServerFrame::Hello {
            client_id,
            platform,
            protocol_version,
            contract_version,
            ..
        } => Some(format!(
            "client {client_id}, platform {platform}, protocol v{protocol_version}, \
             contract v{contract_version}"
        )),
        other => Some(format!("an unexpected hello answer: {other:?}")),
    }
}

/// Options for the loopback HTTP/WebSocket carrier.
#[derive(Clone, Debug)]
pub struct HttpOptions {
    /// Loopback address to bind. Port `0` asks the OS for a free port.
    pub addr: SocketAddr,
    /// Where to write the per-install token (`0600`). `None` keeps it in memory
    /// and only prints it once at start-up.
    pub token_file: Option<PathBuf>,
}

/// Serves clients until the process ends. Clients are concurrent; the host stays
/// a single owner.
#[cfg(unix)]
pub async fn serve(source: OwnerSource, socket: &Path) -> Result<(), ServeError> {
    serve_with(source, socket, ServeOptions::default()).await
}

/// Serves clients over a Unix domain socket with explicit tunables.
#[cfg(unix)]
pub async fn serve_with(
    source: OwnerSource,
    socket: &Path,
    options: ServeOptions,
) -> Result<(), ServeError> {
    serve_config(source, Some(socket), None, options).await
}

/// Serves one host over any combination of enabled carriers.
///
/// Both carriers share the same daemon, so leases, scan ownership and reattach
/// span them: the protocol and the lease state are carrier-independent, and only
/// the framing differs.
#[cfg(unix)]
pub async fn serve_config(
    source: OwnerSource,
    socket: Option<&Path>,
    http: Option<HttpOptions>,
    options: ServeOptions,
) -> Result<(), ServeError> {
    serve_config_with_dashboard(source, socket, http, options, None).await
}

/// [`serve_config`] with an explicit front end for the browser carrier.
///
/// The library ships no UI: a front end that has one (the sample CLI) generates its
/// asset table at build time and passes it here. Without it the browser carrier serves
/// a placeholder page that explains how to build one, and `/ws` keeps working.
#[cfg(unix)]
pub async fn serve_config_with_dashboard(
    source: OwnerSource,
    socket: Option<&Path>,
    http: Option<HttpOptions>,
    options: ServeOptions,
    dashboard: Option<DashboardAssets>,
) -> Result<(), ServeError> {
    if socket.is_none() && http.is_none() {
        return Err(ServeError::Socket("no carrier enabled".to_owned()));
    }
    let daemon = Daemon::new(source, options).await?;

    let mut uds = None;
    if let Some(path) = socket {
        let listener = bind(path).await?;
        println!("serve: uds on {}", path.display());
        let daemon = Arc::clone(&daemon);
        uds = Some(tokio::spawn(accept_uds(daemon, listener)));
    }

    let mut web = None;
    if let Some(http) = http {
        let (listener, endpoint) = crate::http::bind(http.addr).await?;
        if let Some(file) = &http.token_file {
            crate::http::write_token(file, &endpoint.token)?;
            println!("serve: token file {} (0600)", file.display());
        }
        println!("serve: http on {}", endpoint.origin());
        println!("serve: open {}", endpoint.open_url());
        let daemon = Arc::clone(&daemon);
        web = Some(tokio::spawn(crate::http::serve(
            daemon, listener, endpoint, dashboard,
        )));
    }

    match (uds, web) {
        (Some(uds), None) => join_carrier(uds).await,
        (None, Some(web)) => join_carrier(web).await,
        (Some(uds), Some(web)) => {
            tokio::select! {
                result = join_carrier(uds) => result,
                result = join_carrier(web) => result,
            }
        }
        (None, None) => unreachable!("a carrier is required"),
    }
}

#[cfg(unix)]
async fn accept_uds(daemon: Arc<Daemon>, listener: UnixListener) -> Result<(), ServeError> {
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                eprintln!("serve: accept failed: {error}");
                continue;
            }
        };
        let daemon = Arc::clone(&daemon);
        tokio::spawn(async move {
            if let Err(error) = daemon.handle(stream).await {
                eprintln!("serve: client error: {error}");
            }
        });
    }
}

#[cfg(unix)]
async fn join_carrier(
    handle: tokio::task::JoinHandle<Result<(), ServeError>>,
) -> Result<(), ServeError> {
    match handle.await {
        Ok(result) => result,
        Err(error) => Err(ServeError::Socket(format!("carrier task failed: {error}"))),
    }
}

/// Serves exactly one client over stdin/stdout, then shuts the owner down.
///
/// This is the editor-plugin carrier (Zed/VSCode spawn `bleng-desktop serve --stdio`):
/// stdout carries frames only, so every diagnostic goes to stderr. The process
/// stays the responsible process for TCC, unlike a helper library in the editor.
pub async fn serve_stdio(source: OwnerSource, options: ServeOptions) -> Result<(), ServeError> {
    let daemon = Daemon::new(source, options).await?;
    let stream = tokio::io::join(tokio::io::stdin(), tokio::io::stdout());
    let result = Arc::clone(&daemon).serve_stream(stream).await;
    let shutdown = daemon.shutdown_host().await;
    result?;
    shutdown?;
    Ok(())
}

/// Serves exactly one client, then shuts the owner down. Used by tests and
/// `bleng-desktop serve --once`.
#[cfg(unix)]
pub async fn serve_once(source: OwnerSource, socket: &Path) -> Result<(), ServeError> {
    let daemon = Daemon::new(source, ServeOptions::default()).await?;
    let listener = bind(socket).await?;
    println!("serve: listening on {} (single client)", socket.display());
    let (stream, _) = listener.accept().await?;
    let result = Arc::clone(&daemon).handle(stream).await;
    let shutdown = daemon.shutdown_host().await;
    result?;
    shutdown?;
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "../serve_tests.rs"]
mod tests;
