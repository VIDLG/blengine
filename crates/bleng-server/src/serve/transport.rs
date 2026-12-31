//! Platform-neutral carrier plumbing: stream/WebSocket writers, cleanup guards, and
//! multi-carrier entry points (`serve_config*`, `serve_stdio`).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::ws::{Message, WebSocket};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, Stream, StreamExt};
use tokio::sync::{Notify, mpsc};
use tokio_util::codec::Framed;

use super::{
    Daemon, DashboardAssets, OwnerSource, ServeAnnouncement, ServeError, ServeOptions,
    WRITE_TIMEOUT, unix,
};
use crate::frame::ServerCodec;
use crate::protocol::{ClientRequest, ServerFrame, parse_request, to_json};

/// Options for the loopback HTTP/WebSocket carrier.
#[derive(Clone, Debug)]
pub struct HttpOptions {
    /// Loopback address to bind. Port `0` asks the OS for a free port.
    pub addr: SocketAddr,
    /// Where to write the per-install token (`0600`). `None` keeps it in memory
    /// and only prints it once at start-up.
    pub token_file: Option<PathBuf>,
}

/// Latching close signal so a writer exit can never be lost between `select!` polls.
pub(crate) struct CloseFlag {
    closed: AtomicBool,
    notify: Notify,
}

impl CloseFlag {
    pub(crate) fn new() -> Self {
        Self {
            closed: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub(crate) fn signal(&self) {
        self.closed.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub(crate) async fn wait(&self) {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.is_closed() {
            return;
        }
        notified.await;
    }
}

struct NotifyOnDrop(Arc<CloseFlag>);

impl Drop for NotifyOnDrop {
    fn drop(&mut self) {
        self.0.signal();
    }
}

/// Removes a daemon-owned socket or token file when dropped. Created only after creation
/// succeeds so a pre-existing file owned by another process is never deleted.
pub(super) struct FileCleanup(pub(super) PathBuf);

impl Drop for FileCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Ensures dropping a `serve_*` future breaks the `Arc<Daemon>` reference cycle and aborts
/// tracked tasks immediately.
pub(super) struct DaemonDropGuard(Option<Arc<Daemon>>);

impl DaemonDropGuard {
    pub(super) fn new(daemon: Arc<Daemon>) -> Self {
        Self(Some(daemon))
    }

    pub(super) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for DaemonDropGuard {
    fn drop(&mut self) {
        if let Some(daemon) = self.0.take() {
            daemon.begin_shutdown();
            daemon.abort_tracked_tasks();
        }
    }
}

/// Owns a spawned Tokio task and aborts it on drop unless explicitly consumed.
pub(super) struct AbortTaskOnDrop<T>(Option<tokio::task::JoinHandle<T>>);

impl<T> AbortTaskOnDrop<T> {
    pub(super) fn new(handle: tokio::task::JoinHandle<T>) -> Self {
        Self(Some(handle))
    }

    pub(super) fn abort(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }

    pub(super) fn into_inner(mut self) -> Option<tokio::task::JoinHandle<T>> {
        self.0.take()
    }

    fn handle_mut(&mut self) -> &mut tokio::task::JoinHandle<T> {
        self.0.as_mut().expect("carrier task still active")
    }
}

impl<T> Drop for AbortTaskOnDrop<T> {
    fn drop(&mut self) {
        self.abort();
    }
}

/// Drains one byte-stream client's queue as length-prefixed JSON frames.
pub(super) async fn write_framed<T>(
    mut sink: SplitSink<Framed<T, ServerCodec>, ServerFrame>,
    mut rx: mpsc::Receiver<ServerFrame>,
    writer_closed: Arc<CloseFlag>,
) where
    T: tokio::io::AsyncWrite + Send + Unpin,
{
    let _guard = NotifyOnDrop(writer_closed);
    while let Some(frame) = rx.recv().await {
        match tokio::time::timeout(WRITE_TIMEOUT, sink.send(frame)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) | Err(_) => return,
        }
    }
}

/// Adapts the WebSocket message stream to the request stream the byte carriers produce.
///
/// Ping/Pong are answered by the WebSocket layer itself and never become requests; a
/// transport error ends the stream (the session then enters its grace window), exactly as
/// before this carrier shared the session loop.
pub(super) fn ws_requests(
    stream: futures_util::stream::SplitStream<WebSocket>,
) -> Pin<Box<dyn Stream<Item = Result<ClientRequest, String>> + Send>> {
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
                        tracing::warn!(target: "bleng_server::ws", %error, "websocket read error");
                        return None;
                    }
                }
            }
        },
    ))
}

