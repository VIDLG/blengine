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
//!   (`blehub-token.<token>`), never in a URL, and the page receives it in the URL
//!   fragment (`#token=…`), which browsers never send to the server.
//!
//! No CORS headers are emitted: same-origin only. BLE success is never an HTTP
//! status — a request is dispatch acceptance and results arrive as frames.

use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::net::TcpListener;

use crate::protocol::{MAX_FRAME_BYTES, base64_encode};
use crate::serve::{Daemon, DashboardAssets, ServeError};

// `font-src 'self'`: the Astryx theme ships its own font files, served as hashed
// assets from the same origin. Everything else stays at `default-src 'none'`, and
// the dashboard is built without inline styles or scripts, so `style-src 'self'`
// needs no hash and no `unsafe-inline`.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
                   font-src 'self'; connect-src 'self'; img-src 'self' data:; \
                   base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const TOKEN_PREFIX: &str = "blehub-token.";
const TOKEN_BYTES: usize = 32;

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
        Self {
            hosts: vec![addr.to_string(), format!("localhost:{}", addr.port())],
            origins: vec![
                format!("http://{addr}"),
                format!("http://localhost:{}", addr.port()),
            ],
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

/// Writes the token to `path` with `0600` permissions.
pub(crate) fn write_token(path: &Path, token: &str) -> Result<(), ServeError> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::fs::PermissionsExt;

    let mut options = std::fs::OpenOptions::new();
    options
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| {
            // `mode` only applies when the file is created; force it otherwise too.
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
            writeln!(file, "{token}")?;
            file.flush()
        })
        .map_err(ServeError::Io)
}

/// Serves the dashboard and the WebSocket endpoint until the process ends.
pub(crate) async fn serve(
    daemon: Arc<Daemon>,
    listener: TcpListener,
    endpoint: Endpoint,
    dashboard: Option<DashboardAssets>,
) -> Result<(), ServeError> {
    let router = Router::new()
        .route("/ws", get(upgrade))
        // Everything else is the caller's dashboard; the library embeds nothing.
        .fallback(get(asset))
        .with_state(AppState {
            daemon,
            endpoint: Arc::new(endpoint),
            dashboard,
        });
    axum::serve(listener, router).await.map_err(ServeError::Io)
}

/// What is served at `/` when the caller supplied no dashboard: enough to explain the
/// missing front end, and never a claim that the radio is unavailable.
const PLACEHOLDER: &[u8] = br#"<!doctype html>
<html lang="en">
  <head><meta charset="utf-8" /><title>bleng-desktop-window daemon</title></head>
  <body style="font-family: ui-sans-serif, system-ui; padding: 2rem; line-height: 1.5">
    <h1>Dashboard not built</h1>
    <p>The daemon is running, but this binary was built without a front end.</p>
    <p>Build the sample dashboard and rebuild the CLI:</p>
    <pre>cd frontends/dashboard &amp;&amp; npm install &amp;&amp; npm run build</pre>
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
    let protocol = format!("{TOKEN_PREFIX}{}", state.endpoint.token);
    let daemon = Arc::clone(&state.daemon);
    ws.protocols([protocol])
        .max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket: WebSocket| async move {
            if let Err(error) = daemon.handle_ws(socket).await {
                eprintln!("serve: websocket session error: {error}");
            }
        })
}

/// The socket is only reachable from this origin: `Host` must be the loopback
/// authority (so a rebinding page cannot reach it) and `Origin` must be this
/// daemon's own page (so no other web page can drive the radio).
fn authorize(endpoint: &Endpoint, headers: &HeaderMap) -> Result<(), Denied> {
    check_host(endpoint, headers)?;
    let origin = header_text(headers, header::ORIGIN).unwrap_or_default();
    if !endpoint.origins.iter().any(|allowed| allowed == origin) {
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
    if endpoint.hosts.iter().any(|allowed| allowed == host) {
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
    let requested = match headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|value| value.to_str().ok())
    {
        Some(value) => value,
        None => return false,
    };
    let expected = format!("{TOKEN_PREFIX}{}", endpoint.token);
    requested
        .split(',')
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
