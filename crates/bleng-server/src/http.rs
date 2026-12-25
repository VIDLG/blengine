//! Loopback HTTP + WebSocket carrier for the desktop daemon.
//!
//! Browsers cannot open a raw Unix socket, so this carrier serves the daemon's
//! **own** single-page front end and one WebSocket endpoint from the same origin:
//!
//! - `GET /` — the dashboard shell (static, embedded).
//! - `GET /app.js` — its script (static, embedded).
//! - `GET /app.css` — its styles (static, embedded).
//! - `GET /ws` — the typed client protocol, one JSON frame per text message (the
//!   same [`ServerFrame`]s every carrier uses).
//!
//! Security is a loopback boundary, not a network one:
//!
//! - binding a non-loopback address is refused;
//! - the `Host` header must be the loopback origin (DNS-rebinding defence);
//! - the WebSocket `Origin` must be this daemon's own page, so no other web page
//!   can drive the radio;
//! - the per-install token travels in the `Sec-WebSocket-Protocol` header
//!   (`bleng-token.<token>`), never in a URL, and the page receives it in the URL
//!   fragment (`#token=…`), which browsers never send to the server.
//!
//! No CORS headers are emitted: same-origin only. BLE success is never an HTTP
//! status — a request is dispatch acceptance and results arrive as frames.

use std::future::Future;
use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::protocol::{MAX_REQUEST_FRAME_BYTES, base64_encode};
use crate::serve::{Daemon, DashboardAssets, ServeError};

// `font-src 'self'`: the Astryx theme ships its own font files, served as hashed
// assets from the same origin. Everything else stays at `default-src 'none'`, and
// the dashboard is built without inline styles or scripts, so `style-src 'self'`
// needs no hash and no `unsafe-inline`.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
                   font-src 'self'; connect-src 'self'; img-src 'self' data:; \
                   base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const TOKEN_PREFIX: &str = "bleng-token.";
const TOKEN_BYTES: usize = 32;
const MAX_CONCURRENT_HTTP_CONNECTIONS: usize = 128;
const HTTP_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const HTTP_ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(50);

/// A bound HTTP endpoint and the credentials it expects.
#[derive(Clone, Debug)]
pub(crate) struct Endpoint {
    pub(crate) addr: SocketAddr,
    pub(crate) token: String,
    /// Accepted `Host` header values for the loopback origin.
    hosts: Vec<String>,
    /// Accepted `Origin` header values for the daemon's own page.
    origins: Vec<String>,
}

impl Endpoint {
    fn new(addr: SocketAddr, token: String) -> Self {
        let mut hosts = vec![addr.to_string(), format!("localhost:{}", addr.port())];
        let mut origins = vec![
            format!("http://{addr}"),
            format!("http://localhost:{}", addr.port()),
        ];
        if addr.port() == 80 {
            let ip_host = match addr.ip() {
                std::net::IpAddr::V4(v4) => v4.to_string(),
                std::net::IpAddr::V6(v6) => format!("[{v6}]"),
            };
            hosts.push(ip_host.clone());
            hosts.push("localhost".to_owned());
            origins.push(format!("http://{ip_host}"));
            origins.push("http://localhost".to_owned());
        }
        Self {
            hosts,
            origins,
            addr,
            token,
        }
    }

    /// The canonical origin, used when printing where to open the dashboard.
    pub(crate) fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The one-shot URL a human opens; the token lives only in the fragment.
    pub(crate) fn open_url(&self) -> String {
        format!("http://{}/#token={}", self.addr, self.token)
    }
}

/// Binds the loopback listener and mints the per-install token.
///
/// Port `0` asks the OS for a free port; the resolved address is returned so the
/// caller can print it and derive the accepted origins.
pub(crate) async fn bind(addr: SocketAddr) -> Result<(TcpListener, Endpoint), ServeError> {
    if !addr.ip().is_loopback() {
        return Err(ServeError::Socket(format!(
            "refusing to bind {addr}: the browser carrier is loopback-only \
             (remote clients are a separate product decision)"
        )));
    }
    let listener = TcpListener::bind(addr).await.map_err(ServeError::Io)?;
    let local = listener.local_addr().map_err(ServeError::Io)?;
    Ok((listener, Endpoint::new(local, generate_token()?)))
}

