use super::*;
use crate::frame::ClientCodec;
use crate::protocol::{FailureDomain, NotificationModeRequest, ScanFilters, WriteType};
use futures_util::SinkExt;
use std::path::{Path, PathBuf};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio_util::codec::{FramedRead, FramedWrite};

#[path = "disconnect_tests.rs"]
mod disconnect;
#[path = "gatt_tests.rs"]
mod gatt;
#[path = "retirement_tests.rs"]
mod retirement;

impl Daemon {
    fn open_lease(
        self: &Arc<Self>,
        tx: &mpsc::Sender<ServerFrame>,
    ) -> Result<(String, u64, u64, Arc<CloseFlag>), ServeError> {
        let session_token = self.allocate_session_token();
        let close = Arc::new(CloseFlag::new());
        let (id, lease_id) =
            self.attach_or_open_lease(session_token, &close, tx, None)
                .map_err(|err| match err {
                    session::LeaseAttachError::Identity(d)
                    | session::LeaseAttachError::Capacity(d) => ServeError::Socket(d),
                })?;
        Ok((id, lease_id, session_token, close))
    }

    fn reattach(
        self: &Arc<Self>,
        current: &mut String,
        lease_id: u64,
        session_token: u64,
        close: &Arc<CloseFlag>,
        tx: &mpsc::Sender<ServerFrame>,
        requested: &str,
    ) -> Result<u64, String> {
        if requested == current.as_str() {
            return Ok(lease_id);
        }
        let temporary = current.clone();
        self.lock_state().leases.remove(temporary.as_str());
        match self.attach_or_open_lease(session_token, close, tx, Some(requested)) {
            Ok((id, attached_lease_id)) => {
                *current = id;
                Ok(attached_lease_id)
            }
            Err(
                session::LeaseAttachError::Identity(detail)
                | session::LeaseAttachError::Capacity(detail),
            ) => Err(detail),
        }
    }
}

/// The in-memory backend, injected the same way a foreign platform host injects its own.
fn fake() -> OwnerSource {
    OwnerSource::backend(
        std::sync::Arc::new(bleng_backend_in_memory::FakeBackend::new()),
        "fake",
    )
}

fn socket_path(tag: &str) -> PathBuf {
    // Keep the path short: macOS `temp_dir()` can exceed the ~104-byte
    // Unix-domain-socket limit once a filename is appended.
    let path = PathBuf::from("/tmp").join(format!("bleng-{tag}-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

async fn wait_for_socket(path: &Path) {
    for _ in 0..300 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("socket never appeared at {}", path.display());
}

struct Conn {
    write: FramedWrite<OwnedWriteHalf, ClientCodec>,
    read: FramedRead<OwnedReadHalf, ClientCodec>,
}

impl Conn {
    async fn open(path: &Path) -> Self {
        Self::from_stream(UnixStream::connect(path).await.expect("connect"))
    }

    fn from_stream(stream: UnixStream) -> Self {
        let (read, write) = stream.into_split();
        Self {
            write: FramedWrite::new(write, ClientCodec::new()),
            read: FramedRead::new(read, ClientCodec::new()),
        }
    }

    async fn send(&mut self, request: &ClientRequest) {
        self.write.send(request.clone()).await.expect("send frame");
    }

    async fn recv(&mut self) -> ServerFrame {
        // Adapter state is unsolicited and uncorrelated with any command, so it is
        // skipped here: each test asserts the exchange it actually drove.
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(3), self.read.next())
                .await
                .expect("frame timeout")
                .expect("frame present")
                .expect("decode server frame");
            if !matches!(frame, ServerFrame::Adapter { .. }) {
                return frame;
            }
        }
    }

    async fn hello(&mut self, client_id: Option<&str>) -> ServerFrame {
        self.send(&ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: client_id.map(str::to_owned),
        })
        .await;
        self.recv().await
    }
}

fn hello_client_id(frame: &ServerFrame) -> String {
    match frame {
        ServerFrame::Hello { client_id, .. } => client_id.clone(),
        other => panic!("expected hello, got {other:?}"),
    }
}

fn session_of(frame: &ServerFrame) -> String {
    match frame {
        ServerFrame::ScanStarted { session }
        | ServerFrame::Watching { session }
        | ServerFrame::ScanDone { session, .. }
        | ServerFrame::StopRequested { session } => session.clone(),
        other => panic!("expected a scan frame, got {other:?}"),
    }
}

async fn spawn_server(
    socket: &Path,
    options: ServeOptions,
) -> tokio::task::JoinHandle<Result<(), ServeError>> {
    let path = socket.to_path_buf();
    tokio::spawn(async move { serve_with(fake(), &path, options).await })
}

