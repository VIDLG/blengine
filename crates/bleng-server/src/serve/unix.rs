//! Unix domain socket transport for the local desktop daemon (`#[cfg(unix)]`).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{UnixListener, UnixStream};
use tokio_util::codec::Framed;

use super::transport::{AbortTaskOnDrop, DaemonDropGuard, FileCleanup, serve_config};
use super::{
    ACCEPT_ERROR_BACKOFF, Daemon, MAX_CONCURRENT_SESSIONS, OwnerSource, ServeError, ServeOptions,
};
use crate::frame::ClientCodec;
use crate::protocol::{ClientRequest, PROTOCOL_VERSION, ServerFrame};

/// Binds the socket, failing closed on a stale/in-use path instead of deleting it.
///
/// A missing parent directory is created `0700` (this is how the Linux default
/// `$XDG_RUNTIME_DIR/bleng-desktop/desktop.sock` comes into being). The socket file is
/// forced to `0600`: connecting to a Unix socket needs write permission on it, so
/// this is the access boundary that replaces the HTTP carrier's token. It matters
/// on systems where the parent directory is shared (`/tmp` on Linux); macOS
/// already keeps `temp_dir()` per user.
///
/// A path that is already in use is not a dead end: the daemon asks the owner who it
/// is, so the second start can say "there is already an owner, use it" instead of
/// leaving the caller to guess whether the file is stale.
async fn bind(socket: &Path) -> Result<UnixListener, ServeError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    if let Some(parent) = socket
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        && !parent.exists()
    {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(ServeError::Io)?;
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
pub async fn probe_owner(socket: &Path) -> Option<String> {
    let (mut framed, frame) = tokio::time::timeout(Duration::from_millis(500), async {
        let stream = UnixStream::connect(socket).await.ok()?;
        let mut framed = Framed::new(stream, ClientCodec::new());
        framed
            .send(ClientRequest::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_id: None,
            })
            .await
            .ok()?;
        let frame = framed.next().await?.ok()?;
        Some((framed, frame))
    })
    .await
    .ok()??;
    let _ = tokio::time::timeout(Duration::from_millis(200), async {
        let _ = framed.send(ClientRequest::Quit).await;
        if matches!(frame, ServerFrame::Hello { .. }) {
            while let Some(next) = framed.next().await {
                match next {
                    Ok(ServerFrame::Bye) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        }
    })
    .await;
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

pub(super) async fn start_uds(
    daemon: Arc<Daemon>,
    path: &Path,
) -> Result<(FileCleanup, AbortTaskOnDrop<Result<(), ServeError>>), ServeError> {
    let listener = bind(path).await?;
    let guard = FileCleanup(path.to_path_buf());
    let task = AbortTaskOnDrop::new(tokio::spawn(accept_uds(daemon, listener)));
    Ok((guard, task))
}

async fn accept_uds(daemon: Arc<Daemon>, listener: UnixListener) -> Result<(), ServeError> {
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(error) => {
                    tracing::warn!(target: "bleng_server::uds", %error, "accept failed");
                    tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                    continue;
                }
            },
            () = daemon.wait_shutdown() => return Ok(()),
        };
        let Some(permit) = daemon.try_acquire_session() else {
            tracing::warn!(
                target: "bleng_server::uds",
                max = MAX_CONCURRENT_SESSIONS,
                "rejecting UDS client: concurrent session limit reached"
            );
            drop(stream);
            continue;
        };
        let session_daemon = Arc::clone(&daemon);
        daemon.spawn_tracked(async move {
            let _permit = permit;
            if let Err(error) = session_daemon.serve_stream(stream).await {
                tracing::warn!(target: "bleng_server::uds", %error, "client session ended with error");
            }
        });
    }
}

/// Serves clients until the process ends. Clients are concurrent; the host stays
/// a single owner.
pub async fn serve(source: OwnerSource, socket: &Path) -> Result<(), ServeError> {
    serve_with(source, socket, ServeOptions::default()).await
}

/// Serves clients over a Unix domain socket with explicit tunables.
pub async fn serve_with(
    source: OwnerSource,
    socket: &Path,
    options: ServeOptions,
) -> Result<(), ServeError> {
    serve_config(source, Some(socket), None, options).await
}

/// Serves exactly one client, then shuts the owner down. Used by tests and
/// `bleng-desktop serve --once`.
pub async fn serve_once(source: OwnerSource, socket: &Path) -> Result<(), ServeError> {
    serve_once_with_options(source, socket, ServeOptions::default()).await
}

/// Serves exactly one client with explicit [`ServeOptions`], then shuts the owner down.
pub async fn serve_once_with_options(
    source: OwnerSource,
    socket: &Path,
    options: ServeOptions,
) -> Result<(), ServeError> {
    serve_once_with_shutdown(source, socket, options, std::future::pending()).await
}

/// Serves exactly one client with explicit [`ServeOptions`] and a graceful-shutdown future
/// (e.g. `SIGINT`/`SIGTERM`), ensuring socket cleanup and `shutdown_checked()` on signal.
pub async fn serve_once_with_shutdown<F>(
    source: OwnerSource,
    socket: &Path,
    options: ServeOptions,
    shutdown: F,
) -> Result<(), ServeError>
where
    F: std::future::Future<Output = ()>,
{
    let daemon = Daemon::new(source, options).await?;
    let mut daemon_guard = DaemonDropGuard::new(Arc::clone(&daemon));
    let listener = match bind(socket).await {
        Ok(listener) => listener,
        Err(error) => {
            daemon_guard.disarm();
            return daemon.finish_serving(Err(error)).await;
        }
    };
    let _uds_guard = FileCleanup(socket.to_path_buf());
    tracing::info!(
        target: "bleng_server",
        path = %socket.display(),
        "uds carrier listening (single client)"
    );
    tokio::pin!(shutdown);
    let result = tokio::select! {
        accepted = listener.accept() => match accepted {
            Ok((stream, _)) => {
                let session = Arc::clone(&daemon).serve_stream(stream);
                tokio::pin!(session);
                tokio::select! {
                    outcome = &mut session => outcome,
                    () = &mut shutdown => {
                        daemon.begin_shutdown();
                        session.await
                    }
                }
            }
            Err(error) => Err(error.into()),
        },
        () = &mut shutdown => {
            daemon.begin_shutdown();
            Ok(())
        }
    };
    daemon_guard.disarm();
    daemon.finish_serving(result).await
}