fn create_private_temp_file(path: &Path) -> Result<std::fs::File, ServeError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(ServeError::Io)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(ServeError::Socket(
            "token_file requires Unix 0600 permissions".to_owned(),
        ))
    }
}

/// Writes the token to `path` with `0600` permissions via an exclusive temp file + atomic rename,
/// refusing to follow symlinks at `path`.
pub(crate) fn write_token(path: &Path, token: &str) -> Result<(), ServeError> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(ServeError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("refusing to write token through symlink {}", path.display()),
        )));
    }
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(ServeError::Io)?;
    }
    let mut suffix = [0u8; 8];
    getrandom::fill(&mut suffix).map_err(|error| {
        ServeError::Socket(format!(
            "cannot read OS randomness for token temp file: {error}"
        ))
    })?;
    let hex: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("token");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{hex}"));

    let mut file = create_private_temp_file(&tmp_path)?;
    if let Err(error) = writeln!(file, "{token}").and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ServeError::Io(error));
    }
    drop(file);
    if let Err(error) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ServeError::Io(error));
    }
    Ok(())
}

/// Serves the dashboard and the WebSocket endpoint until the process ends.
pub(crate) async fn serve(
    daemon: Arc<Daemon>,
    listener: TcpListener,
    endpoint: Endpoint,
    dashboard: Option<DashboardAssets>,
) -> Result<(), ServeError> {
    serve_with_limits(
        daemon,
        listener,
        endpoint,
        dashboard,
        MAX_CONCURRENT_HTTP_CONNECTIONS,
        HTTP_HEADER_READ_TIMEOUT,
    )
    .await
}

async fn serve_with_limits(
    daemon: Arc<Daemon>,
    listener: TcpListener,
    endpoint: Endpoint,
    dashboard: Option<DashboardAssets>,
    max_connections: usize,
    header_read_timeout: Duration,
) -> Result<(), ServeError> {
    let shutdown = daemon.shutdown_flag();
    let router = Router::new()
        .route("/ws", get(upgrade))
        // Everything else is the caller's dashboard; the library embeds nothing.
        .fallback(get(asset))
        // Close non-upgraded HTTP connections immediately after responding so idle
        // HTTP/1.1 keep-alive sockets cannot pin connection permits.
        .layer(axum::middleware::map_response(close_non_upgrade))
        .with_state(AppState {
            daemon,
            endpoint: Arc::new(endpoint),
            dashboard,
        });
    let bounded = BoundedHttpListener {
        listener,
        permits: Arc::new(Semaphore::new(max_connections.max(1))),
        header_read_timeout,
    };
    axum::serve(bounded, router)
        .with_graceful_shutdown(async move {
            shutdown.wait().await;
        })
        .await
        .map_err(ServeError::Io)
}

struct BoundedHttpListener {
    listener: TcpListener,
    permits: Arc<Semaphore>,
    header_read_timeout: Duration,
}

