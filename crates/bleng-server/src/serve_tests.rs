use super::*;
use crate::frame::ClientCodec;
use crate::protocol::{NotificationModeDto, ScanFilters, WriteTypeDto};
use std::path::PathBuf;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio_util::codec::{FramedRead, FramedWrite};

/// The in-memory backend, injected the same way a foreign platform host injects its own.
fn fake() -> OwnerSource {
    OwnerSource::backend(
        std::sync::Arc::new(blehub_testkit::environment::FakeBackend::new()),
        "fake",
    )
}

fn socket_path(tag: &str) -> PathBuf {
    // Keep the path short: macOS `temp_dir()` can exceed the ~104-byte
    // Unix-domain-socket limit once a filename is appended.
    let path = PathBuf::from("/tmp").join(format!("blehub-{tag}-{}.sock", std::process::id()));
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
        let stream = UnixStream::connect(path).await.expect("connect");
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
        | ServerFrame::ScanDone { session }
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
        fake(),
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
    match next_frame(&mut framed).await {
        ServerFrame::Hello { platform, .. } => assert_eq!(platform.to_string(), "test"),
        other => panic!("expected hello, got {other:?}"),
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
            category, message, ..
        } => {
            assert_eq!(category, ErrorCategoryDto::Request);
            assert!(message.contains("not a valid Bluetooth UUID"), "{message}");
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

    // This peer never answers, so the connect stays in flight; the request sent after it
    // is queued and must run in arrival order once the operation ends.
    client
        .send(&ClientRequest::Connect {
            peripheral: blehub_testkit::environment::BLOCKED_PERIPHERAL_ID.to_string(),
            auto_connect: false,
        })
        .await;
    client.send(&ClientRequest::Status).await;
    // Let the daemon claim the operation before the cancel arrives.
    tokio::time::sleep(Duration::from_millis(150)).await;
    client
        .send(&ClientRequest::Cancel {
            operation: Some(OperationKindDto::Connect),
        })
        .await;

    match client.recv().await {
        ServerFrame::CancelResult {
            operation,
            cancelled,
        } => {
            assert_eq!(
                operation.map(|kind| kind.to_string()).as_deref(),
                Some("connect")
            );
            assert!(cancelled, "the platform accepted the cancellation");
        }
        other => panic!("expected cancel_result, got {other:?}"),
    }

    // The operation's own terminal follows: the fake reports `Cancelled`, so this is the
    // engine's answer rather than a success the daemon made up.
    match client.recv().await {
        ServerFrame::Error {
            category, message, ..
        } => {
            assert_eq!(category, ErrorCategoryDto::Connect);
            assert!(
                message.to_lowercase().contains("cancel"),
                "expected a cancellation terminal, got {message}"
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
        .send(&ClientRequest::Cancel { operation: None })
        .await;
    match client.recv().await {
        ServerFrame::CancelResult {
            operation,
            cancelled,
        } => {
            assert_eq!(operation, None);
            assert!(!cancelled);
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
            peripheral: blehub_testkit::environment::BLOCKED_PERIPHERAL_ID.to_string(),
            auto_connect: false,
        })
        .await;
    tokio::time::sleep(Duration::from_millis(150)).await;

    // A second lease has nothing of its own in flight. Its cancel must not reach the
    // first lease's connect: the host is one owner, so "in flight" needs an owner too.
    let mut other = Conn::open(&socket).await;
    other.hello(None).await;
    other
        .send(&ClientRequest::Cancel {
            operation: Some(OperationKindDto::Connect),
        })
        .await;
    match other.recv().await {
        ServerFrame::CancelResult {
            operation,
            cancelled,
        } => {
            assert_eq!(operation, None);
            assert!(
                !cancelled,
                "another lease's operation is not ours to cancel"
            );
        }
        other => panic!("expected cancel_result, got {other:?}"),
    }

    // The owner can still cancel its own operation.
    owner
        .send(&ClientRequest::Cancel {
            operation: Some(OperationKindDto::Connect),
        })
        .await;
    match owner.recv().await {
        ServerFrame::CancelResult {
            operation,
            cancelled,
        } => {
            assert_eq!(
                operation.map(|kind| kind.to_string()).as_deref(),
                Some("connect")
            );
            assert!(cancelled);
        }
        other => panic!("expected cancel_result, got {other:?}"),
    }
    match owner.recv().await {
        ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategoryDto::Connect),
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

    // The dev fake models a platform with no companion-device manager, like macOS. The
    // answer is the backend's typed refusal, not a made-up association.
    client
        .send(&ClientRequest::AssociateCompanion {
            service_uuids: vec!["fd600000-0000-4000-8000-000000000000".to_owned()],
            display_name: Some("band".to_owned()),
        })
        .await;
    match client.recv().await {
        ServerFrame::Error {
            category, message, ..
        } => {
            assert_eq!(category, ErrorCategoryDto::Host);
            assert!(
                message.contains("not implement") || message.contains("does not support"),
                "expected a typed refusal, got {message}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }

    // An unusable filter is a request error before the backend is asked.
    client
        .send(&ClientRequest::AssociateCompanion {
            service_uuids: vec!["not-a-uuid".to_owned()],
            display_name: None,
        })
        .await;
    match client.recv().await {
        ServerFrame::Error {
            category, message, ..
        } => {
            assert_eq!(category, ErrorCategoryDto::Request);
            assert!(message.contains("not a valid Bluetooth UUID"), "{message}");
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
        ServerFrame::Busy { owner } => assert_eq!(owner, id_a),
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
            peripheral: "1".to_owned(),
            auto_connect: false,
        })
        .await;
    let first = match client.recv().await {
        ServerFrame::Connected { connection } => connection,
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
            peripheral: "97".to_owned(),
            auto_connect: false,
        })
        .await;
    let second = match client.recv().await {
        ServerFrame::Connected { connection } => connection,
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
            peripheral: "1".to_owned(),
            auto_connect: false,
        })
        .await;
    let connection = match first.recv().await {
        ServerFrame::Connected { connection } => connection,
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
        } => (session, services[0].characteristics[0].id.clone()),
        other => panic!("expected gatt, got {other:?}"),
    };
    first
        .send(&ClientRequest::Subscribe {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
            mode: NotificationModeDto::Notification,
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
        ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategoryDto::Protocol),
        other => panic!("expected a protocol error, got {other:?}"),
    }

    let mut bad = Conn::open(&socket).await;
    bad.send(&ClientRequest::Hello {
        protocol_version: PROTOCOL_VERSION + 1,
        client_id: None,
    })
    .await;
    match bad.recv().await {
        ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategoryDto::Protocol),
        other => panic!("expected a protocol error, got {other:?}"),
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
            platform,
            scan,
            ..
        } => {
            assert_eq!(protocol_version, PROTOCOL_VERSION);
            assert_eq!(contract_version, 7);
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
            ServerFrame::ScanDone { session: done } => {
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
            peripheral: "1".to_owned(),
            auto_connect: false,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection } => connection,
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
            (session, services[0].characteristics[0].id.clone())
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
            write_type: WriteTypeDto::WithResponse,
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

    // A standing link is not something the fake models: a typed refusal, never a
    // silent one-shot connect.
    client
        .send(&ClientRequest::Connect {
            peripheral: "1".to_owned(),
            auto_connect: true,
        })
        .await;
    match client.recv().await {
        ServerFrame::Error {
            category, message, ..
        } => {
            assert!(
                category == ErrorCategoryDto::Connect || category == ErrorCategoryDto::Host,
                "unexpected error category {category}: {message}"
            );
            assert!(
                message.contains("auto-connect") || message.to_lowercase().contains("not support"),
                "the refusal should name the unsupported request: {message}"
            );
        }
        other => panic!("expected a typed refusal, got {other:?}"),
    }

    // The one-shot path still works: the flag is honoured, not dropped.
    client
        .send(&ClientRequest::Connect {
            peripheral: "1".to_owned(),
            auto_connect: false,
        })
        .await;
    assert!(
        matches!(client.recv().await, ServerFrame::Connected { .. }),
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
            peripheral: "1".to_owned(),
            auto_connect: false,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection } => connection,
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
        } => (session, services[0].characteristics[0].id.clone()),
        other => panic!("expected gatt, got {other:?}"),
    };

    client
        .send(&ClientRequest::Subscribe {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
            mode: NotificationModeDto::Notification,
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
        ServerFrame::Notification { value, .. } => {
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
            peripheral: "99".to_owned(),
            auto_connect: false,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection } => connection,
        other => panic!("expected connected, got {other:?}"),
    };
    match client.recv().await {
        ServerFrame::ConnectionEnded {
            connection: ended,
            by,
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
    let close = Arc::new(Notify::new());
    {
        let mut state = daemon.state.lock().unwrap();
        state.leases.insert(
            "c1".to_owned(),
            Lease {
                sender: tx.clone(),
                close: Arc::clone(&close),
                observing: true,
                owner: false,
                connected: true,
                generation: 0,
                connections: HashSet::new(),
                subscriptions: HashMap::new(),
            },
        );
    }

    let advertisement = AdvertisementObservation {
        scan_session_id: ScanSessionId { value: 1 },
        peripheral_id: blehub::PeripheralId { value: 1 },
        local_name: Some("X".to_owned()),
        advertised_services: vec![blehub::BluetoothUuid::canonicalize("fff0").expect("uuid")],
        manufacturer_data: Vec::new(),
        service_data: Vec::new(),
        rssi: Some(-50),
        connectable: Some(true),
    };

    let overflowed = daemon.broadcast_event(&advertisement);
    assert_eq!(overflowed, vec!["c1".to_owned()]);
    let sessions = daemon.evict(overflowed);
    assert!(sessions.is_empty());
    assert!(daemon.state.lock().unwrap().leases.is_empty());

    tokio::time::timeout(Duration::from_secs(1), close.notified())
        .await
        .expect("the overflowed connection is signalled to close");

    let mut host = daemon.host.lock().await;
    let _ = host.shutdown().await;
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