#[tokio::test]
async fn stdio_carrier_speaks_the_same_protocol() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::duplex;

    let daemon = Daemon::new(
        OwnerSource::backend(
            Arc::new(bleng_backend_in_memory::FakeBackend::new()),
            "private-recovery-label",
        ),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");
    // A duplex pipe stands in for a parent process's stdin/stdout.
    let (client_io, server_io) = duplex(64 * 1024);
    let server = {
        let daemon = Arc::clone(&daemon);
        tokio::spawn(async move { daemon.serve_stream(server_io).await })
    };
    let mut framed = Framed::new(client_io, ClientCodec::new());

    // Adapter state is unsolicited: skip it while driving this exchange.
    async fn next_frame(framed: &mut Framed<tokio::io::DuplexStream, ClientCodec>) -> ServerFrame {
        loop {
            match framed.next().await {
                Some(Ok(ServerFrame::Adapter { .. })) => continue,
                Some(Ok(frame)) => return frame,
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    framed
        .send(ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await
        .expect("hello");
    let hello = next_frame(&mut framed).await;
    framed.send(ClientRequest::Status).await.expect("status");
    for frame in [hello, next_frame(&mut framed).await] {
        match frame {
            ServerFrame::Hello {
                backend, platform, ..
            } => {
                assert_eq!(backend, "custom");
                assert_eq!(platform.to_string(), "test");
            }
            other => panic!("expected hello, got {other:?}"),
        }
    }

    framed
        .send(ClientRequest::scan(Some(300)))
        .await
        .expect("scan");
    match next_frame(&mut framed).await {
        ServerFrame::ScanStarted { .. } => {}
        other => panic!("expected scan_started, got {other:?}"),
    }

    let mut saw_event = false;
    let mut saw_done = false;
    while !(saw_event && saw_done) {
        match next_frame(&mut framed).await {
            ServerFrame::Event { .. } => saw_event = true,
            ServerFrame::ScanDone { .. } => saw_done = true,
            other => panic!("unexpected frame {other:?}"),
        }
    }

    framed.send(ClientRequest::Quit).await.expect("quit");
    match next_frame(&mut framed).await {
        ServerFrame::Bye => {}
        other => panic!("expected bye, got {other:?}"),
    }
    drop(framed);

    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("session ended")
        .expect("server task")
        .expect("session result");
    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn the_uds_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let socket = socket_path("mode");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 4,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mode = std::fs::metadata(&socket)
        .expect("socket metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the Unix socket must admit only its owner");

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn scan_filters_reach_the_platform_predicate() {
    let socket = socket_path("filters");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    client.hello(None).await;

    // A service the fake peer does not advertise: the platform predicate excludes it,
    // so the run reports no advertisement at all. If the daemon dropped the filters
    // instead of forwarding them, this frame would arrive.
    client
        .send(&ClientRequest::ScanStart {
            millis: Some(400),
            filters: ScanFilters {
                service_uuids: vec!["1815".to_owned()],
                ..ScanFilters::default()
            },
        })
        .await;
    assert!(matches!(
        client.recv().await,
        ServerFrame::ScanStarted { .. }
    ));
    // The excluded run's only remaining frame is its terminal.
    match client.recv().await {
        ServerFrame::ScanDone { .. } => {}
        ServerFrame::Event { .. } => {
            panic!("a filtered scan must not report the excluded peer")
        }
        other => panic!("unexpected frame {other:?}"),
    }

    // The same peer does match when the caller asks for its service, which proves the
    // previous run was filtered rather than broken.
    client
        .send(&ClientRequest::ScanStart {
            millis: Some(400),
            filters: ScanFilters {
                service_uuids: vec!["fff0".to_owned()],
                ..ScanFilters::default()
            },
        })
        .await;
    assert!(matches!(
        client.recv().await,
        ServerFrame::ScanStarted { .. }
    ));
    let mut matched = false;
    loop {
        match client.recv().await {
            ServerFrame::Event { name, .. } => {
                assert_eq!(name.as_deref(), Some("FakePeripheral"));
                matched = true;
            }
            ServerFrame::ScanDone { .. } => break,
            other => panic!("unexpected frame {other:?}"),
        }
    }
    assert!(matched, "the matching filter still reports the peer");

    // An unusable filter is a request error, never a silently unfiltered scan.
    client
        .send(&ClientRequest::ScanStart {
            millis: Some(400),
            filters: ScanFilters {
                service_uuids: vec!["not-a-uuid".to_owned()],
                ..ScanFilters::default()
            },
        })
        .await;
    match client.recv().await {
        ServerFrame::Error {
            category, failure, ..
        } => {
            assert_eq!(category, ErrorCategory::Request);
            assert!(
                failure.message.contains("not a valid Bluetooth UUID"),
                "{}",
                failure.message
            );
        }
        other => panic!("expected a request error, got {other:?}"),
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

/// A request the daemon can execute
#[tokio::test]
async fn a_second_serve_names_the_live_owner_instead_of_only_failing_to_bind() {
    let socket = socket_path("owner");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 8,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    // A second owner on the same path is refused, and the refusal tells the caller that
    // there is a working daemon to use instead.
    let error = serve_with(fake(), &socket, ServeOptions::default())
        .await
        .expect_err("a second owner must fail closed");
    let message = error.to_string();
    assert!(
        message.contains("already in use by a running `bleng-desktop serve`"),
        "{message}"
    );
    assert!(message.contains("platform test"), "{message}");

    // The probe left no lease behind: the daemon still answers.
    let mut client = Conn::open(&socket).await;
    match client.hello(None).await {
        ServerFrame::Hello { platform, .. } => assert_eq!(platform.to_string(), "test"),
        other => panic!("expected hello, got {other:?}"),
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn a_stale_socket_file_is_reported_not_reclaimed() {
    let socket = socket_path("stale");
    let _ = std::fs::remove_file(&socket);
    // A leftover path with nothing listening: binding fails, and the probe cannot reach
    // a daemon. The daemon must not delete the file and take the name.
    std::fs::write(&socket, b"not a socket").expect("create the stale path");

    let error = serve_with(fake(), &socket, ServeOptions::default())
        .await
        .expect_err("a stale path must fail closed");
    let message = error.to_string();
    assert!(message.contains("nothing answered there"), "{message}");
    assert!(message.contains("remove it or pass --socket"), "{message}");
    assert!(
        std::fs::metadata(&socket).is_ok(),
        "the daemon must not delete a path it did not create"
    );

    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn a_client_can_cancel_the_operation_it_is_waiting_on() {
    let socket = socket_path("cancel");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    client.hello(None).await;

    // Flush once: cancellation must not overtake the first poll of connect, even when
    // all three frames are already buffered. Status still waits for the terminal.
    for request in [
        ClientRequest::Connect {
            request_id: Some("foreground".into()),
            peripheral: bleng_backend_in_memory::environment::BLOCKED_PERIPHERAL_ID.to_string(),
            auto_connect: false,
            timeout_ms: None,
        },
        ClientRequest::Status,
        ClientRequest::Cancel {
            request_id: Some("foreground".into()),
            operation: Some(OperationKind::Connect),
        },
    ] {
        client.write.feed(request).await.unwrap();
    }
    client.write.flush().await.unwrap();

    match client.recv().await {
        ServerFrame::CancelResult {
            operation,
            outcome,
            request_id,
        } => {
            assert_eq!(request_id.as_deref(), Some("foreground"));
            assert_eq!(
                operation.map(|kind| kind.to_string()).as_deref(),
                Some("connect")
            );
            assert_eq!(outcome, CancelOutcome::Requested);
        }
        other => panic!("expected cancel_result, got {other:?}"),
    }

    // The operation's own terminal follows: the fake reports `Cancelled`, so this is the
    // engine's answer rather than a success the daemon made up.
    match client.recv().await {
        ServerFrame::Error {
            category,
            failure,
            request_id,
            ..
        } => {
            assert_eq!(request_id.as_deref(), Some("foreground"));
            // One boundary, two paths: the terminal is the host/engine answering, and `domain`
            // says it was the operation path rather than a refused submission.
            assert_eq!(category, ErrorCategory::Host);
            assert_eq!(failure.domain, FailureDomain::Operation);
            assert!(
                failure.message.to_lowercase().contains("cancel"),
                "expected a cancellation terminal, got {}",
                failure.message
            );
        }
        other => panic!("expected the connect terminal, got {other:?}"),
    }

    // The request that arrived during the operation ran afterwards, in order.
    match client.recv().await {
        ServerFrame::Hello { .. } => {}
        other => panic!("expected the queued status answer, got {other:?}"),
    }

    // And the session is still usable.
    client.send(&ClientRequest::Status).await;
    match client.recv().await {
        ServerFrame::Hello { .. } => {}
        other => panic!("expected hello after the cancel, got {other:?}"),
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn cancel_with_nothing_in_flight_is_answered_not_ignored() {
    let socket = socket_path("cancel-idle");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    client.hello(None).await;
    client
        .send(&ClientRequest::Cancel {
            request_id: None,
            operation: None,
        })
        .await;
    match client.recv().await {
        ServerFrame::CancelResult {
            operation, outcome, ..
        } => {
            assert_eq!(operation, None);
            assert_eq!(outcome, CancelOutcome::NotInFlight);
        }
        other => panic!("expected cancel_result, got {other:?}"),
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn another_client_cannot_cancel_your_operation() {
    let socket = socket_path("cancel-owner");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut owner = Conn::open(&socket).await;
    owner.hello(None).await;
    owner
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: bleng_backend_in_memory::environment::BLOCKED_PERIPHERAL_ID.to_string(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    tokio::time::sleep(Duration::from_millis(150)).await;

    // A second lease has nothing of its own in flight. Its cancel must not reach the
    // first lease's connect: the host is one owner, so "in flight" needs an owner too.
    let mut other = Conn::open(&socket).await;
    other.hello(None).await;
    other
        .send(&ClientRequest::Cancel {
            request_id: None,
            operation: Some(OperationKind::Connect),
        })
        .await;
    match other.recv().await {
        ServerFrame::CancelResult {
            operation, outcome, ..
        } => {
            assert_eq!(operation, None);
            assert_eq!(
                outcome,
                CancelOutcome::NotInFlight,
                "another lease's operation is not ours to cancel"
            );
        }
        other => panic!("expected cancel_result, got {other:?}"),
    }

    // The owner can still cancel its own operation.
    owner
        .send(&ClientRequest::Cancel {
            request_id: None,
            operation: Some(OperationKind::Connect),
        })
        .await;
    match owner.recv().await {
        ServerFrame::CancelResult {
            operation, outcome, ..
        } => {
            assert_eq!(
                operation.map(|kind| kind.to_string()).as_deref(),
                Some("connect")
            );
            assert_eq!(outcome, CancelOutcome::Requested);
        }
        other => panic!("expected cancel_result, got {other:?}"),
    }
    match owner.recv().await {
        ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategory::Host),
        other => panic!("expected the connect terminal, got {other:?}"),
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn a_companion_association_reaches_the_backend_and_is_refused_honestly() {
    let socket = socket_path("companion");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    client.hello(None).await;

    // `query_devices` with invalid UUID filter is a request error before the backend is asked.
    client
        .send(&ClientRequest::QueryDevices {
            kind: bleng_core::DeviceQueryKind::Connected,
            services: vec!["not-a-uuid".to_owned()],
        })
        .await;
    match client.recv().await {
        ServerFrame::Error {
            category, failure, ..
        } => {
            assert_eq!(category, ErrorCategory::Request);
            assert!(
                failure.message.contains("not a valid Bluetooth UUID"),
                "{}",
                failure.message
            );
        }
        other => panic!("expected a request error, got {other:?}"),
    }

    // The session is still usable.
    client.send(&ClientRequest::Status).await;
    match client.recv().await {
        ServerFrame::Hello { .. } => {}
        other => panic!("expected hello, got {other:?}"),
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn one_scan_is_shared_and_a_second_start_is_busy() {
    let socket = socket_path("share");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(300),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut a = Conn::open(&socket).await;
    let id_a = hello_client_id(&a.hello(None).await);
    a.send(&ClientRequest::scan(Some(1200))).await;
    let started = a.recv().await;
    assert!(matches!(started, ServerFrame::ScanStarted { .. }));

    let mut b = Conn::open(&socket).await;
    let _ = b.hello(None).await;
    b.send(&ClientRequest::scan(Some(500))).await;
    match b.recv().await {
        ServerFrame::Busy { owner } => {
            assert!(!owner.is_empty(), "busy owner label must be non-empty");
            assert!(
                owner.starts_with("lease-"),
                "busy owner must be a public lease label, got {owner:?}"
            );
            assert_ne!(
                owner, id_a,
                "busy owner must not disclose another client's secret client_id"
            );
        }
        other => panic!("expected busy, got {other:?}"),
    }
    b.send(&ClientRequest::ScanWatch).await;
    assert!(matches!(b.recv().await, ServerFrame::Watching { .. }));

    let mut saw_event = false;
    loop {
        match a.recv().await {
            ServerFrame::Event { .. } => saw_event = true,
            ServerFrame::ScanDone { .. } => break,
            other => panic!("unexpected owner frame {other:?}"),
        }
    }
    assert!(saw_event, "owner expected an advertisement");
    loop {
        if matches!(b.recv().await, ServerFrame::ScanDone { .. }) {
            break;
        }
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn reattached_owner_keeps_its_lease_within_grace() {
    let socket = socket_path("reattach");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut a = Conn::open(&socket).await;
    let id = hello_client_id(&a.hello(None).await);
    a.send(&ClientRequest::scan(Some(4000))).await;
    assert!(matches!(a.recv().await, ServerFrame::ScanStarted { .. }));
    drop(a);

    tokio::time::sleep(Duration::from_millis(150)).await;

    let mut again = Conn::open(&socket).await;
    match again.hello(Some(&id)).await {
        ServerFrame::Hello {
            client_id, scan, ..
        } => {
            assert_eq!(client_id, id);
            assert!(matches!(scan, ScanState::Active { .. }), "{scan:?}");
        }
        other => panic!("expected hello, got {other:?}"),
    }

    again.send(&ClientRequest::ScanStop).await;
    let mut saw_ok = false;
    let mut saw_done = false;
    while !(saw_ok && saw_done) {
        match again.recv().await {
            ServerFrame::StopRequested { .. } => saw_ok = true,
            ServerFrame::ScanDone { .. } => saw_done = true,
            _ => {}
        }
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

/// Reattaching must restore what the lease still owns, not just the scan: a client
/// Reattaching restores every link the lease still owns, not just the scan.
#[tokio::test]
async fn a_reattached_lease_reports_every_connection_it_still_owns() {
    let socket = socket_path("reattach-two");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    let id = hello_client_id(&client.hello(None).await);

    // First link: the peer an unfiltered scan reports.
    client
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let first = match client.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };

    // Second link: the fake advertises this peer only when a scan asks for its service.
    client
        .send(&ClientRequest::ScanStart {
            millis: Some(600),
            filters: crate::protocol::ScanFilters {
                service_uuids: vec!["fd990000-0000-4000-8000-000000000000".to_owned()],
                ..crate::protocol::ScanFilters::default()
            },
        })
        .await;
    assert!(matches!(
        client.recv().await,
        ServerFrame::ScanStarted { .. }
    ));
    let mut saw_second_peer = false;
    loop {
        match client.recv().await {
            ServerFrame::Event { peripheral, .. } => {
                assert_eq!(peripheral, "97", "the filter selects the second peer only");
                saw_second_peer = true;
            }
            ServerFrame::ScanDone { .. } => break,
            other => panic!("unexpected frame {other:?}"),
        }
    }
    assert!(saw_second_peer, "the filtered scan reports the second peer");
    client
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "97".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let second = match client.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };
    assert_ne!(first, second, "two peers are two connections");
    drop(client);

    tokio::time::sleep(Duration::from_millis(150)).await;

    // Both links belong to one lease, and a reattach reports both, in order.
    let mut again = Conn::open(&socket).await;
    match again.hello(Some(&id)).await {
        ServerFrame::Hello { connections, .. } => {
            assert_eq!(connections, vec![first, second]);
        }
        other => panic!("expected hello, got {other:?}"),
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

/// Reattaching must restore what the lease still owns, not just the scan: a client
/// that lost its socket keeps its connection and subscription across grace.

#[tokio::test]
async fn a_reattached_lease_reports_its_connection_and_subscription() {
    let socket = socket_path("reattach-own");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut first = Conn::open(&socket).await;
    let id = hello_client_id(&first.hello(None).await);
    first
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let connection = match first.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };
    first
        .send(&ClientRequest::DiscoverGatt {
            connection: connection.clone(),
        })
        .await;
    let (session, characteristic) = match first.recv().await {
        ServerFrame::Gatt {
            session, services, ..
        } => (session, services[0].characteristics[0].id.value.to_string()),
        other => panic!("expected gatt, got {other:?}"),
    };
    first
        .send(&ClientRequest::Subscribe {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
            mode: NotificationModeRequest::RequireNotification,
        })
        .await;
    let subscription = match first.recv().await {
        ServerFrame::Subscribed { subscription, .. } => subscription,
        other => panic!("expected subscribed, got {other:?}"),
    };
    drop(first);

    tokio::time::sleep(Duration::from_millis(150)).await;

    let mut again = Conn::open(&socket).await;
    match again.hello(Some(&id)).await {
        ServerFrame::Hello {
            connections,
            subscriptions,
            ..
        } => {
            assert_eq!(
                connections,
                vec![connection.clone()],
                "the link survived grace"
            );
            assert_eq!(subscriptions.len(), 1, "the subscription survived grace");
            let record = &subscriptions[0];
            assert_eq!(record.connection, connection);
            assert_eq!(record.session, session);
            assert_eq!(record.characteristic, characteristic);
            assert_eq!(record.subscription, subscription);
        }
        other => panic!("expected hello, got {other:?}"),
    }

    // The same client can still drive its own resources, and quitting tears them down.
    // A value the subscription produced while the socket was gone may still be queued
    // ahead of the acknowledgement.
    again
        .send(&ClientRequest::Disconnect {
            connection: connection.clone(),
        })
        .await;
    loop {
        match again.recv().await {
            ServerFrame::Disconnected { .. } => break,
            ServerFrame::Notification { .. } | ServerFrame::NotificationEnded { .. } => {}
            other => panic!("expected disconnected, got {other:?}"),
        }
    }
    again.send(&ClientRequest::Quit).await;

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn grace_expiry_stops_the_owned_scan() {
    let socket = socket_path("grace");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    let mut a = Conn::open(&socket).await;
    let _ = a.hello(None).await;
    a.send(&ClientRequest::scan(Some(8000))).await;
    assert!(matches!(a.recv().await, ServerFrame::ScanStarted { .. }));
    drop(a);

    tokio::time::sleep(Duration::from_millis(800)).await;

    let mut b = Conn::open(&socket).await;
    let _ = b.hello(None).await;
    b.send(&ClientRequest::scan(Some(600))).await;
    match b.recv().await {
        ServerFrame::ScanStarted { .. } => {}
        other => panic!("expected the scan to be free after grace, got {other:?}"),
    }
    loop {
        if matches!(b.recv().await, ServerFrame::ScanDone { .. }) {
            break;
        }
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn handshake_requires_hello_and_rejects_version() {
    let socket = socket_path("hello");
    let server = spawn_server(&socket, ServeOptions::default()).await;
    wait_for_socket(&socket).await;

    let mut early = Conn::open(&socket).await;
    early.send(&ClientRequest::scan(None)).await;
    match early.recv().await {
        ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategory::Protocol),
        other => panic!("expected a protocol error, got {other:?}"),
    }

    // v10 silently discards requestId, turning a targeted cancel into a different operation.
    for protocol_version in [10, 12, PROTOCOL_VERSION + 1] {
        let mut bad = Conn::open(&socket).await;
        bad.send(&ClientRequest::Hello {
            protocol_version,
            client_id: None,
        })
        .await;
        match bad.recv().await {
            ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategory::Protocol),
            other => panic!("expected a protocol error for v{protocol_version}, got {other:?}"),
        }
    }

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn uds_reports_capabilities_and_runs_one_scan() {
    let socket = socket_path("once");
    let server_socket = socket.clone();
    let server = tokio::spawn(async move { serve_once(fake(), &server_socket).await });
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    match client.hello(None).await {
        ServerFrame::Hello {
            protocol_version,
            contract_version,
            backend,
            platform,
            scan,
            ..
        } => {
            assert_eq!(protocol_version, PROTOCOL_VERSION);
            assert_eq!(contract_version, bleng_core::BLENG_CONTRACT_VERSION);
            // A canonical-looking injection label still isn't a provider choice.
            assert_eq!(backend, "custom");
            assert_eq!(platform.to_string(), "test");
            assert_eq!(scan, ScanState::Idle);
        }
        other => panic!("expected hello, got {other:?}"),
    }

    client.send(&ClientRequest::scan(Some(500))).await;
    let started = client.recv().await;
    let session = session_of(&started);

    let mut saw_event = false;
    loop {
        match client.recv().await {
            ServerFrame::Event { .. } => saw_event = true,
            ServerFrame::ScanDone {
                session: done,
                failure,
            } => {
                assert_eq!(failure, None);
                assert_eq!(done, session);
                break;
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }
    assert!(saw_event, "expected at least one advertisement");

    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    drop(client);

    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("server finished")
        .expect("server task")
        .expect("serve_once result");
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn connect_discover_read_write_over_uds() {
    let socket = socket_path("gatt");
    let server_socket = socket.clone();
    let server = tokio::spawn(async move { serve_once(fake(), &server_socket).await });
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    let _ = client.hello(None).await;

    client
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };

    client
        .send(&ClientRequest::DiscoverGatt {
            connection: connection.clone(),
        })
        .await;
    let (session, characteristic) = match client.recv().await {
        ServerFrame::Gatt {
            session, services, ..
        } => {
            assert_eq!(services.len(), 1, "one fake service");
            assert_eq!(
                services[0].characteristics.len(),
                1,
                "one fake characteristic"
            );
            assert!(services[0].characteristics[0].properties.readable);
            (session, services[0].characteristics[0].id.value.to_string())
        }
        other => panic!("expected gatt, got {other:?}"),
    };

    client
        .send(&ClientRequest::ReadCharacteristic {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Read { value, .. } => {
            assert_eq!(
                base64_decode(&value).as_deref(),
                Some(b"hello".as_slice()),
                "initial fake value"
            );
        }
        other => panic!("expected read, got {other:?}"),
    }

    client
        .send(&ClientRequest::WriteCharacteristic {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
            value: base64_encode(b"world"),
            write_type: WriteType::WithResponse,
        })
        .await;
    assert!(matches!(client.recv().await, ServerFrame::Written { .. }));

    client
        .send(&ClientRequest::ReadCharacteristic {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Read { value, .. } => {
            assert_eq!(
                base64_decode(&value).as_deref(),
                Some(b"world".as_slice()),
                "read-back of the write"
            );
        }
        other => panic!("expected read, got {other:?}"),
    }

    client
        .send(&ClientRequest::Disconnect {
            connection: connection.clone(),
        })
        .await;
    assert!(matches!(
        client.recv().await,
        ServerFrame::Disconnected { .. }
    ));

    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    drop(client);

    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("server finished")
        .expect("server task")
        .expect("serve_once result");
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn auto_connect_is_refused_by_the_fake_but_one_shot_connects() {
    let socket = socket_path("auto-connect");
    let server_socket = socket.clone();
    let server = tokio::spawn(async move { serve_once(fake(), &server_socket).await });
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    let _ = client.hello(None).await;

    for (peripheral, timeout_ms) in [("invalid", None), ("1", Some(0))] {
        client
            .send(&ClientRequest::Connect {
                request_id: Some(peripheral.into()),
                peripheral: peripheral.into(),
                auto_connect: true,
                timeout_ms,
            })
            .await;
        assert!(matches!(client.recv().await, ServerFrame::Error {
            category: ErrorCategory::Request, request_id: Some(id), ..
        } if id == peripheral));
    }

    // A standing link is not something the fake models: a typed refusal, never a
    // silent one-shot connect.
    client
        .send(&ClientRequest::Connect {
            request_id: Some("standing".into()),
            peripheral: "1".to_owned(),
            auto_connect: true,
            timeout_ms: None,
        })
        .await;
    match client.recv().await {
        ServerFrame::Error {
            category,
            failure,
            request_id,
            ..
        } => {
            assert_eq!(request_id.as_deref(), Some("standing"));
            assert_eq!(category, ErrorCategory::Host);
            assert!(
                failure.message.contains("auto-connect")
                    || failure.message.to_lowercase().contains("not support"),
                "the refusal should name the unsupported request: {}",
                failure.message
            );
        }
        other => panic!("expected a typed refusal, got {other:?}"),
    }

    // The one-shot path still works: the flag is honoured, not dropped.
    client
        .send(&ClientRequest::Connect {
            request_id: Some("once".into()),
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    assert!(
        matches!(client.recv().await, ServerFrame::Connected { request_id: Some(id), .. } if id == "once"),
        "a one-shot connect still succeeds"
    );

    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    drop(client);

    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("server finished")
        .expect("server task")
        .expect("serve_once result");
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn subscribe_receives_notification_then_unsubscribe() {
    let socket = socket_path("notify");
    let server_socket = socket.clone();
    let server = tokio::spawn(async move { serve_once(fake(), &server_socket).await });
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    let _ = client.hello(None).await;

    client
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };

    client
        .send(&ClientRequest::DiscoverGatt {
            connection: connection.clone(),
        })
        .await;
    let (session, characteristic) = match client.recv().await {
        ServerFrame::Gatt {
            session, services, ..
        } => (session, services[0].characteristics[0].id.value.to_string()),
        other => panic!("expected gatt, got {other:?}"),
    };

    client
        .send(&ClientRequest::Subscribe {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
            mode: NotificationModeRequest::RequireNotification,
        })
        .await;
    let subscription = match client.recv().await {
        ServerFrame::Subscribed {
            subscription,
            actual_mode,
            ..
        } => {
            assert_eq!(
                actual_mode.map(|mode| mode.to_string()).as_deref(),
                Some("notification")
            );
            subscription
        }
        other => panic!("expected subscribed, got {other:?}"),
    };

    match client.recv().await {
        ServerFrame::Notification {
            subscription: source,
            value,
            ..
        } => {
            assert_eq!(source, subscription);
            assert_eq!(
                base64_decode(&value).as_deref(),
                Some(b"notify".as_slice()),
                "fake notification value"
            );
        }
        other => panic!("expected notification, got {other:?}"),
    }

    client
        .send(&ClientRequest::Unsubscribe {
            connection,
            session,
            subscription: subscription.clone(),
        })
        .await;
    let mut saw_unsubscribed = false;
    let mut saw_ended = false;
    while !(saw_unsubscribed && saw_ended) {
        match client.recv().await {
            ServerFrame::Unsubscribed { subscription: done } => {
                assert_eq!(done, subscription);
                saw_unsubscribed = true;
            }
            ServerFrame::NotificationEnded { .. } => saw_ended = true,
            other => panic!("unexpected frame {other:?}"),
        }
    }

    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    drop(client);

    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("server finished")
        .expect("server task")
        .expect("serve_once result");
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn passive_disconnect_is_pushed() {
    let socket = socket_path("passive");
    let server_socket = socket.clone();
    let server = tokio::spawn(async move { serve_once(fake(), &server_socket).await });
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    let _ = client.hello(None).await;

    // Peripheral 99 is the fake's flaky peer: it confirms the link, then drops
    // it without any disconnect command.
    client
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "99".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };
    match client.recv().await {
        ServerFrame::ConnectionEnded {
            connection: ended,
            reason: by,
            ..
        } => {
            assert_eq!(ended, connection);
            assert_eq!(by.to_string(), "unrequested");
        }
        other => panic!("expected connection_ended, got {other:?}"),
    }

    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    drop(client);

    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("server finished")
        .expect("server task")
        .expect("serve_once result");
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn overflowed_observer_is_evicted_fail_closed() {
    let daemon = Daemon::new(
        fake(),
        ServeOptions {
            grace: Duration::from_millis(100),
            queue_capacity: 1,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (tx, _rx) = mpsc::channel(1);
    tx.try_send(ServerFrame::Bye).expect("fill the queue");
    let close = Arc::new(CloseFlag::new());
    {
        let mut state = daemon.state.lock().unwrap();
        state.leases.insert(
            "c1".to_owned(),
            Lease {
                sender: tx.clone(),
                close: Arc::clone(&close),
                lease_id: 1,
                session_token: 1,
                hello_completed: true,
                observing: true,
                owner: false,
                grace_since: None,
                connections: HashMap::new(),
                subscriptions: HashMap::new(),
                auto_connects: HashMap::new(),
            },
        );
    }

    let advertisement = AdvertisementObservation {
        scan_session_id: ScanSessionId { value: 1 },
        peripheral_id: bleng_core::PeripheralId { value: 1 },
        local_name: Some("X".to_owned()),
        advertised_services: vec![bleng_core::BluetoothUuid::canonicalize("fff0").expect("uuid")],
        manufacturer_data: Vec::new(),
        service_data: Vec::new(),
        rssi: Some(-50),
        connectable: Some(true),
    };

    let overflowed = daemon.broadcast_event(&advertisement);
    assert_eq!(overflowed, vec![("c1".to_owned(), 1)]);
    let sessions = daemon.evict(overflowed);
    assert!(sessions.is_empty());
    assert!(daemon.state.lock().unwrap().leases.is_empty());

    tokio::time::timeout(Duration::from_secs(1), close.wait())
        .await
        .expect("the overflowed connection is signalled to close");

    let _ = daemon.bleng.shutdown().await;
}

/// A request that names several ids has several ways to be wrong; the error names the one it was.
#[test]
fn a_multi_id_request_names_the_field_it_could_not_parse() {
    assert_eq!(
        crate::serve::parse_ids([("connection", "1"), ("session", "2")]),
        Ok([1, 2])
    );
    assert_eq!(
        crate::serve::parse_ids([
            ("connection", "1"),
            ("session", "2"),
            ("characteristic", "three"),
        ])
        .expect_err("the third id is not decimal"),
        "`characteristic` `three` is not a decimal id"
    );
}

#[tokio::test]
async fn a_client_can_cancel_an_in_flight_gatt_read() {
    let socket = socket_path("cancel-read");
    let backend = Arc::new(bleng_backend_in_memory::FakeBackend::new());
    let server_backend = Arc::clone(&backend);
    let server_socket = socket.clone();
    let server = tokio::spawn(async move {
        serve_with(
            OwnerSource::backend(server_backend, "fake"),
            &server_socket,
            ServeOptions {
                grace: Duration::from_millis(200),
                queue_capacity: 16,
                verbose: false,
            },
        )
        .await
    });
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    client.hello(None).await;

    client
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };

    client
        .send(&ClientRequest::DiscoverGatt {
            connection: connection.clone(),
        })
        .await;
    let (session, characteristic) = match client.recv().await {
        ServerFrame::Gatt {
            session, services, ..
        } => (session, services[0].characteristics[0].id.value.to_string()),
        other => panic!("expected gatt, got {other:?}"),
    };

    backend.hold_next_read();
    client
        .send(&ClientRequest::ReadCharacteristic {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    client
        .send(&ClientRequest::Cancel {
            request_id: None,
            operation: Some(OperationKind::ReadCharacteristic),
        })
        .await;
    match client.recv().await {
        ServerFrame::CancelResult {
            operation, outcome, ..
        } => {
            assert_eq!(operation, Some(OperationKind::ReadCharacteristic));
            assert_eq!(outcome, CancelOutcome::Requested);
        }
        other => panic!("expected cancel_result, got {other:?}"),
    }
    match client.recv().await {
        ServerFrame::Error {
            category, failure, ..
        } => {
            assert_eq!(category, ErrorCategory::Host);
            assert_eq!(failure.domain, FailureDomain::Operation);
            assert!(
                failure.message.to_lowercase().contains("cancel"),
                "expected cancellation terminal, got {}",
                failure.message
            );
        }
        other => panic!("expected read terminal, got {other:?}"),
    }

    // Subsequent reads succeed normally after cancelling the parked read.
    client
        .send(&ClientRequest::ReadCharacteristic {
            connection,
            session,
            characteristic,
        })
        .await;
    assert!(matches!(client.recv().await, ServerFrame::Read { .. }));

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

/// Thin wrapper around [`FakeBackend`] that lets tests hold `auto_connect` and `StartScan`
/// commands and inject unsolicited `AdapterSnapshotChanged` events at deterministic points.
struct ControllableFakeBackend {
    inner: Arc<bleng_backend_in_memory::FakeBackend>,
    ingress: StdMutex<Option<Arc<bleng_core::BackendEventIngressHandle>>>,
    parked_auto_connects: StdMutex<Vec<bleng_core::ConnectCommand>>,
    auto_submissions: std::sync::atomic::AtomicUsize,
    notification_commands: StdMutex<Vec<bleng_core::SetNotificationsCommand>>,
    notification_changed: tokio::sync::Notify,
    auto_connect_arrived: tokio::sync::Notify,
    hold_scan_start: std::sync::atomic::AtomicBool,
    parked_scan_start: StdMutex<Option<bleng_core::StartScanCommand>>,
    scan_start_arrived: tokio::sync::Notify,
    hold_scan_stop: StdMutex<Option<tokio::sync::oneshot::Sender<bleng_core::StopScanCommand>>>,
    invalidate_discovery: std::sync::atomic::AtomicBool,
    hold_connect: std::sync::atomic::AtomicBool,
    parked_connect: StdMutex<Option<bleng_core::ConnectCommand>>,
    connect_arrived: tokio::sync::Notify,
    ignore_connect_cancel: std::sync::atomic::AtomicBool,
    hold_disconnect: StdMutex<Option<tokio::sync::oneshot::Sender<bleng_core::DisconnectCommand>>>,
    reject_cancel: StdMutex<Option<tokio::sync::oneshot::Sender<bleng_core::CommandId>>>,
    disposal_error: StdMutex<Option<BackendError>>,
    residual_resources: StdMutex<Vec<(String, u64)>>,
    dispose_calls: std::sync::atomic::AtomicUsize,
}

impl ControllableFakeBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(bleng_backend_in_memory::FakeBackend::new()),
            ingress: StdMutex::new(None),
            parked_auto_connects: StdMutex::new(Vec::new()),
            auto_submissions: Default::default(),
            notification_commands: Default::default(),
            notification_changed: tokio::sync::Notify::new(),
            auto_connect_arrived: tokio::sync::Notify::new(),
            hold_scan_start: std::sync::atomic::AtomicBool::new(false),
            parked_scan_start: StdMutex::new(None),
            scan_start_arrived: tokio::sync::Notify::new(),
            hold_scan_stop: StdMutex::new(None),
            invalidate_discovery: Default::default(),
            hold_connect: std::sync::atomic::AtomicBool::new(false),
            parked_connect: StdMutex::new(None),
            connect_arrived: tokio::sync::Notify::new(),
            ignore_connect_cancel: std::sync::atomic::AtomicBool::new(false),
            hold_disconnect: StdMutex::new(None),
            reject_cancel: StdMutex::new(None),
            disposal_error: StdMutex::new(None),
            residual_resources: StdMutex::new(Vec::new()),
            dispose_calls: Default::default(),
        })
    }

    fn dispose_count(&self) -> usize {
        self.dispose_calls
            .load(std::sync::atomic::Ordering::Acquire)
    }

    fn hold_next_disconnect(
        &self,
    ) -> tokio::sync::oneshot::Receiver<bleng_core::DisconnectCommand> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(self.hold_disconnect.lock().unwrap().replace(tx).is_none());
        rx
    }

    fn reject_next_cancel(&self) -> tokio::sync::oneshot::Receiver<bleng_core::CommandId> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(self.reject_cancel.lock().unwrap().replace(tx).is_none());
        rx
    }

    fn arm_hold_scan_start(&self) {
        self.hold_scan_start
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn arm_hold_connect(&self, ignore_cancel: bool) {
        self.ignore_connect_cancel
            .store(ignore_cancel, std::sync::atomic::Ordering::Release);
        self.hold_connect
            .store(true, std::sync::atomic::Ordering::Release);
    }

    async fn wait_for_connect(&self) {
        loop {
            let notified = self.connect_arrived.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.parked_connect.lock().unwrap().is_some() {
                return;
            }
            notified.await;
        }
    }

    fn release_connect(&self) {
        let cmd = self
            .parked_connect
            .lock()
            .unwrap()
            .take()
            .expect("parked connect");
        self.inner
            .dispatch(bleng_core::BleCommand::Connect(cmd))
            .expect("release connect into fake backend");
    }

    async fn wait_for_auto_connect(&self) {
        loop {
            let notified = self.auto_connect_arrived.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.parked_auto_connects.lock().unwrap().is_empty() {
                return;
            }
            notified.await;
        }
    }

    fn release_next_auto_connect(&self) {
        let mut cmd = self.parked_auto_connects.lock().unwrap().remove(0);
        cmd.auto_connect = false;
        self.inner
            .dispatch(bleng_core::BleCommand::Connect(cmd))
            .expect("release auto-connect into fake backend");
    }

    async fn wait_for_scan_start(&self) {
        loop {
            let notified = self.scan_start_arrived.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.parked_scan_start.lock().unwrap().is_some() {
                return;
            }
            notified.await;
        }
    }

    fn release_scan_start(&self) {
        let cmd = self
            .parked_scan_start
            .lock()
            .unwrap()
            .take()
            .expect("parked scan start");
        self.inner
            .dispatch(bleng_core::BleCommand::StartScan(cmd))
            .expect("release scan start into fake backend");
    }

    fn emit_adapter_snapshot(&self, snapshot: AdapterSnapshot) {
        if let Some(ingress) = self.ingress.lock().unwrap().as_ref() {
            let _ = ingress.push(bleng_core::BleEvent::AdapterSnapshotChanged {
                command_id: None,
                snapshot,
            });
        }
    }
}

impl BleBackend for ControllableFakeBackend {
    fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
        self.inner.capabilities()
    }

    fn bind_event_ingress(
        &self,
        ingress: Arc<bleng_core::BackendEventIngressHandle>,
    ) -> Result<(), BackendError> {
        *self.ingress.lock().unwrap() = Some(Arc::clone(&ingress));
        self.inner.bind_event_ingress(ingress)
    }

    fn dispatch(
        &self,
        command: bleng_core::BleCommand,
    ) -> Result<(), bleng_core::CommandDispatchError> {
        match command {
            bleng_core::BleCommand::DiscoverGatt(cmd)
                if self
                    .invalidate_discovery
                    .swap(false, std::sync::atomic::Ordering::AcqRel) =>
            {
                self.inner
                    .dispatch(bleng_core::BleCommand::DiscoverGatt(cmd))?;
                let ingress = self.ingress.lock().unwrap().clone().unwrap();
                assert_eq!(
                    ingress.push(bleng_core::BleEvent::GattInvalidated {
                        connection_id: cmd.connection_id,
                        gatt_session_id: cmd.gatt_session_id,
                    }),
                    bleng_core::EventIngressStatus::Delivered
                );
                Ok(())
            }
            bleng_core::BleCommand::Disconnect(cmd) => {
                if let Some(tx) = self.hold_disconnect.lock().unwrap().take() {
                    tx.send(cmd).expect("disconnect receiver");
                    return Ok(());
                }
                self.inner.dispatch(bleng_core::BleCommand::Disconnect(cmd))
            }
            bleng_core::BleCommand::SetNotifications(cmd) => {
                self.inner
                    .dispatch(bleng_core::BleCommand::SetNotifications(cmd))?;
                self.notification_commands.lock().unwrap().push(cmd);
                self.notification_changed.notify_one();
                Ok(())
            }
            bleng_core::BleCommand::Connect(cmd) if cmd.auto_connect => {
                self.auto_submissions
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.parked_auto_connects.lock().unwrap().push(cmd);
                self.auto_connect_arrived.notify_waiters();
                Ok(())
            }
            bleng_core::BleCommand::Connect(cmd)
                if self
                    .hold_connect
                    .swap(false, std::sync::atomic::Ordering::AcqRel) =>
            {
                *self.parked_connect.lock().unwrap() = Some(cmd);
                self.connect_arrived.notify_waiters();
                Ok(())
            }
            bleng_core::BleCommand::StopScan(cmd) => {
                if let Some(tx) = self.hold_scan_stop.lock().unwrap().take() {
                    tx.send(cmd).expect("stop receiver");
                    return Ok(());
                }
                self.inner.dispatch(bleng_core::BleCommand::StopScan(cmd))
            }
            bleng_core::BleCommand::StartScan(cmd)
                if self
                    .hold_scan_start
                    .swap(false, std::sync::atomic::Ordering::AcqRel) =>
            {
                *self.parked_scan_start.lock().unwrap() = Some(cmd);
                self.scan_start_arrived.notify_waiters();
                Ok(())
            }
            other => self.inner.dispatch(other),
        }
    }

    fn cancel_operation(
        &self,
        request: bleng_core::CancelOperationRequest,
    ) -> Result<CancelOutcome, bleng_core::CommandDispatchError> {
        if let Some(tx) = self.reject_cancel.lock().unwrap().take() {
            tx.send(request.target_command_id).expect("cancel receiver");
            return Err(bleng_core::CommandDispatchError::InvalidState {
                detail: "fixture refused cancellation".into(),
            });
        }
        let removed = {
            let mut parked = self.parked_auto_connects.lock().unwrap();
            parked
                .iter()
                .position(|cmd| cmd.command_id == request.target_command_id)
                .map(|index| parked.remove(index))
        };
        if let Some(cmd) = removed {
            if let Some(ingress) = self.ingress.lock().unwrap().as_ref() {
                let error = bleng_core::BleEventError {
                    category: bleng_core::BleErrorCategory::Cancelled,
                    message: "auto-connect cancelled".to_owned(),
                    platform_details: None,
                };
                let _ = ingress.push(bleng_core::BleEvent::ConnectionStateChanged {
                    command_id: Some(cmd.command_id),
                    connection_id: cmd.connection_id,
                    result: bleng_core::ConnectionStateResult::Err {
                        error: error.clone(),
                    },
                });
                let _ = ingress.push(bleng_core::BleEvent::CommandCompleted {
                    command_id: cmd.command_id,
                    error: Some(error),
                });
            }
            return Ok(CancelOutcome::Requested);
        }
        if self
            .ignore_connect_cancel
            .load(std::sync::atomic::Ordering::Acquire)
            && self
                .parked_connect
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|cmd| cmd.command_id == request.target_command_id)
        {
            return Ok(CancelOutcome::AlreadyTerminal);
        }
        self.inner.cancel_operation(request)
    }

    fn dispose(&self) -> Result<(), BackendError> {
        self.dispose_calls
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        *self.ingress.lock().unwrap() = None;
        self.parked_auto_connects.lock().unwrap().clear();
        *self.parked_scan_start.lock().unwrap() = None;
        *self.parked_connect.lock().unwrap() = None;
        self.inner.dispose()?;
        self.disposal_error
            .lock()
            .unwrap()
            .take()
            .map_or(Ok(()), Err)
    }

    fn active_resource_counts(&self) -> Vec<(String, u64)> {
        let mut counts = self.inner.active_resource_counts();
        counts.extend(self.residual_resources.lock().unwrap().iter().cloned());
        counts
    }
}

#[tokio::test]
async fn scan_done_preserves_native_and_unconfirmed_stop_failures_per_session() {
    use bleng_core::{
        BleErrorCategory, BleEvent, BleEventError, EventIngressStatus, ScanStopResult,
    };

    async fn next_done(client: &mut Conn) -> ServerFrame {
        loop {
            match client.recv().await {
                ServerFrame::Event { .. } => continue,
                frame => return frame,
            }
        }
    }

    let backend = ControllableFakeBackend::new();
    let socket = socket_path("scan-failure");
    let path = socket.clone();
    let source = OwnerSource::backend(backend.clone(), "fake");
    let server =
        tokio::spawn(async move { serve_with(source, &path, ServeOptions::default()).await });
    wait_for_socket(&socket).await;
    let mut owner = Conn::open(&socket).await;
    let mut watcher = Conn::open(&socket).await;
    owner.hello(None).await;
    watcher.hello(None).await;
    let ingress = backend.ingress.lock().unwrap().clone().unwrap();
    let error = BleEventError {
        category: BleErrorCategory::Backend,
        message: "scanner failed".into(),
        platform_details: Some(Box::new(bleng_core::PlatformErrorDetails {
            platform: bleng_core::Platform::Android,
            code: Some("3".into()),
            status: Some(3),
            name: None,
            message: None,
            att_code: None,
        })),
    };
    let fail_scan = |scan_id| {
        assert_eq!(
            ingress.push(BleEvent::ScanStopped {
                scan_id,
                result: ScanStopResult::Err {
                    error: error.clone()
                },
            }),
            EventIngressStatus::Delivered
        );
    };
    let failure = OperationFailure::operation("ble.backend", &error.message)
        .with_platform(error.platform_details.clone());
    owner.send(&ClientRequest::scan(None)).await;
    let session = session_of(&owner.recv().await);
    watcher.send(&ClientRequest::ScanWatch).await;
    assert_eq!(
        watcher.recv().await,
        ServerFrame::Watching {
            session: session.clone()
        }
    );
    let first = ScanSessionId {
        value: session.parse().unwrap(),
    };
    fail_scan(first);
    let done = ServerFrame::ScanDone {
        session,
        failure: Some(failure.clone()),
    };
    assert_eq!(next_done(&mut owner).await, done);
    assert_eq!(next_done(&mut watcher).await, done);

    // The timer has stopped pulling advertisements before either of these stops settles.
    for native_end in [true, false] {
        let (tx, rx) = tokio::sync::oneshot::channel();
        *backend.hold_scan_stop.lock().unwrap() = Some(tx);
        owner.send(&ClientRequest::scan(Some(10))).await;
        let session = session_of(&owner.recv().await);
        fail_scan(first); // Late evidence for the old session must not finish this one.
        let stop = tokio::time::timeout(Duration::from_secs(3), rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stop.scan_session_id.value.to_string(), session);
        let expected = if native_end {
            fail_scan(stop.scan_session_id);
            failure.clone()
        } else {
            assert_eq!(
                ingress.push(BleEvent::CommandCompleted {
                    command_id: stop.command_id,
                    error: Some(error.clone()),
                }),
                EventIngressStatus::Delivered
            );
            OperationFailure::operation("bleng.operation.backend", &error.message)
                .with_platform(error.platform_details.clone())
        };
        assert_eq!(
            next_done(&mut owner).await,
            ServerFrame::ScanDone {
                session,
                failure: Some(expected),
            }
        );
    }
    watcher.send(&ClientRequest::Status).await;
    assert!(matches!(watcher.recv().await, ServerFrame::Hello { .. }));
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

async fn expect_id_rejection(client: &mut Conn, code: &str) {
    match client.recv().await {
        ServerFrame::Error {
            category: ErrorCategory::Request,
            failure,
            request_id: None,
            cancel_request_id: None,
        } => {
            assert_eq!(failure.domain, FailureDomain::Input);
            assert_eq!(failure.code, code);
        }
        other => panic!("expected nonterminal {code}, got {other:?}"),
    }
}

#[tokio::test]
async fn request_ids_are_bounded_and_reserved_while_dispatching_or_queued() {
    let socket = socket_path("queued-ids");
    let server_socket = socket.clone();
    let server = tokio::spawn(async move { serve_once(fake(), &server_socket).await });
    wait_for_socket(&socket).await;
    let mut client = Conn::open(&socket).await;
    client.hello(None).await;
    let connect = |id: &str, peripheral: &str| ClientRequest::Connect {
        request_id: Some(id.into()),
        peripheral: peripheral.into(),
        auto_connect: false,
        timeout_ms: None,
    };
    let cancel = |id: &str| ClientRequest::Cancel {
        request_id: Some(id.into()),
        operation: Some(OperationKind::Connect),
    };
    let full = "é".repeat(32);
    let oversized = format!("{full}x");
    for id in ["", oversized.as_str()] {
        client.send(&connect(id, "1")).await;
        expect_id_rejection(&mut client, "invalid_request_id").await;
    }
    let blocked = bleng_backend_in_memory::environment::BLOCKED_PERIPHERAL_ID.to_string();
    client.send(&connect(&full, &blocked)).await;
    client.send(&connect(&full, "1")).await;
    expect_id_rejection(&mut client, "duplicate_request_id").await;
    client.send(&connect("queued", "1")).await;
    client.send(&connect("queued", "2")).await;
    expect_id_rejection(&mut client, "duplicate_request_id").await;
    client.send(&cancel(&oversized)).await;
    expect_id_rejection(&mut client, "invalid_request_id").await;
    client.send(&cancel(&full)).await;
    assert!(matches!(client.recv().await, ServerFrame::CancelResult {
        request_id: Some(id), outcome: CancelOutcome::Requested, ..
    } if id == full));
    assert!(matches!(client.recv().await, ServerFrame::Error {
        request_id: Some(id), category: ErrorCategory::Host, ..
    } if id == full));
    assert!(matches!(client.recv().await, ServerFrame::Connected {
        request_id: Some(id), ..
    } if id == "queued"));
    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn hello_omits_invalidated_subscriptions_before_backlog_is_drained() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(backend.clone(), "fake"),
        ServeOptions::default(),
    )
    .await
    .unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let (owner, lease_id, _, _) = daemon.open_lease(&tx).unwrap();
    let link = daemon
        .bleng
        .begin_connect(1.into())
        .unwrap()
        .wait(2000)
        .await
        .unwrap();
    let db = daemon
        .bleng
        .begin_discover_gatt(link)
        .unwrap()
        .wait(2000)
        .await
        .unwrap();
    let attribute = db.services[0].characteristics[0].id;
    let target = Attribute {
        connection: link.value,
        session: db.gatt_session_id.value,
        characteristic: attribute.value,
    };
    let handoff = daemon
        .bleng
        .begin_enable_notifications_lane(
            link,
            db.gatt_session_id,
            attribute,
            NotificationModeRequest::PlatformDefault,
        )
        .unwrap();
    let id = handoff
        .operation
        .wait(2000)
        .await
        .unwrap()
        .subscription
        .value;
    // Hold back the notification pump so status must not rely on it having consumed Ended.
    daemon.finish_connect(
        &owner,
        lease_id,
        None,
        Some(link.value),
        ServerFrame::Connected {
            connection: link.value.to_string(),
            request_id: None,
        },
    );
    daemon.record_subscription_and_send(
        &owner,
        lease_id,
        id,
        LeaseSubscription {
            target,
            delivery: Arc::clone(&handoff.delivery),
        },
        ServerFrame::Subscribed {
            connection: link.value.to_string(),
            session: target.session.to_string(),
            characteristic: attribute.value.to_string(),
            subscription: id.to_string(),
            actual_mode: None,
        },
    );
    daemon.send_hello(&tx, &owner, lease_id, true).await;
    assert!(
        matches!(rx.try_recv(), Ok(ServerFrame::Hello { subscriptions, .. }) if subscriptions.len() == 1)
    );
    let ingress = backend.ingress.lock().unwrap().clone().unwrap();
    let _ = ingress.push(bleng_core::BleEvent::GattInvalidated {
        connection_id: link,
        gatt_session_id: db.gatt_session_id,
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while !handoff.delivery.is_native_ended() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("invalidation reached notification lane");
    assert!(!daemon.owns_subscription(&owner, lease_id, id));
    daemon.send_hello(&tx, &owner, lease_id, false).await;
    assert!(
        matches!(rx.try_recv(), Ok(ServerFrame::Hello { subscriptions, .. }) if subscriptions.is_empty())
    );
    assert!(matches!(
        handoff.delivery.next_event().await,
        Ok(NotificationEvent::Value { .. })
    ));
    assert!(
        matches!(handoff.delivery.next_event().await, Ok(NotificationEvent::Ended(end)) if end.reason == bleng_core::NotificationEndReason::GattInvalidated)
    );
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn dropped_subscribe_reaps_the_completed_enable_without_publishing() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(backend.clone(), "fake"),
        ServeOptions::default(),
    )
    .await
    .unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let (mut current, mut lease_id, session_token, close) = daemon.open_lease(&tx).unwrap();
    let slot = OperationSlot::new();
    let mut hello = false;
    let mut session = SessionContext {
        daemon: &daemon,
        slot: &slot,
        current: &mut current,
        lease_id: &mut lease_id,
        session_token,
        close: &close,
        tx: &tx,
        hello: &mut hello,
    };
    session
        .dispatch(ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await;
    assert!(matches!(rx.recv().await, Some(ServerFrame::Hello { .. })));
    session
        .dispatch(ClientRequest::Connect {
            peripheral: "1".into(),
            request_id: None,
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let Some(ServerFrame::Connected { connection, .. }) = rx.recv().await else {
        panic!("expected connection")
    };
    session
        .dispatch(ClientRequest::DiscoverGatt {
            connection: connection.clone(),
        })
        .await;
    let Some(ServerFrame::Gatt {
        session: gatt,
        services,
        ..
    }) = rx.recv().await
    else {
        panic!("expected gatt")
    };
    let mut subscribe = Box::pin(session.dispatch(ClientRequest::Subscribe {
        connection,
        session: gatt,
        characteristic: services[0].characteristics[0].id.value.to_string(),
        mode: NotificationModeRequest::RequireNotification,
    }));
    // Poll through submission only. The tracked waiter, not the carrier, owns the result.
    assert!(futures_util::poll!(&mut subscribe).is_pending());
    tokio::time::timeout(
        Duration::from_secs(2),
        backend.notification_changed.notified(),
    )
    .await
    .expect("enable completed");
    drop(subscribe);
    tokio::time::timeout(
        Duration::from_secs(2),
        backend.notification_changed.notified(),
    )
    .await
    .expect("late subscription disabled");
    {
        let commands = backend.notification_commands.lock().unwrap();
        assert_eq!(commands.len(), 2);
        assert!(matches!(
            commands[0].action,
            bleng_core::NotificationAction::Enable { .. }
        ));
        assert_eq!(commands[1].action, bleng_core::NotificationAction::Disable);
        assert_eq!(commands[0].subscription_id, commands[1].subscription_id);
        assert_eq!(commands[0].connection_id, commands[1].connection_id);
        assert_eq!(commands[0].gatt_session_id, commands[1].gatt_session_id);
    }
    assert!(slot.current().is_none());
    assert!(
        daemon.lock_state().leases[&current]
            .subscriptions
            .is_empty()
    );
    assert!(rx.try_recv().is_err());
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn targeted_cancel_removes_only_the_named_queued_connect() {
    let socket = socket_path("cancel-queued");
    let server_socket = socket.clone();
    let server = tokio::spawn(async move { serve_once(fake(), &server_socket).await });
    wait_for_socket(&socket).await;
    let mut client = Conn::open(&socket).await;
    client.hello(None).await;
    let blocked = bleng_backend_in_memory::environment::BLOCKED_PERIPHERAL_ID.to_string();
    for (id, peripheral) in [("busy", blocked.as_str()), ("skip", "1"), ("keep", "1")] {
        client
            .send(&ClientRequest::Connect {
                request_id: Some(id.into()),
                peripheral: peripheral.into(),
                auto_connect: false,
                timeout_ms: None,
            })
            .await;
    }
    let cancel = |id: &str| ClientRequest::Cancel {
        operation: Some(OperationKind::Connect),
        request_id: Some(id.into()),
    };
    client.send(&cancel("skip")).await;
    for expected in ["skip", "busy"] {
        let reply = client.recv().await;
        assert!(
            matches!(&reply, ServerFrame::CancelResult { operation: Some(OperationKind::Connect), outcome: CancelOutcome::Requested, request_id: Some(id) } if id == expected),
            "{reply:?}"
        );
        assert!(
            matches!(client.recv().await, ServerFrame::Error { request_id: Some(id), failure, .. } if id == expected && failure.code == OperationFailure::from(BlengError::Cancelled).code)
        );
        if expected == "skip" {
            client.send(&cancel("skip")).await;
            assert!(matches!(
                client.recv().await,
                ServerFrame::CancelResult {
                    outcome: CancelOutcome::NotInFlight,
                    ..
                }
            ));
            client.send(&cancel("busy")).await;
        }
    }
    assert!(
        matches!(client.recv().await, ServerFrame::Connected { request_id: Some(id), .. } if id == "keep")
    );
    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn auto_connect_limit_refuses_before_backend_submission() {
    let socket = socket_path("auto-limit");
    let backend = ControllableFakeBackend::new();
    let server_backend = Arc::clone(&backend);
    let server_socket = socket.clone();
    let server = tokio::spawn(async move {
        serve_once(OwnerSource::backend(server_backend, "fake"), &server_socket).await
    });
    wait_for_socket(&socket).await;
    let mut client = Conn::open(&socket).await;
    client.hello(None).await;
    for n in 1..=MAX_AUTO_CONNECTS_PER_LEASE + 1 {
        client
            .send(&ClientRequest::Connect {
                request_id: Some(n.to_string()),
                peripheral: n.to_string(),
                auto_connect: true,
                timeout_ms: None,
            })
            .await;
    }
    assert!(
        matches!(client.recv().await, ServerFrame::Error { category: ErrorCategory::Request, request_id: Some(id), .. } if id == (MAX_AUTO_CONNECTS_PER_LEASE + 1).to_string())
    );
    // A subsequent completed operation fences the backend command stream.
    client
        .send(&ClientRequest::QueryDevices {
            kind: crate::protocol::DeviceQueryKind::Connected,
            services: Vec::new(),
        })
        .await;
    assert!(matches!(client.recv().await, ServerFrame::Devices { .. }));
    assert_eq!(
        backend
            .auto_submissions
            .load(std::sync::atomic::Ordering::Relaxed),
        MAX_AUTO_CONNECTS_PER_LEASE
    );
    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn targeted_cancel_only_ends_the_named_auto_connect() {
    let socket = socket_path("auto-ids");
    let backend = ControllableFakeBackend::new();
    let server_backend = Arc::clone(&backend);
    let server_socket = socket.clone();
    let server = tokio::spawn(async move {
        serve_once(OwnerSource::backend(server_backend, "fake"), &server_socket).await
    });
    wait_for_socket(&socket).await;
    let mut client = Conn::open(&socket).await;
    client.hello(None).await;
    for (id, peripheral) in [("first", "97"), ("second", "1")] {
        client
            .send(&ClientRequest::Connect {
                request_id: Some(id.into()),
                peripheral: peripheral.into(),
                auto_connect: true,
                timeout_ms: None,
            })
            .await;
    }
    // Status is a dispatch barrier: both connects must be registered without blocking it.
    client.send(&ClientRequest::Status).await;
    assert!(matches!(client.recv().await, ServerFrame::Hello { .. }));
    for auto_connect in [true, false] {
        client
            .send(&ClientRequest::Connect {
                request_id: Some("first".into()),
                peripheral: "2".into(),
                auto_connect,
                timeout_ms: None,
            })
            .await;
        expect_id_rejection(&mut client, "duplicate_request_id").await;
    }
    let cancel = |id: &str| ClientRequest::Cancel {
        request_id: Some(id.into()),
        operation: Some(OperationKind::Connect),
    };
    client.send(&cancel("unknown")).await;
    assert!(matches!(client.recv().await, ServerFrame::CancelResult {
        request_id: Some(id), outcome: CancelOutcome::NotInFlight, operation: None,
    } if id == "unknown"));
    client.send(&cancel("first")).await;
    let replies = [client.recv().await, client.recv().await];
    assert!(replies.iter().any(|frame| matches!(frame, ServerFrame::CancelResult {
        request_id: Some(id), outcome: CancelOutcome::Requested, operation: Some(OperationKind::Connect),
    } if id == "first")), "{replies:?}");
    assert!(
        replies
            .iter()
            .any(|frame| matches!(frame, ServerFrame::Error {
        request_id: Some(id), category: ErrorCategory::Host, ..
    } if id == "first")),
        "{replies:?}"
    );
    tokio::time::timeout(Duration::from_secs(3), backend.wait_for_auto_connect())
        .await
        .expect("second still pending");
    backend.release_next_auto_connect();
    assert!(
        matches!(client.recv().await, ServerFrame::Connected { request_id: Some(id), .. } if id == "second")
    );
    client.send(&ClientRequest::Quit).await;
    assert_eq!(client.recv().await, ServerFrame::Bye);
    server.await.unwrap().unwrap();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn auto_connect_survives_grace_reattach_and_delivers_connected() {
    let socket = socket_path("auto-reattach");
    let backend = ControllableFakeBackend::new();
    let server_backend = Arc::clone(&backend);
    let server_socket = socket.clone();
    let server = tokio::spawn(async move {
        serve_with(
            OwnerSource::backend(server_backend, "fake"),
            &server_socket,
            ServeOptions {
                grace: Duration::from_secs(5),
                queue_capacity: 16,
                verbose: false,
            },
        )
        .await
    });
    wait_for_socket(&socket).await;

    let mut first = Conn::open(&socket).await;
    let id = hello_client_id(&first.hello(None).await);
    first
        .send(&ClientRequest::Connect {
            request_id: Some("retained".into()),
            peripheral: "1".to_owned(),
            auto_connect: true,
            timeout_ms: None,
        })
        .await;
    tokio::time::timeout(Duration::from_secs(3), backend.wait_for_auto_connect())
        .await
        .expect("auto-connect dispatched");

    // Abruptly disconnect and reattach within the grace window (new session_token, same lease_id).
    drop(first);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut reattached = Conn::open(&socket).await;
    match reattached.hello(Some(&id)).await {
        ServerFrame::Hello { client_id, .. } => assert_eq!(client_id, id),
        other => panic!("expected hello on reattach, got {other:?}"),
    }

    reattached
        .send(&ClientRequest::Connect {
            request_id: Some("retained".into()),
            peripheral: "2".into(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    expect_id_rejection(&mut reattached, "duplicate_request_id").await;

    // Now the peer connects: the reattached client must receive `Connected` and own the link.
    backend.release_next_auto_connect();
    let connection = match reattached.recv().await {
        ServerFrame::Connected {
            connection,
            request_id: Some(id),
        } if id == "retained" => connection,
        other => panic!("expected connected after reattach, got {other:?}"),
    };

    // Proves the connection was recorded under the reattached lease and not torn down.
    reattached
        .send(&ClientRequest::Disconnect {
            connection: connection.clone(),
        })
        .await;
    assert!(matches!(
        reattached.recv().await,
        ServerFrame::Disconnected { connection: done } if done == connection
    ));

    reattached.send(&ClientRequest::Quit).await;
    assert_eq!(reattached.recv().await, ServerFrame::Bye);
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn expired_lease_auto_connect_never_injects_into_reused_custom_client_id() {
    let socket = socket_path("auto-stale");
    let backend = ControllableFakeBackend::new();
    let server_backend = Arc::clone(&backend);
    let server_socket = socket.clone();
    let server = tokio::spawn(async move {
        serve_with(
            OwnerSource::backend(server_backend, "fake"),
            &server_socket,
            ServeOptions {
                grace: Duration::from_millis(120),
                queue_capacity: 16,
                verbose: false,
            },
        )
        .await
    });
    wait_for_socket(&socket).await;

    let mut first = Conn::open(&socket).await;
    assert!(matches!(
        first.hello(Some("custom-reuse")).await,
        ServerFrame::Hello { .. }
    ));
    first
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: true,
            timeout_ms: None,
        })
        .await;
    tokio::time::timeout(Duration::from_secs(3), backend.wait_for_auto_connect())
        .await
        .expect("auto-connect dispatched");
    drop(first);

    // Wait past grace expiry so the first lease is gone and its auto-connect is cancelled.
    tokio::time::sleep(Duration::from_millis(350)).await;

    // A fresh lease reuses the exact same custom client id: it must never see stale frames.
    let mut second = Conn::open(&socket).await;
    match second.hello(Some("custom-reuse")).await {
        ServerFrame::Hello {
            client_id,
            connections,
            ..
        } => {
            assert_eq!(client_id, "custom-reuse");
            assert!(connections.is_empty(), "new lease must start clean");
        }
        other => panic!("expected hello, got {other:?}"),
    }
    second.send(&ClientRequest::Status).await;
    assert!(
        matches!(second.recv().await, ServerFrame::Hello { connections, .. } if connections.is_empty()),
        "no stale Connected/Error frame may arrive before Status answer"
    );

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn scan_start_racing_with_lease_eviction_stops_scan_and_never_orphans() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(Arc::clone(&backend) as Arc<dyn BleBackend>, "fake"),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let session_task = {
        let daemon = Arc::clone(&daemon);
        tokio::spawn(async move { daemon.serve_stream(server_io).await })
    };
    let mut framed = Framed::new(client_io, ClientCodec::new());
    framed
        .send(ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await
        .expect("hello");
    let client_id = match framed.next().await.expect("frame").expect("decode") {
        ServerFrame::Hello { client_id, .. } => client_id,
        other => panic!("expected hello, got {other:?}"),
    };
    let lease_id = daemon
        .lock_state()
        .leases
        .get(&client_id)
        .expect("lease present")
        .lease_id;

    // Hold `StartScan`, send `ScanStart`, then evict the lease while `StartScan` is in flight.
    backend.arm_hold_scan_start();
    framed
        .send(ClientRequest::scan(Some(30_000)))
        .await
        .expect("scan start");
    tokio::time::timeout(Duration::from_secs(3), backend.wait_for_scan_start())
        .await
        .expect("scan start reached backend");

    // Evict the lease before the scan start completes.
    let _ = daemon.evict(vec![(client_id.clone(), lease_id)]);
    backend.release_scan_start();

    let _ = tokio::time::timeout(Duration::from_secs(3), session_task)
        .await
        .expect("evicted session exited");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        daemon.lock_state().scan.is_none(),
        "evicted scan_start must not leave an orphaned ActiveScan"
    );

    // A second client can immediately start a scan (the backend scan was stopped, not orphaned).
    let (client2_io, server2_io) = tokio::io::duplex(64 * 1024);
    let session2 = {
        let daemon = Arc::clone(&daemon);
        tokio::spawn(async move { daemon.serve_stream(server2_io).await })
    };
    let mut framed2 = Framed::new(client2_io, ClientCodec::new());
    framed2
        .send(ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await
        .expect("hello 2");
    assert!(matches!(
        framed2.next().await.expect("frame").expect("decode"),
        ServerFrame::Hello { .. }
    ));
    framed2
        .send(ClientRequest::scan(Some(200)))
        .await
        .expect("scan 2");
    assert!(matches!(
        framed2.next().await.expect("frame").expect("decode"),
        ServerFrame::ScanStarted { .. }
    ));
    framed2.send(ClientRequest::Quit).await.expect("quit 2");
    drop(framed2);
    let _ = tokio::time::timeout(Duration::from_secs(3), session2).await;
    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn pre_hello_adapter_update_never_precedes_hello() {
    let socket = socket_path("pre-hello-adapter");
    let backend = ControllableFakeBackend::new();
    let server_backend = Arc::clone(&backend);
    let server_socket = socket.clone();
    let server = tokio::spawn(async move {
        serve_with(
            OwnerSource::backend(server_backend, "fake"),
            &server_socket,
            ServeOptions {
                grace: Duration::from_millis(200),
                queue_capacity: 16,
                verbose: false,
            },
        )
        .await
    });
    wait_for_socket(&socket).await;

    // Connect over UDS without sending Hello yet, then fire multiple adapter changes.
    let mut client = Conn::open(&socket).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    for state in [
        bleng_core::AdapterState::PoweredOff,
        bleng_core::AdapterState::PoweredOn,
    ] {
        backend.emit_adapter_snapshot(AdapterSnapshot {
            state,
            scan_authorization: bleng_core::AuthorizationState::Authorized,
            connection_authorization: bleng_core::AuthorizationState::Authorized,
            name: Some("PreHelloAdapter".to_owned()),
        });
    }
    tokio::time::sleep(Duration::from_millis(80)).await;

    client
        .send(&ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await;
    // Read the VERY FIRST raw frame without skipping `ServerFrame::Adapter`.
    let first = tokio::time::timeout(Duration::from_secs(3), client.read.next())
        .await
        .expect("first frame timeout")
        .expect("stream open")
        .expect("decode frame");
    assert!(
        matches!(first, ServerFrame::Hello { .. }),
        "first frame must be Hello, never a pre-Hello Adapter frame: {first:?}"
    );

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn cancel_connect_reaches_background_auto_connect_during_foreground_op() {
    let socket = socket_path("cancel-auto-fg");
    let backend = ControllableFakeBackend::new();
    let server_backend = Arc::clone(&backend);
    let server_socket = socket.clone();
    let server = tokio::spawn(async move {
        serve_with(
            OwnerSource::backend(server_backend, "fake"),
            &server_socket,
            ServeOptions {
                grace: Duration::from_millis(200),
                queue_capacity: 16,
                verbose: false,
            },
        )
        .await
    });
    wait_for_socket(&socket).await;

    let mut client = Conn::open(&socket).await;
    client.hello(None).await;

    // Open a real link so we can hold a foreground GATT read while an auto-connect is pending.
    client
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };
    client
        .send(&ClientRequest::DiscoverGatt {
            connection: connection.clone(),
        })
        .await;
    let (session, characteristic) = match client.recv().await {
        ServerFrame::Gatt {
            session, services, ..
        } => (session, services[0].characteristics[0].id.value.to_string()),
        other => panic!("expected gatt, got {other:?}"),
    };

    // Start a pending background auto-connect on peripheral 97.
    client
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "97".to_owned(),
            auto_connect: true,
            timeout_ms: None,
        })
        .await;
    tokio::time::timeout(Duration::from_secs(3), backend.wait_for_auto_connect())
        .await
        .expect("auto-connect registered");

    // Now start a held foreground ReadCharacteristic.
    backend.inner.hold_next_read();
    client
        .send(&ClientRequest::ReadCharacteristic {
            connection,
            session,
            characteristic,
        })
        .await;
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Explicitly cancelling Connect must still reach the background auto-connect!
    client
        .send(&ClientRequest::Cancel {
            request_id: None,
            operation: Some(OperationKind::Connect),
        })
        .await;
    let mut saw_cancel_requested = false;
    let mut saw_auto_error = false;
    while !(saw_cancel_requested && saw_auto_error) {
        match client.recv().await {
            ServerFrame::CancelResult {
                operation, outcome, ..
            } => {
                assert_eq!(operation, Some(OperationKind::Connect));
                assert_eq!(outcome, CancelOutcome::Requested);
                saw_cancel_requested = true;
            }
            ServerFrame::Error { category, .. } => {
                assert_eq!(category, ErrorCategory::Host);
                saw_auto_error = true;
            }
            other => panic!("unexpected frame: {other:?}"),
        }
    }

    // Cancel the foreground read as well to finish cleanly.
    client
        .send(&ClientRequest::Cancel {
            request_id: None,
            operation: Some(OperationKind::ReadCharacteristic),
        })
        .await;
    assert!(matches!(
        client.recv().await,
        ServerFrame::CancelResult {
            request_id: None,
            operation: Some(OperationKind::ReadCharacteristic),
            outcome: CancelOutcome::Requested
        }
    ));

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn partial_startup_failure_unlinks_bound_uds_socket() {
    let socket = socket_path("partial-fail");
    let error = serve_config_with_ready(
        fake(),
        Some(&socket),
        Some(HttpOptions {
            addr: "0.0.0.0:0".parse().expect("non-loopback addr"),
            token_file: None,
        }),
        ServeOptions::default(),
        None,
        |_| {},
    )
    .await
    .expect_err("non-loopback HTTP bind must fail");
    assert!(matches!(error, ServeError::Socket(_)), "{error:?}");
    assert!(
        !socket.exists(),
        "bound UDS socket must be unlinked on partial startup failure"
    );
}

async fn check_grace_churn(rounds: usize) {
    let daemon = Daemon::new(
        fake(),
        ServeOptions {
            grace: Duration::from_secs(3600),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (tx, _rx) = mpsc::channel(1);
    let (id, lease_id, mut token, _) = daemon.open_lease(&tx).unwrap();
    let baseline = daemon.tasks.lock().unwrap().handles.len();
    for _ in 0..rounds {
        daemon.begin_grace(&id, lease_id, token);
        let (mut current, temporary, next_token, close) = daemon.open_lease(&tx).unwrap();
        let attached = daemon
            .reattach(&mut current, temporary, next_token, &close, &tx, &id)
            .unwrap();
        assert_eq!(attached, lease_id);
        // An old carrier can finish concurrently with the new one.
        daemon.release_now(&id, token);
        daemon.begin_grace(&id, lease_id, token);
        let state = daemon.lock_state();
        assert_eq!(state.leases.len(), 1);
        assert!(state.leases[&id].grace_since.is_none());
        token = next_token;
    }
    tokio::task::yield_now().await;
    assert_eq!(
        daemon.tasks.lock().unwrap().handles.len(),
        baseline,
        "reattach retained background tasks"
    );
    daemon.release_now(&id, token);
    assert!(daemon.lock_state().leases.is_empty());
    daemon.shutdown_host().await.unwrap();
}

#[tokio::test]
async fn grace_tracking_is_bounded_by_live_leases() {
    check_grace_churn(32).await;
}

#[tokio::test]
#[ignore = "offline daemon lease churn; run with just test::offline-stress"]
async fn offline_stress_reattach_does_not_accumulate_grace_tasks() {
    check_grace_churn(4096).await;
}

#[tokio::test]
async fn reattach_before_hello_blocks_scan_events_done_and_send_to_lease() {
    let daemon = Daemon::new(
        fake(),
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (tx1, _rx1) = mpsc::channel(16);
    let (id, lease_id, session_token, _close1) = daemon.open_lease(&tx1).expect("open lease 1");
    let scan_session = ScanSessionId { value: 42 };
    {
        let mut state = daemon.lock_state();
        let lease = state.leases.get_mut(&id).expect("lease 1");
        lease.hello_completed = true;
        lease.observing = true;
        lease.owner = true;
        let (active, _controls) =
            ActiveScan::new(scan_session, id.clone(), lease_id, lease.public_label());
        state.scan = Some(active);
    }

    // Disconnect abruptly into grace, then reattach with a fresh channel BEFORE `send_hello`.
    daemon.begin_grace(&id, lease_id, session_token);
    let (tx2, mut rx2) = mpsc::channel(16);
    let (mut current2, tmp_lease_id, session_token2, close2) =
        daemon.open_lease(&tx2).expect("open lease 2");
    let reattached_lease_id = daemon
        .reattach(
            &mut current2,
            tmp_lease_id,
            session_token2,
            &close2,
            &tx2,
            &id,
        )
        .expect("reattach succeeds");
    assert_eq!(reattached_lease_id, lease_id);

    // While `hello_completed == false`, scan events, `send_to_lease`, and `ScanDone` must NOT
    // enqueue ahead of `ServerFrame::Hello`.
    let advertisement = AdvertisementObservation {
        scan_session_id: scan_session,
        peripheral_id: bleng_core::PeripheralId { value: 1 },
        local_name: Some("PreHelloPeer".to_owned()),
        advertised_services: vec![bleng_core::BluetoothUuid::canonicalize("fff0").expect("uuid")],
        manufacturer_data: Vec::new(),
        service_data: Vec::new(),
        rssi: Some(-55),
        connectable: Some(true),
    };
    assert!(daemon.broadcast_event(&advertisement).is_empty());
    assert!(matches!(
        daemon.send_to_lease(
            &id,
            lease_id,
            ServerFrame::Notification {
                connection: "1".to_owned(),
                session: "1".to_owned(),
                characteristic: "1".to_owned(),
                subscription: "1".to_owned(),
                value: base64_encode(b"early"),
            },
        ),
        LeaseSend::Unavailable
    ));
    assert!(daemon.finish_scan(scan_session, None).is_empty());
    assert!(
        matches!(rx2.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
        "no frames may be enqueued ahead of Hello after reattach()"
    );

    // Now complete Hello: the very first frame on `rx2` must be `ServerFrame::Hello`.
    daemon.send_hello(&tx2, &id, lease_id, true).await;
    assert!(
        matches!(
            rx2.try_recv(),
            Ok(ServerFrame::Hello {
                scan: ScanState::Idle,
                ..
            })
        ),
        "first frame after reattach must be ServerFrame::Hello"
    );

    // Once Hello has completed, `send_to_lease` delivers normally.
    assert!(matches!(
        daemon.send_to_lease(
            &id,
            lease_id,
            ServerFrame::Notification {
                connection: "1".to_owned(),
                session: "1".to_owned(),
                characteristic: "1".to_owned(),
                subscription: "1".to_owned(),
                value: base64_encode(b"after"),
            },
        ),
        LeaseSend::Sent
    ));
    assert!(matches!(
        rx2.try_recv(),
        Ok(ServerFrame::Notification { .. })
    ));

    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn scan_start_lost_race_stops_losing_scan_even_if_dispatch_dropped() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(Arc::clone(&backend) as Arc<dyn BleBackend>, "fake"),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 1,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (tx, _rx) = mpsc::channel(1);
    let (id, lease_id, session_token, _close) = daemon.open_lease(&tx).expect("open lease");
    {
        let mut state = daemon.lock_state();
        state.leases.get_mut(&id).expect("lease").hello_completed = true;
    }

    // Hold `StartScan` in the backend, then insert a competing winning scan so this client
    // lands in `StartOutcome::Lost` with a full `tx` channel (blocking `send_frame(Busy).await`).
    backend.arm_hold_scan_start();
    let slot = OperationSlot::new();
    let mut start_fut = Box::pin(daemon.scan_start(
        scan::ScanClient {
            slot: &slot,
            current: &id,
            lease_id,
            session_token,
            tx: &tx,
        },
        Some(30_000),
        ScanOptions::default(),
    ));

    // Poll until `StartScan` reaches the backend.
    tokio::select! {
        _ = &mut start_fut => panic!("scan_start should be parked waiting on backend"),
        () = backend.wait_for_scan_start() => {}
    }

    // Simulate another lease winning the race and filling `tx` so `send_frame(Busy).await` blocks.
    {
        let mut state = daemon.lock_state();
        let (active, _controls) = ActiveScan::new(
            ScanSessionId { value: 999 },
            "other".to_owned(),
            999,
            "lease-999".to_owned(),
        );
        state.scan = Some(active);
    }
    tx.try_send(ServerFrame::Bye).expect("fill tx queue");

    backend.release_scan_start();

    // Let `start_fut` make progress into `StartOutcome::Lost` and park on `send_frame(Busy).await`,
    // then DROP `start_fut`!
    let timed_out = tokio::time::timeout(Duration::from_millis(120), &mut start_fut)
        .await
        .is_err();
    assert!(timed_out, "scan_start should park on full tx sending Busy");
    drop(start_fut);

    // Wait briefly for the tracked `stop_scan_best_effort` task to stop the losing physical scan.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let scans = backend
            .active_resource_counts()
            .into_iter()
            .find(|(kind, _)| kind == "scans")
            .map(|(_, count)| count)
            .unwrap_or(0);
        if scans == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "losing scan was orphaned after dropping dispatch: active scans = {scans}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn connect_timeout_reaps_late_completed_connection() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(Arc::clone(&backend) as Arc<dyn BleBackend>, "fake"),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let session_task = {
        let daemon = Arc::clone(&daemon);
        tokio::spawn(async move { daemon.serve_stream(server_io).await })
    };
    let mut framed = Framed::new(client_io, ClientCodec::new());
    framed
        .send(ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await
        .expect("hello");
    assert!(matches!(
        framed.next().await.expect("frame").expect("decode"),
        ServerFrame::Hello { .. }
    ));

    // Hold Connect and have cancel return `AlreadyTerminal` (simulating cancel-vs-completion race).
    backend.arm_hold_connect(true);
    framed
        .send(ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: Some(50),
        })
        .await
        .expect("connect");
    tokio::time::timeout(Duration::from_secs(2), backend.wait_for_connect())
        .await
        .expect("connect reached backend");

    // Client receives Timeout error.
    match framed.next().await.expect("frame").expect("decode") {
        ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategory::Host),
        other => panic!("expected host timeout error, got {other:?}"),
    }

    // Now the physical connect completes late into `bleng`: daemon's timeout reaper must tear it down.
    backend.release_connect();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let connections = backend
            .active_resource_counts()
            .into_iter()
            .find(|(kind, _)| kind == "connections")
            .map(|(_, count)| count)
            .unwrap_or(0);
        if connections == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "late-completed connection was leaked after Connect timeout: {connections}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    framed.send(ClientRequest::Quit).await.expect("quit");
    drop(framed);
    let _ = tokio::time::timeout(Duration::from_secs(2), session_task).await;
    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn orphan_scan_guard_drop_outside_tokio_runtime_does_not_panic() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(Arc::clone(&backend) as Arc<dyn BleBackend>, "fake"),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (tx, _rx) = mpsc::channel(16);
    let (id, lease_id, session_token, _close) = daemon.open_lease(&tx).expect("open lease");
    backend.arm_hold_scan_start();

    let slot = OperationSlot::new();
    let daemon_for_fut = Arc::clone(&daemon);
    let id_for_fut = id.clone();
    let mut start_fut = Box::pin(async move {
        daemon_for_fut
            .scan_start(
                scan::ScanClient {
                    slot: &slot,
                    current: &id_for_fut,
                    lease_id,
                    session_token,
                    tx: &tx,
                },
                Some(30_000),
                ScanOptions::default(),
            )
            .await
    });

    tokio::select! {
        _ = &mut start_fut => panic!("scan_start should wait on held backend"),
        () = backend.wait_for_scan_start() => {}
    }

    // Dropping the future (and its `OrphanScanGuard`) on a non-Tokio thread must NOT panic.
    let drop_result = std::thread::spawn(move || {
        drop(start_fut);
    })
    .join();
    assert!(
        drop_result.is_ok(),
        "OrphanScanGuard::drop panicked outside a Tokio runtime"
    );

    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn dropping_scan_start_after_backend_completion_still_reaps_physical_scan() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(Arc::clone(&backend) as Arc<dyn BleBackend>, "fake"),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (tx, _rx) = mpsc::channel(16);
    let (id, lease_id, session_token, _close) = daemon.open_lease(&tx).expect("open lease");
    backend.arm_hold_scan_start();

    let slot = OperationSlot::new();
    let daemon_for_fut = Arc::clone(&daemon);
    let id_for_fut = id.clone();
    let mut start_fut = Box::pin(async move {
        daemon_for_fut
            .scan_start(
                scan::ScanClient {
                    slot: &slot,
                    current: &id_for_fut,
                    lease_id,
                    session_token,
                    tx: &tx,
                },
                Some(30_000),
                ScanOptions::default(),
            )
            .await
    });

    tokio::select! {
        _ = &mut start_fut => panic!("scan_start should wait on held backend"),
        () = backend.wait_for_scan_start() => {}
    }

    // Complete the scan in the backend and let the waiter task consume `ResultSlot` and push
    // `Ok(session)` into the oneshot channel WITHOUT polling `start_fut` again.
    backend.release_scan_start();
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Now drop `start_fut` without polling: `ReapOnDrop` must recover `Ok(session)` from the
    // oneshot channel and stop the physical scan (never hitting `OperationResultConsumed`).
    drop(start_fut);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let scans = backend
            .active_resource_counts()
            .into_iter()
            .find(|(kind, _)| kind == "scans")
            .map(|(_, count)| count)
            .unwrap_or(0);
        if scans == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "completed scan was leaked after future drop: scans={scans}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn dropped_serve_once_shuts_down_bleng_and_breaks_daemon_cycle() {
    let socket = socket_path("drop-serve-once");
    let backend = ControllableFakeBackend::new();
    let task = tokio::spawn({
        let backend = Arc::clone(&backend) as Arc<dyn BleBackend>;
        let socket = socket.clone();
        async move {
            serve_once_with_options(
                OwnerSource::backend(backend, "fake"),
                &socket,
                ServeOptions {
                    grace: Duration::from_millis(200),
                    queue_capacity: 16,
                    verbose: false,
                },
            )
            .await
        }
    });
    wait_for_socket(&socket).await;

    // Aborting the server task must run `DaemonDropGuard` and dispose the backend instead of
    // leaking an `Arc<Daemon>` reference cycle.
    task.abort();
    let _ = task.await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while backend.dispose_count() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "dropping serve_once_with_options did not dispose backend"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(backend.dispose_count(), 1);
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn reattaching_grace_lease_at_capacity_does_not_evict_itself() {
    let socket = socket_path("reattach-at-cap");
    let server = spawn_server(
        &socket,
        ServeOptions {
            grace: Duration::from_secs(30),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await;
    wait_for_socket(&socket).await;

    // Open `first` with a live connection, then drop it into grace so it is the oldest grace
    // lease in the table (the exact eviction victim if connect allocated a temp lease pre-Hello).
    let mut first = Conn::open(&socket).await;
    let first_id = hello_client_id(&first.hello(None).await);
    first
        .send(&ClientRequest::Connect {
            request_id: None,
            peripheral: "1".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        })
        .await;
    let first_conn = match first.recv().await {
        ServerFrame::Connected { connection, .. } => connection,
        other => panic!("expected connected, got {other:?}"),
    };
    drop(first);

    // Fill the remaining `MAX_TOTAL_LEASES - 1` slots with grace leases (dropping each carrier
    // immediately so we stay well within `MAX_CONCURRENT_SESSIONS`).
    for _ in 1..MAX_TOTAL_LEASES {
        let mut c = Conn::open(&socket).await;
        let _ = hello_client_id(&c.hello(None).await);
        drop(c);
    }
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Reattaching `first_id` at `MAX_TOTAL_LEASES` capacity must reuse its grace slot in-place
    // rather than allocating a temp lease on connect and evicting `first_id` before `Hello`.
    let mut rejoined = Conn::open(&socket).await;
    match rejoined.hello(Some(&first_id)).await {
        ServerFrame::Hello {
            client_id,
            connections,
            ..
        } => {
            assert_eq!(client_id, first_id);
            assert_eq!(
                connections,
                vec![first_conn],
                "grace lease must be reattached with its connection, not self-evicted"
            );
        }
        other => panic!("expected reattached Hello, got {other:?}"),
    }

    drop(rejoined);
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn spawn_tracked_after_abort_refuses_new_tasks_and_allows_backend_disposal() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(Arc::clone(&backend) as Arc<dyn BleBackend>, "fake"),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    daemon.begin_shutdown();
    daemon.abort_tracked_tasks();

    // After `abort_tracked_tasks()` marks `TrackedTasks::closed = true`, any late `spawn_tracked`
    // carrying `Arc<Daemon>` must drop its future immediately instead of resurrecting a reference
    // cycle that prevents `Bleng::drop` and backend disposal.
    let late = Arc::clone(&daemon);
    daemon.spawn_tracked(async move {
        let _pin = late;
        std::future::pending::<()>().await;
    });
    drop(daemon);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while backend.dispose_count() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "late spawn_tracked leaked Arc<Daemon> and prevented backend disposal"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(backend.dispose_count(), 1);
}

#[tokio::test]
async fn probe_owner_times_out_when_listener_stalls_without_reply() {
    let socket = socket_path("probe-timeout");
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind");
    let accept_task = tokio::spawn(async move {
        let _accepted = listener.accept().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let started = tokio::time::Instant::now();
    let probed = super::probe_owner(&socket).await;
    assert_eq!(probed, None);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "probe_owner must stay bounded even when peer never replies"
    );

    accept_task.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn serve_once_with_shutdown_unlinks_socket_and_disposes_backend_on_signal() {
    let socket = socket_path("once-shutdown");
    let backend = ControllableFakeBackend::new();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn({
        let socket = socket.clone();
        let backend = Arc::clone(&backend);
        async move {
            super::serve_once_with_shutdown(
                OwnerSource::backend(backend as Arc<dyn BleBackend>, "fake"),
                &socket,
                ServeOptions {
                    grace: Duration::from_millis(200),
                    queue_capacity: 16,
                    verbose: false,
                },
                async move {
                    let _ = stop_rx.await;
                },
            )
            .await
        }
    });

    wait_for_socket(&socket).await;
    let _ = stop_tx.send(());
    server.await.expect("join").expect("clean shutdown");
    assert!(!socket.exists(), "socket must be unlinked on shutdown");
    assert_eq!(backend.dispose_count(), 1);
}

#[tokio::test]
async fn daemon_wide_auto_connect_cap_prevents_multi_lease_waiter_exhaustion() {
    let socket = socket_path("auto-global-limit");
    let backend = ControllableFakeBackend::new();
    let server_backend = Arc::clone(&backend);
    let server_socket = socket.clone();
    let server = tokio::spawn(async move {
        serve_with(
            OwnerSource::backend(server_backend, "fake"),
            &server_socket,
            ServeOptions {
                grace: Duration::from_millis(200),
                queue_capacity: 16,
                verbose: false,
            },
        )
        .await
    });
    wait_for_socket(&socket).await;

    let mut client_a = Conn::open(&socket).await;
    let mut client_b = Conn::open(&socket).await;
    let mut client_c = Conn::open(&socket).await;
    client_a.hello(None).await;
    client_b.hello(None).await;
    client_c.hello(None).await;

    // Two clients fill MAX_TOTAL_AUTO_CONNECTS (16 + 16 = 32).
    for n in 1..=MAX_AUTO_CONNECTS_PER_LEASE {
        client_a
            .send(&ClientRequest::Connect {
                request_id: Some(format!("a-{n}")),
                peripheral: n.to_string(),
                auto_connect: true,
                timeout_ms: None,
            })
            .await;
    }
    for n in 1..=MAX_AUTO_CONNECTS_PER_LEASE {
        client_b
            .send(&ClientRequest::Connect {
                request_id: Some(format!("b-{n}")),
                peripheral: (100 + n).to_string(),
                auto_connect: true,
                timeout_ms: None,
            })
            .await;
    }
    // Fence both clients so all 32 auto-connects are registered before client_c tries #33.
    client_a
        .send(&ClientRequest::QueryDevices {
            kind: crate::protocol::DeviceQueryKind::Connected,
            services: Vec::new(),
        })
        .await;
    assert!(matches!(client_a.recv().await, ServerFrame::Devices { .. }));
    client_b
        .send(&ClientRequest::QueryDevices {
            kind: crate::protocol::DeviceQueryKind::Connected,
            services: Vec::new(),
        })
        .await;
    assert!(matches!(client_b.recv().await, ServerFrame::Devices { .. }));

    // Client C's 1st auto-connect exceeds daemon-wide MAX_TOTAL_AUTO_CONNECTS (32), while
    // ordinary foreground requests still succeed cleanly.
    client_c
        .send(&ClientRequest::Connect {
            request_id: Some("c-1".into()),
            peripheral: "301".into(),
            auto_connect: true,
            timeout_ms: None,
        })
        .await;
    let frame = client_c.recv().await;
    assert!(
        matches!(
            frame,
            ServerFrame::Error {
                category: ErrorCategory::Request,
                request_id: Some(ref id),
                ..
            } if id == "c-1"
        ),
        "expected daemon-wide auto_connect cap rejection, got {frame:?}"
    );
    client_c
        .send(&ClientRequest::QueryDevices {
            kind: crate::protocol::DeviceQueryKind::Connected,
            services: Vec::new(),
        })
        .await;
    assert!(matches!(client_c.recv().await, ServerFrame::Devices { .. }));

    assert_eq!(
        backend
            .auto_submissions
            .load(std::sync::atomic::Ordering::Relaxed),
        MAX_TOTAL_AUTO_CONNECTS
    );

    for client in [&mut client_a, &mut client_b, &mut client_c] {
        client.send(&ClientRequest::Quit).await;
        assert_eq!(client.recv().await, ServerFrame::Bye);
    }
    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn scan_stop_returns_stop_requested_when_auto_stop_is_already_draining() {
    let backend = ControllableFakeBackend::new();
    let daemon = Daemon::new(
        OwnerSource::backend(Arc::clone(&backend) as Arc<dyn BleBackend>, "fake"),
        ServeOptions {
            grace: Duration::from_millis(200),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (tx, mut rx) = mpsc::channel(16);
    let (id, lease_id, session_token, _close) = daemon.open_lease(&tx).expect("open lease");
    {
        let mut state = daemon.lock_state();
        state.leases.get_mut(&id).expect("lease").hello_completed = true;
    }

    let slot = OperationSlot::new();
    let control = daemon
        .scan_start(
            scan::ScanClient {
                slot: &slot,
                current: &id,
                lease_id,
                session_token,
                tx: &tx,
            },
            Some(30_000),
            ScanOptions::default(),
        )
        .await;
    assert!(matches!(control, Control::Continue));
    let started_session = match rx.recv().await {
        Some(ServerFrame::ScanStarted { session }) => session,
        other => panic!("expected ScanStarted, got {other:?}"),
    };

    // Simulate `run_scan` entering its bounded-window auto-stop drain loop right as the owner
    // sends `ScanStop`.
    {
        let state = daemon.lock_state();
        state
            .scan
            .as_ref()
            .expect("active scan")
            .stopping
            .store(true, std::sync::atomic::Ordering::Release);
    }

    let stop_control = daemon.scan_stop(&slot, &id, lease_id, &tx).await;
    assert!(matches!(stop_control, Control::Continue));
    assert_eq!(
        rx.recv().await,
        Some(ServerFrame::StopRequested {
            session: started_session,
        })
    );

    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn probe_owner_drains_bye_so_daemon_releases_lease_immediately() {
    let socket = socket_path("probe-clean-quit");
    let backend = Arc::new(bleng_backend_in_memory::FakeBackend::new());
    let daemon = Daemon::new(
        OwnerSource::backend(backend, "fake"),
        ServeOptions {
            grace: Duration::from_secs(10),
            queue_capacity: 16,
            verbose: false,
        },
    )
    .await
    .expect("daemon");

    let (_guard, _uds) = unix::start_uds(Arc::clone(&daemon), &socket)
        .await
        .expect("start uds");

    let answer = unix::probe_owner(&socket).await;
    assert!(answer.is_some(), "probe_owner must identify live daemon");

    // Clean Quit must remove the lease immediately instead of holding it in the 10s grace window.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if daemon.lock_state().leases.is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "probe_owner must not leave a grace lease behind"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn probe_owner_preserves_received_hello_when_bye_drain_is_slow() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::UnixListener;
    use tokio_util::codec::Framed;

    let socket = socket_path("probe-slow-bye");
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).expect("bind test uds");

    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut framed = Framed::new(stream, crate::frame::ServerCodec::new());
        let _hello = framed.next().await;
        // Reply after 350ms (within the 500ms probe window), then stall without sending Bye
        // so the 200ms Bye drain extends past 500ms total wall time.
        tokio::time::sleep(Duration::from_millis(350)).await;
        framed
            .send(ServerFrame::Hello {
                protocol_version: PROTOCOL_VERSION,
                contract_version: bleng_core::BLENG_CONTRACT_VERSION,
                backend: "custom".to_owned(),
                client_id: "slow-bye-peer".to_owned(),
                platform: bleng_core::Platform::Test,
                adapter: bleng_core::AdapterSnapshot {
                    state: bleng_core::AdapterState::PoweredOn,
                    scan_authorization: bleng_core::AuthorizationState::Authorized,
                    connection_authorization: bleng_core::AuthorizationState::Authorized,
                    name: None,
                },
                scan: ScanState::Idle,
                connections: Vec::new(),
                subscriptions: Vec::new(),
            })
            .await
            .expect("send hello");
        let _quit = framed.next().await;
        tokio::time::sleep(Duration::from_millis(400)).await;
    });

    let answer = unix::probe_owner(&socket).await;
    assert!(
        answer
            .as_deref()
            .is_some_and(|text| text.contains("slow-bye-peer")),
        "slow Bye drain must not discard an already-received Hello: {answer:?}"
    );

    let _ = peer.await;
    let _ = std::fs::remove_file(&socket);
}