impl axum::serve::Listener for BoundedHttpListener {
    type Io = BoundedHttpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let permit = Arc::clone(&self.permits)
                .acquire_owned()
                .await
                .expect("HTTP connection semaphore is never closed");
            match self.listener.accept().await {
                Ok((stream, addr)) => {
                    return (
                        BoundedHttpStream::new(stream, permit, self.header_read_timeout),
                        addr,
                    );
                }
                Err(error) => {
                    drop(permit);
                    tracing::warn!(target: "bleng_server::http", %error, "HTTP accept failed");
                    tokio::time::sleep(HTTP_ACCEPT_ERROR_BACKOFF).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

async fn close_non_upgrade(mut response: Response) -> Response {
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        response
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

enum HttpReadState {
    /// Non-upgraded HTTP connection: every read stays bounded by `deadline` until
    /// `HTTP/1.1 101` is written on the wire, closing slowloris, idle keep-alive,
    /// slow body, and pipelined partial-request permit-exhaustion vectors.
    Http {
        deadline: Pin<Box<tokio::time::Sleep>>,
        response_head: [u8; 12],
        response_head_len: usize,
        /// Tracks trailing `\r\n\r\n` bytes while skipping an interim `HTTP/1.1 100` response.
        interim_crlf_state: u8,
    },
    /// WebSocket `101 Switching Protocols` written: HTTP timeout is permanently disarmed.
    Upgraded,
}

struct BoundedHttpStream {
    inner: TcpStream,
    /// Released immediately once `HTTP/1.1 101` upgrades the socket to a WebSocket,
    /// since live WS sessions are bounded by `Daemon::session_permits`.
    permit: Option<OwnedSemaphorePermit>,
    state: HttpReadState,
}

impl BoundedHttpStream {
    fn new(inner: TcpStream, permit: OwnedSemaphorePermit, header_read_timeout: Duration) -> Self {
        Self {
            inner,
            permit: Some(permit),
            state: HttpReadState::Http {
                deadline: Box::pin(tokio::time::sleep(header_read_timeout)),
                response_head: [0u8; 12],
                response_head_len: 0,
                interim_crlf_state: 0,
            },
        }
    }

    fn poll_deadline(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        if let HttpReadState::Http { deadline, .. } = &mut self.state
            && deadline.as_mut().poll(cx).is_ready()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "HTTP request/response timed out",
            ));
        }
        Ok(())
    }
}

impl AsyncRead for BoundedHttpStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if let Err(error) = this.poll_deadline(cx) {
            return Poll::Ready(Err(error));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for BoundedHttpStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if let Err(error) = this.poll_deadline(cx) {
            return Poll::Ready(Err(error));
        }
        let result = Pin::new(&mut this.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(written)) = result
            && let HttpReadState::Http {
                response_head,
                response_head_len,
                interim_crlf_state,
                ..
            } = &mut this.state
        {
            const UPGRADE_PREFIX: &[u8; 12] = b"HTTP/1.1 101";
            const CONTINUE_PREFIX: &[u8; 12] = b"HTTP/1.1 100";
            for &byte in &buf[..written] {
                if *response_head_len < UPGRADE_PREFIX.len() {
                    response_head[*response_head_len] = byte;
                    *response_head_len += 1;
                    if *response_head_len == UPGRADE_PREFIX.len() {
                        if response_head == UPGRADE_PREFIX {
                            this.state = HttpReadState::Upgraded;
                            this.permit = None;
                            break;
                        }
                        if response_head == CONTINUE_PREFIX {
                            *interim_crlf_state = 1;
                        }
                    }
                } else if *interim_crlf_state > 0 {
                    // Advance until the `\r\n\r\n` end of the interim 100 Continue response,
                    // then inspect the real final status line (`HTTP/1.1 101` etc.).
                    *interim_crlf_state = match (*interim_crlf_state, byte) {
                        (1, b'\r') => 2,
                        (2, b'\n') => 3,
                        (3, b'\r') => 4,
                        (4, b'\n') => {
                            *response_head_len = 0;
                            0
                        }
                        (_, b'\r') => 2,
                        _ => 1,
                    };
                } else {
                    break;
                }
            }
        }
        result
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if let Err(error) = this.poll_deadline(cx) {
            return Poll::Ready(Err(error));
        }
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if let Err(error) = this.poll_deadline(cx) {
            return Poll::Ready(Err(error));
        }
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

/// What is served at `/` when the caller supplied no dashboard: enough to explain the
/// missing front end, and never a claim that the radio is unavailable.
const PLACEHOLDER: &[u8] = br#"<!doctype html>
<html lang="en">
  <head><meta charset="utf-8" /><title>bleng-desktop daemon</title></head>
  <body>
    <h1>Dashboard not built</h1>
    <p>The daemon is running, but this binary was built without a front end.</p>
    <p>Build the sample dashboard and rebuild the CLI:</p>
    <pre>cd frontends/dashboard &amp;&amp; pnpm install &amp;&amp; pnpm run build</pre>
    <p>or, from the repository root, <code>pixi run just desktop::web</code>.</p>
    <p>
      The protocol endpoint at <code>/ws</code> works regardless: this page is the only
      thing missing, and any client that speaks the typed protocol can use it.
    </p>
  </body>
</html>
"#;

#[derive(Clone)]
struct AppState {
    daemon: Arc<Daemon>,
    endpoint: Arc<Endpoint>,
    dashboard: Option<DashboardAssets>,
}

/// Serves one embedded file. There is no SPA routing: an unknown path is a 404, and
/// `index.html` is only the root document.
async fn asset(State(state): State<AppState>, uri: Uri, headers: HeaderMap) -> Response {
    if let Err(denied) = check_host(&state.endpoint, &headers) {
        return denied.into_response();
    }
    let path = uri.path().trim_start_matches('/');
    let found = if path.is_empty() {
        Some((
            "text/html; charset=utf-8",
            match state.dashboard {
                Some(dashboard) => (dashboard.index)(),
                None => PLACEHOLDER,
            },
        ))
    } else {
        state
            .dashboard
            .and_then(|dashboard| (dashboard.lookup)(path))
    };
    match found {
        Some((content_type, body)) => served(content_type, body),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(denied) = authorize(&state.endpoint, &headers) {
        return denied.into_response();
    }
    let Some(permit) = state.daemon.try_acquire_session() else {
        return Denied::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "capacity",
            "too many concurrent daemon sessions",
        )
        .into_response();
    };
    let protocol = format!("{TOKEN_PREFIX}{}", state.endpoint.token);
    let daemon = Arc::clone(&state.daemon);
    ws.protocols([protocol])
        .max_message_size(MAX_REQUEST_FRAME_BYTES)
        .max_frame_size(MAX_REQUEST_FRAME_BYTES)
        .on_upgrade(move |socket: WebSocket| async move {
            let worker = Arc::clone(&daemon);
            daemon.spawn_tracked(async move {
                let _permit = permit;
                if let Err(error) = worker.handle_ws(socket).await {
                    tracing::warn!(target: "bleng_server::ws", %error, "websocket session error");
                }
            });
        })
}

/// The socket is only reachable from this origin: `Host` must be the loopback
/// authority (so a rebinding page cannot reach it) and `Origin` must be this
/// daemon's own page (so no other web page can drive the radio).
fn authorize(endpoint: &Endpoint, headers: &HeaderMap) -> Result<(), Denied> {
    check_host(endpoint, headers)?;
    let origin = header_text(headers, header::ORIGIN).unwrap_or_default();
    if !endpoint
        .origins
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(origin))
    {
        return Err(Denied::new(
            StatusCode::FORBIDDEN,
            "origin",
            "Origin must be the daemon's own page",
        ));
    }
    if !token_matches(endpoint, headers) {
        return Err(Denied::new(
            StatusCode::UNAUTHORIZED,
            "token",
            "missing or wrong token in Sec-WebSocket-Protocol",
        ));
    }
    Ok(())
}

fn check_host(endpoint: &Endpoint, headers: &HeaderMap) -> Result<(), Denied> {
    let host = header_text(headers, header::HOST).unwrap_or_default();
    if endpoint
        .hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(host))
    {
        Ok(())
    } else {
        Err(Denied::new(
            StatusCode::FORBIDDEN,
            "host",
            "Host must be the loopback origin",
        ))
    }
}