/// Drains one WebSocket client's queue as text frames, then closes the socket.
pub(super) async fn write_ws(
    mut sink: SplitSink<WebSocket, Message>,
    mut rx: mpsc::Receiver<ServerFrame>,
    writer_closed: Arc<CloseFlag>,
) {
    let _guard = NotifyOnDrop(writer_closed);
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

/// Serves one host over any combination of enabled carriers.
///
/// Both carriers share the same daemon, so leases, scan ownership and reattach
/// span them: the protocol and the lease state are carrier-independent, and only
/// the framing differs.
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
pub async fn serve_config_with_dashboard(
    source: OwnerSource,
    socket: Option<&Path>,
    http: Option<HttpOptions>,
    options: ServeOptions,
    dashboard: Option<DashboardAssets>,
) -> Result<(), ServeError> {
    serve_config_with_ready(source, socket, http, options, dashboard, |announcement| {
        if let Some(uds) = &announcement.uds {
            tracing::info!(target: "bleng_server", path = %uds.display(), "uds carrier listening");
        }
        if let Some(origin) = &announcement.http_origin {
            tracing::info!(target: "bleng_server", origin = %origin, "http carrier listening");
        }
    })
    .await
}

/// [`serve_config_with_dashboard`] with an explicit readiness callback invoked once listeners are
/// bound, so CLI binaries can print startup lines without the library writing to stdout.
pub async fn serve_config_with_ready(
    source: OwnerSource,
    socket: Option<&Path>,
    http: Option<HttpOptions>,
    options: ServeOptions,
    dashboard: Option<DashboardAssets>,
    on_ready: impl FnOnce(ServeAnnouncement),
) -> Result<(), ServeError> {
    serve_config_with_ready_and_shutdown(
        source,
        socket,
        http,
        options,
        dashboard,
        on_ready,
        std::future::pending(),
    )
    .await
}

fn unwrap_carrier(
    result: Result<Result<(), ServeError>, tokio::task::JoinError>,
) -> Result<(), ServeError> {
    match result {
        Ok(inner) => inner,
        Err(error) => Err(ServeError::Socket(format!("carrier task failed: {error}"))),
    }
}

async fn await_optional_carrier(
    carrier: &mut Option<AbortTaskOnDrop<Result<(), ServeError>>>,
) -> Result<(), ServeError> {
    match carrier {
        Some(task) => unwrap_carrier(task.handle_mut().await),
        None => std::future::pending().await,
    }
}

/// [`serve_config_with_ready`] with an explicit graceful-shutdown future (e.g. `SIGINT`/`SIGTERM`).
///
/// When `shutdown` resolves, listeners stop accepting, active sessions are signalled to close,
/// the host shuts down cleanly, and any Unix socket or token file created by this process is
/// unlinked.
pub async fn serve_config_with_ready_and_shutdown<F>(
    source: OwnerSource,
    socket: Option<&Path>,
    http: Option<HttpOptions>,
    options: ServeOptions,
    dashboard: Option<DashboardAssets>,
    on_ready: impl FnOnce(ServeAnnouncement),
    shutdown: F,
) -> Result<(), ServeError>
where
    F: std::future::Future<Output = ()>,
{
    if socket.is_none() && http.is_none() {
        return Err(ServeError::Socket("no carrier enabled".to_owned()));
    }
    if let Some(http) = &http
        && !http.addr.ip().is_loopback()
    {
        return Err(ServeError::Socket(format!(
            "http carrier requires a loopback address, got {}",
            http.addr
        )));
    }
    let daemon = Daemon::new(source, options).await?;
    let mut daemon_guard = DaemonDropGuard::new(Arc::clone(&daemon));

    let startup = async {
        let mut announcement = ServeAnnouncement::default();
        let mut uds_guard = None;
        let mut uds = None;
        if let Some(path) = socket {
            let (guard, task) = unix::start_uds(Arc::clone(&daemon), path).await?;
            uds_guard = Some(guard);
            uds = Some(task);
            announcement.uds = Some(path.to_path_buf());
        }

        let mut token_guard = None;
        let mut web = None;
        if let Some(http) = http {
            let (listener, endpoint) = crate::http::bind(http.addr).await?;
            if let Some(file) = &http.token_file {
                crate::http::write_token(file, &endpoint.token)?;
                token_guard = Some(FileCleanup(file.clone()));
            }
            announcement.token_file = http.token_file;
            announcement.http_origin = Some(endpoint.origin());
            announcement.http_open_url = Some(endpoint.open_url());
            web = Some(AbortTaskOnDrop::new(tokio::spawn(crate::http::serve(
                Arc::clone(&daemon),
                listener,
                endpoint,
                dashboard,
            ))));
        }

        Ok::<_, ServeError>((announcement, uds_guard, token_guard, uds, web))
    }
    .await;

    let (announcement, _uds_guard, _token_guard, mut uds, mut web) = match startup {
        Ok(started) => started,
        Err(error) => {
            daemon_guard.disarm();
            return daemon.finish_serving(Err(error)).await;
        }
    };

    on_ready(announcement);

    tokio::pin!(shutdown);
    let result = tokio::select! {
        result = await_optional_carrier(&mut uds) => {
            if let Some(web) = &mut web {
                web.abort();
            }
            result
        }
        result = await_optional_carrier(&mut web) => {
            if let Some(uds) = &mut uds {
                uds.abort();
            }
            result
        }
        () = &mut shutdown => {
            daemon.begin_shutdown();
            if let Some(uds) = &mut uds {
                uds.abort();
            }
            if let Some(web) = &mut web {
                web.abort();
            }
            Ok(())
        }
    };
    daemon_guard.disarm();
    daemon.finish_serving(result).await
}

/// Serves exactly one client over stdin/stdout, then shuts the owner down.
///
/// This is the editor-plugin carrier (Zed/VSCode spawn `bleng-desktop serve --stdio`):
/// stdout carries frames only, so every diagnostic goes to stderr. The process
/// stays the responsible process for TCC, unlike a helper library in the editor.
pub async fn serve_stdio(source: OwnerSource, options: ServeOptions) -> Result<(), ServeError> {
    let stream = tokio::io::join(tokio::io::stdin(), tokio::io::stdout());
    serve_stream(source, options, stream).await
}

/// Serve a private, single-client carrier (e.g. an in-process duplex pipe).
/// Returning success includes the same checked owner shutdown as stdio.
pub async fn serve_stream<T>(
    source: OwnerSource,
    options: ServeOptions,
    stream: T,
) -> Result<(), ServeError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let daemon = Daemon::new(source, options).await?;
    let mut daemon_guard = DaemonDropGuard::new(Arc::clone(&daemon));
    let result = Arc::clone(&daemon).serve_stream(stream).await;
    daemon_guard.disarm();
    daemon.finish_serving(result).await
}