/// A refused browser request. Kept small (a status and two borrowed strings) so the
/// checking functions do not return a whole `Response` by value.
///
/// Its body is a `{"error":{"reason","message"}}` document for the *admission* checks
/// (`token`, `origin`, `host`), which is a different vocabulary from the protocol's
/// `ServerFrame::Error` categories — the browser learns the latter over `/ws`, never from an HTTP
/// body. The field is named `reason` so the two cannot be mistaken for each other.
struct Denied {
    status: StatusCode,
    reason: &'static str,
    message: &'static str,
}

impl Denied {
    fn new(status: StatusCode, reason: &'static str, message: &'static str) -> Self {
        Self {
            status,
            reason,
            message,
        }
    }

    fn into_response(self) -> Response {
        let body = format!(
            "{{\"error\":{{\"reason\":{},\"message\":{}}}}}",
            json_string(self.reason),
            json_string(self.message)
        );
        let mut response = (self.status, body).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

/// The token is offered as one of the requested WebSocket subprotocols, so it
/// never appears in a URL, a referrer or a server access log.
fn token_matches(endpoint: &Endpoint, headers: &HeaderMap) -> bool {
    let expected = format!("{TOKEN_PREFIX}{}", endpoint.token);
    headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|protocol| constant_time_eq(protocol, &expected))
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}

fn header_text(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn served(content_type: &'static str, body: &'static [u8]) -> Response {
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).expect("serializing a JSON string cannot fail")
}

/// 32 bytes of OS randomness, base64url-encoded (valid as a subprotocol token).
fn generate_token() -> Result<String, ServeError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| {
        ServeError::Socket(format!("cannot read OS randomness for the token: {error}"))
    })?;
    Ok(base64_encode(&bytes)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_"))
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
