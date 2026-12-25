use super::*;
use crate::protocol::{
    ClientRequest, ConnectionPriority, DeviceQueryKind, DeviceRecord, ErrorCategory,
    NotificationModeRequest, PROTOCOL_VERSION, ScanState, ServerFrame, WriteType, base64_decode,
    base64_encode,
};
use crate::serve::{DashboardAssets, OwnerSource, ServeOptions};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

/// The in-memory backend, injected the same way a foreign platform host injects its own.
fn fake() -> OwnerSource {
    OwnerSource::backend(
        std::sync::Arc::new(bleng_backend_in_memory::FakeBackend::new()),
        "fake",
    )
}

struct Server {
    endpoint: Endpoint,
    daemon: Arc<Daemon>,
    task: tokio::task::JoinHandle<Result<(), ServeError>>,
}

/// A stand-in front end: the library embeds no UI, so the test supplies one and proves
/// the asset table is actually wired into the browser carrier.
fn test_index() -> &'static [u8] {
    b"<!doctype html><html><body>test dashboard</body></html>"
}

fn test_lookup(path: &str) -> Option<(&'static str, &'static [u8])> {
    match path {
        "app.js" => Some(("text/javascript; charset=utf-8", b"console.log(1)\n")),
        _ => None,
    }
}

impl Server {
    async fn start(grace: Duration) -> Self {
        let daemon = Daemon::new(
            fake(),
            ServeOptions {
                grace,
                queue_capacity: 64,
                verbose: false,
            },
        )
        .await
        .expect("daemon");
        let (listener, endpoint) = bind("127.0.0.1:0".parse().expect("addr"))
            .await
            .expect("bind");
        let task = tokio::spawn(serve(
            Arc::clone(&daemon),
            listener,
            endpoint.clone(),
            Some(DashboardAssets {
                index: test_index,
                lookup: test_lookup,
            }),
        ));
        Self {
            endpoint,
            daemon,
            task,
        }
    }

    async fn stop(self) {
        // Let any just-closed session finish releasing its lease first.
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.task.abort();
        self.daemon.shutdown_host().await.expect("clean shutdown");
    }
}

struct Ws {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Ws {
    async fn connect(server: &Server, client_id: Option<String>) -> (Self, ServerFrame) {
        let origin = server.endpoint.origin();
        let stream = connect_raw(&server.endpoint, &server.endpoint.token, &origin)
            .await
            .expect("handshake");
        let mut client = Self { stream };
        client
            .send(&ClientRequest::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_id,
            })
            .await;
        let hello = client.recv().await;
        (client, hello)
    }

    async fn open(server: &Server) -> Self {
        let (client, hello) = Self::connect(server, None).await;
        assert!(matches!(hello, ServerFrame::Hello { .. }), "{hello:?}");
        client
    }

    async fn send(&mut self, request: &ClientRequest) {
        let text = serde_json::to_string(request).expect("serialize request");
        self.stream
            .send(WsMessage::Text(text.into()))
            .await
            .expect("send frame");
    }

    async fn recv(&mut self) -> ServerFrame {
        // Adapter state is unsolicited and uncorrelated with any command, so it is
        // skipped here: each test asserts the exchange it actually drove.
        loop {
            let frame = self.recv_any().await;
            if !matches!(frame, ServerFrame::Adapter { .. }) {
                return frame;
            }
        }
    }

    /// The next frame including unsolicited adapter state (for the radio tests).
    async fn recv_any(&mut self) -> ServerFrame {
        let message = tokio::time::timeout(Duration::from_secs(5), self.stream.next())
            .await
            .expect("frame within timeout")
            .expect("socket open")
            .expect("websocket frame");
        match message {
            WsMessage::Text(text) => {
                serde_json::from_str(text.as_str()).expect("server frame is JSON")
            }
            other => panic!("expected a text frame, got {other:?}"),
        }
    }

    async fn quit(mut self) {
        self.send(&ClientRequest::Quit).await;
        // Observer frames (advertisements, terminals) may still be queued ahead
        // of the farewell; `bye` is the last frame the server sends.
        loop {
            match self.recv().await {
                ServerFrame::Bye => break,
                other => assert!(
                    !matches!(other, ServerFrame::Error { .. }),
                    "unexpected error before bye: {other:?}"
                ),
            }
        }
    }
}

async fn connect_raw(
    endpoint: &Endpoint,
    token: &str,
    origin: &str,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>, tokio_tungstenite::tungstenite::Error> {
    let mut request = format!("ws://{}/ws", endpoint.addr)
        .into_client_request()
        .expect("request");
    request
        .headers_mut()
        .insert("origin", origin.parse().expect("origin header"));
    request.headers_mut().insert(
        "sec-websocket-protocol",
        format!("{TOKEN_PREFIX}{token}")
            .parse()
            .expect("protocol header"),
    );
    let (stream, _response) = connect_async(request).await?;
    Ok(stream)
}

#[tokio::test]
async fn page_is_served_same_origin_with_a_locked_down_policy() {
    let server = Server::start(Duration::from_secs(5)).await;
    let response = http_get(&server.endpoint, "/", None).await;

    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("text/html"), "{response}");
    assert!(response.contains("script-src 'self'"), "{response}");
    // The Astryx theme ships font files; they are same-origin hashed assets.
    assert!(response.contains("font-src 'self'"), "{response}");
    assert!(response.contains("no-store"), "{response}");
    // The supplied dashboard is what `/` serves, and its files are reachable.
    assert!(response.contains("test dashboard"), "{response}");
    let asset = http_get(&server.endpoint, "/app.js", None).await;
    assert!(asset.starts_with("HTTP/1.1 200"), "{asset}");
    assert!(asset.contains("text/javascript"), "{asset}");

    // No SPA routing: an unknown path is a 404, not the index document.
    let missing = http_get(&server.endpoint, "/no-such-file", None).await;
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");

    server.stop().await;
}

/// One raw HTTP/1.1 GET, so the test sees status line and headers verbatim.
async fn http_get(endpoint: &Endpoint, path: &str, host: Option<&str>) -> String {
    let host = host
        .map(str::to_owned)
        .unwrap_or_else(|| endpoint.addr.to_string());
    let mut stream = TcpStream::connect(endpoint.addr).await.expect("connect");
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut response = String::new();
    stream.read_to_string(&mut response).await.expect("read");
    response
}

#[tokio::test]
async fn host_origin_and_token_are_each_enforced() {
    let server = Server::start(Duration::from_secs(5)).await;
    let origin = server.endpoint.origin();
    let token = server.endpoint.token.clone();

    assert!(
        connect_raw(&server.endpoint, "wrong-token", &origin)
            .await
            .is_err(),
        "a wrong token must not upgrade"
    );
    assert!(
        connect_raw(&server.endpoint, &token, "http://evil.example")
            .await
            .is_err(),
        "a foreign origin must not upgrade"
    );

    // No Origin at all (a non-browser client) is refused too: Origin is the
    // browser defence and we fail closed rather than guess.
    let mut request = format!("ws://{}/ws", server.endpoint.addr)
        .into_client_request()
        .expect("request");
    request.headers_mut().insert(
        "sec-websocket-protocol",
        format!("{TOKEN_PREFIX}{token}")
            .parse()
            .expect("protocol header"),
    );
    assert!(connect_async(request).await.is_err(), "Origin is required");

    // A DNS-rebinding style Host header is refused on the page routes too.
    let response = http_get(&server.endpoint, "/", Some("attacker.example")).await;
    assert!(response.starts_with("HTTP/1.1 403"), "{response}");

    server.stop().await;
}

#[tokio::test]
async fn non_loopback_bind_is_refused() {
    let error = bind("0.0.0.0:0".parse().expect("addr")).await;
    assert!(matches!(error, Err(ServeError::Socket(_))), "{error:?}");
}

#[tokio::test]
async fn websocket_runs_a_scan() {
    let server = Server::start(Duration::from_secs(5)).await;
    let mut client = Ws::open(&server).await;

    client.send(&ClientRequest::scan(Some(1500))).await;
    assert!(matches!(
        client.recv().await,
        ServerFrame::ScanStarted { .. }
    ));

    let mut saw_event = false;
    let mut saw_done = false;
    while !(saw_event && saw_done) {
        match client.recv().await {
            ServerFrame::Event {
                peripheral,
                services,
                ..
            } => {
                assert_eq!(peripheral, "1", "the fake advertises peripheral 1");
                assert!(!services.is_empty(), "advertisements carry services");
                saw_event = true;
            }
            ServerFrame::ScanDone { .. } => saw_done = true,
            other => panic!("unexpected frame {other:?}"),
        }
    }

    client.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn websocket_connects_reads_writes_and_subscribes() {
    let server = Server::start(Duration::from_secs(5)).await;
    let mut client = Ws::open(&server).await;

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
        .send(&ClientRequest::ReadCharacteristic {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Read { value, .. } => assert_eq!(
            base64_decode(&value).as_deref(),
            Some(b"hello".as_slice()),
            "initial fake value"
        ),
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
        ServerFrame::Read { value, .. } => assert_eq!(
            base64_decode(&value).as_deref(),
            Some(b"world".as_slice()),
            "read-back of the write"
        ),
        other => panic!("expected read, got {other:?}"),
    }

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
        ServerFrame::Notification { value, .. } => assert_eq!(
            base64_decode(&value).as_deref(),
            Some(b"notify".as_slice()),
            "fake notification value"
        ),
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

    client.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn websocket_reads_link_rssi_and_the_peers_cccd() {
    let server = Server::start(Duration::from_secs(5)).await;
    let mut client = Ws::open(&server).await;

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
        .send(&ClientRequest::ReadRssi {
            connection: connection.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Rssi {
            connection: reported,
            rssi,
        } => {
            assert_eq!(reported, connection);
            assert_eq!(rssi, -50, "the fake link's RSSI");
        }
        other => panic!("expected rssi, got {other:?}"),
    }

    client
        .send(&ClientRequest::DiscoverGatt {
            connection: connection.clone(),
        })
        .await;
    let (session, characteristic, descriptor) = match client.recv().await {
        ServerFrame::Gatt {
            session, services, ..
        } => {
            let characteristic = &services[0].characteristics[0];
            assert_eq!(characteristic.descriptors.len(), 1, "the fake CCCD");
            (
                session,
                characteristic.id.value.to_string(),
                characteristic.descriptors[0].id.value.to_string(),
            )
        }
        other => panic!("expected gatt, got {other:?}"),
    };

    let read_descriptor = async |client: &mut Ws| -> Vec<u8> {
        client
            .send(&ClientRequest::ReadDescriptor {
                connection: connection.clone(),
                session: session.clone(),
                characteristic: characteristic.clone(),
                descriptor: descriptor.clone(),
            })
            .await;
        match client.recv().await {
            ServerFrame::DescriptorRead { value, .. } => {
                base64_decode(&value).expect("base64 value")
            }
            other => panic!("expected descriptor_read, got {other:?}"),
        }
    };

    assert_eq!(
        read_descriptor(&mut client).await,
        vec![0, 0],
        "initial CCCD"
    );

    // Enabling the subscription flips the peer's own CCCD.
    client
        .send(&ClientRequest::Subscribe {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
            mode: NotificationModeRequest::RequireNotification,
        })
        .await;
    let mut subscribed = false;
    let mut notified = false;
    while !(subscribed && notified) {
        match client.recv().await {
            ServerFrame::Subscribed { .. } => subscribed = true,
            ServerFrame::Notification { .. } => notified = true,
            other => panic!("unexpected frame {other:?}"),
        }
    }
    assert_eq!(
        read_descriptor(&mut client).await,
        vec![1, 0],
        "notification enable is visible in the peer's CCCD"
    );

    // A descriptor write is a receipt; the read-back is the witness.
    client
        .send(&ClientRequest::WriteDescriptor {
            connection: connection.clone(),
            session: session.clone(),
            characteristic: characteristic.clone(),
            descriptor: descriptor.clone(),
            value: base64_encode(&[2, 0]),
        })
        .await;
    match client.recv().await {
        ServerFrame::DescriptorWritten {
            descriptor: written,
            ..
        } => assert_eq!(written, descriptor),
        other => panic!("expected descriptor_written, got {other:?}"),
    }
    assert_eq!(
        read_descriptor(&mut client).await,
        vec![2, 0],
        "written CCCD"
    );

    client.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn websocket_reports_link_facts() {
    let server = Server::start(Duration::from_secs(5)).await;
    let mut client = Ws::open(&server).await;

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
        .send(&ClientRequest::QueryMtu {
            connection: connection.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Mtu { info, .. } => {
            assert_eq!(info.mtu, Some(517), "the fake link's ceiling");
            assert_eq!(info.maximum_write_with_response, Some(514));
            assert_eq!(info.maximum_write_without_response, Some(514));
        }
        other => panic!("expected mtu, got {other:?}"),
    }

    // A request reports the peer's answer, not an echo of what was asked.
    client
        .send(&ClientRequest::RequestMtu {
            connection: connection.clone(),
            mtu: 100,
        })
        .await;
    match client.recv().await {
        ServerFrame::Mtu { info, .. } => assert_eq!(info.mtu, Some(100)),
        other => panic!("expected mtu, got {other:?}"),
    }

    client
        .send(&ClientRequest::QueryPhy {
            connection: connection.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Phy { info, .. } => {
            assert_eq!(info.tx_phy, bleng_wire::BlePhy::Le1m);
            assert_eq!(info.rx_phy, bleng_wire::BlePhy::Le1m);
        }
        other => panic!("expected phy, got {other:?}"),
    }

    client
        .send(&ClientRequest::RequestPhy {
            connection: connection.clone(),
            preference: bleng_wire::PhyPreference::le_2m(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Phy { info, .. } => {
            assert_eq!(info.tx_phy, bleng_wire::BlePhy::Le2m);
            assert_eq!(info.rx_phy, bleng_wire::BlePhy::Le2m);
        }
        other => panic!("expected phy, got {other:?}"),
    }

    client
        .send(&ClientRequest::SetConnectionPriority {
            connection: connection.clone(),
            priority: ConnectionPriority::High,
        })
        .await;
    match client.recv().await {
        ServerFrame::PrioritySet {
            connection: reported,
            priority,
        } => {
            assert_eq!(reported, connection);
            assert_eq!(
                priority.to_string(),
                "high",
                "a request, not a measured mode"
            );
        }
        other => panic!("expected priority_set, got {other:?}"),
    }

    client
        .send(&ClientRequest::RefreshGattCache {
            connection: connection.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::GattCacheRefreshed {
            connection: refreshed,
        } => assert_eq!(refreshed, connection),
        other => panic!("expected gatt_cache_refreshed, got {other:?}"),
    }

    client.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn websocket_bonds_and_lists_inventories() {
    let server = Server::start(Duration::from_secs(5)).await;
    let mut client = Ws::open(&server).await;

    let devices =
        async |client: &mut Ws, kind: DeviceQueryKind| -> (DeviceQueryKind, Vec<DeviceRecord>) {
            client
                .send(&ClientRequest::QueryDevices {
                    kind,
                    services: Vec::new(),
                })
                .await;
            match client.recv().await {
                ServerFrame::Devices { kind, devices } => (kind, devices),
                other => panic!("expected devices, got {other:?}"),
            }
        };

    // Nothing is connected and nothing is paired yet.
    let (kind, listed) = devices(&mut client, DeviceQueryKind::Connected).await;
    assert_eq!(kind.to_string(), "connected");
    assert!(listed.is_empty(), "no link yet: {listed:?}");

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

    let (_, listed) = devices(&mut client, DeviceQueryKind::Connected).await;
    assert_eq!(listed.len(), 1, "the connected peer: {listed:?}");
    assert!(listed[0].connected);
    assert!(!listed[0].bonded);
    assert_eq!(listed[0].local_name.as_deref(), Some("FakePeripheral"));

    client
        .send(&ClientRequest::CreateBond {
            connection: connection.clone(),
            pin: None,
            timeout_ms: None,
        })
        .await;
    match client.recv().await {
        ServerFrame::BondState { state, .. } => assert_eq!(state.to_string(), "bonded"),
        other => panic!("expected bond_state, got {other:?}"),
    }

    let (kind, listed) = devices(&mut client, DeviceQueryKind::Bonded).await;
    assert_eq!(kind.to_string(), "bonded");
    assert_eq!(listed.len(), 1, "the paired peer: {listed:?}");
    assert!(listed[0].bonded);

    client
        .send(&ClientRequest::RemoveBond {
            connection: connection.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::BondState { state, .. } => assert_eq!(state.to_string(), "none"),
        other => panic!("expected bond_state, got {other:?}"),
    }
    let (_, listed) = devices(&mut client, DeviceQueryKind::Bonded).await;
    assert!(listed.is_empty(), "the pair was removed: {listed:?}");

    // The fake's platform has no companion-association model: a typed refusal,
    // never a silent empty list.
    client
        .send(&ClientRequest::QueryDevices {
            kind: DeviceQueryKind::Companion,
            services: Vec::new(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategory::Host),
        other => panic!("expected a host error, got {other:?}"),
    }

    client.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn websocket_reports_adapter_snapshot_on_status() {
    let server = Server::start(Duration::from_secs(5)).await;
    let mut client = Ws::open(&server).await;

    client.send(&ClientRequest::Status).await;
    match client.recv().await {
        ServerFrame::Hello { adapter, .. } => assert_eq!(adapter.state.to_string(), "poweredOn"),
        other => panic!("expected hello, got {other:?}"),
    }

    client.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn a_dropped_client_reattaches_to_its_lease() {
    let server = Server::start(Duration::from_secs(5)).await;
    let (first, hello) = Ws::connect(&server, None).await;
    let id = match hello {
        ServerFrame::Hello { client_id, .. } => client_id,
        other => panic!("expected hello, got {other:?}"),
    };
    let mut first = first;
    first.send(&ClientRequest::scan(Some(30_000))).await;
    let session = match first.recv().await {
        ServerFrame::ScanStarted { session } => session,
        other => panic!("expected scan_started, got {other:?}"),
    };
    // Abrupt loss: no `quit`, so the lease stays in its grace window.
    drop(first);
    tokio::time::sleep(Duration::from_millis(150)).await;

    let (mut again, hello) = Ws::connect(&server, Some(id.clone())).await;
    match hello {
        ServerFrame::Hello {
            client_id, scan, ..
        } => {
            assert_eq!(client_id, id, "same identity on reattach");
            match scan {
                ScanState::Active {
                    session: active, ..
                } => assert_eq!(active, session, "scan ownership survived"),
                other => panic!("expected the scan to survive, got {other:?}"),
            }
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
            ServerFrame::Event { .. } => {}
            other => panic!("unexpected frame {other:?}"),
        }
    }
    again.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn a_second_client_cannot_take_the_scan() {
    let server = Server::start(Duration::from_secs(5)).await;
    let (mut owner, hello) = Ws::connect(&server, None).await;
    let owner_id = match hello {
        ServerFrame::Hello { client_id, .. } => client_id,
        other => panic!("expected hello, got {other:?}"),
    };
    owner.send(&ClientRequest::scan(Some(500))).await;
    assert!(matches!(
        owner.recv().await,
        ServerFrame::ScanStarted { .. }
    ));

    let mut other = Ws::open(&server).await;
    other.send(&ClientRequest::scan(Some(500))).await;
    match other.recv().await {
        ServerFrame::Busy { owner } => {
            assert!(!owner.is_empty(), "busy owner label must be non-empty");
            assert!(
                owner.starts_with("lease-"),
                "busy owner must be a public lease label, got {owner:?}"
            );
            assert_ne!(
                owner, owner_id,
                "busy owner must not disclose another client's secret client_id"
            );
        }
        frame => panic!("expected busy, got {frame:?}"),
    }
    other.send(&ClientRequest::ScanWatch).await;
    assert!(matches!(other.recv().await, ServerFrame::Watching { .. }));

    other.quit().await;
    owner.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn slowloris_header_read_times_out() {
    let daemon = Daemon::new(
        fake(),
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 64,
            verbose: false,
        },
    )
    .await
    .expect("daemon");
    let (listener, endpoint) = bind("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("bind");
    let task = tokio::spawn(serve_with_limits(
        Arc::clone(&daemon),
        listener,
        endpoint.clone(),
        Some(DashboardAssets {
            index: test_index,
            lookup: test_lookup,
        }),
        16,
        Duration::from_millis(150),
    ));

    let mut stream = TcpStream::connect(endpoint.addr).await.expect("connect");
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n")
        .await
        .expect("write partial header");

    let mut buf = [0u8; 64];
    let outcome = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
        .await
        .expect("slowloris connection must close before test timeout");
    match outcome {
        Ok(0) | Err(_) => {}
        Ok(n) => panic!(
            "expected connection closed on header timeout, got {} bytes: {:?}",
            n,
            String::from_utf8_lossy(&buf[..n])
        ),
    }

    task.abort();
    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn idle_keep_alive_and_pipelined_http_connections_release_permits() {
    let daemon = Daemon::new(
        fake(),
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 64,
            verbose: false,
        },
    )
    .await
    .expect("daemon");
    let (listener, endpoint) = bind("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("bind");
    let task = tokio::spawn(serve_with_limits(
        Arc::clone(&daemon),
        listener,
        endpoint.clone(),
        Some(DashboardAssets {
            index: test_index,
            lookup: test_lookup,
        }),
        2,
        Duration::from_millis(150),
    ));

    // Connection 1: HTTP/1.1 keep-alive without `Connection: close`.
    let mut keep_alive = TcpStream::connect(endpoint.addr).await.expect("connect 1");
    let req1 = format!(
        "GET / HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\n\r\n",
        endpoint.addr
    );
    keep_alive
        .write_all(req1.as_bytes())
        .await
        .expect("write 1");
    let mut resp1 = String::new();
    tokio::time::timeout(
        Duration::from_secs(2),
        keep_alive.read_to_string(&mut resp1),
    )
    .await
    .expect("keep-alive socket must be closed by server")
    .expect("read 1");
    assert!(resp1.starts_with("HTTP/1.1 200"), "{resp1}");
    assert!(
        resp1.to_ascii_lowercase().contains("connection: close"),
        "expected Connection: close header, got:\n{resp1}"
    );

    // Connection 2: Pipelined partial second request in the same TCP write.
    let mut pipelined = TcpStream::connect(endpoint.addr).await.expect("connect 2");
    let req2 = format!(
        "GET / HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\n\r\nGET / HTTP/1.1\r\n",
        endpoint.addr
    );
    pipelined.write_all(req2.as_bytes()).await.expect("write 2");
    let mut resp2 = String::new();
    tokio::time::timeout(Duration::from_secs(2), pipelined.read_to_string(&mut resp2))
        .await
        .expect("pipelined socket must be closed by server")
        .expect("read 2");
    assert!(resp2.starts_with("HTTP/1.1 200"), "{resp2}");
    assert!(
        resp2.to_ascii_lowercase().contains("connection: close"),
        "expected Connection: close header, got:\n{resp2}"
    );

    // Even with both client handles still held open, permits were released so a 3rd request works.
    let resp3 = tokio::time::timeout(Duration::from_secs(2), http_get(&endpoint, "/", None))
        .await
        .expect("3rd request must not block on exhausted permits");
    assert!(resp3.starts_with("HTTP/1.1 200"), "{resp3}");
    drop((keep_alive, pipelined));

    task.abort();
    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn upgraded_websocket_stays_alive_past_http_header_timeout() {
    let daemon = Daemon::new(
        fake(),
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 64,
            verbose: false,
        },
    )
    .await
    .expect("daemon");
    let (listener, endpoint) = bind("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("bind");
    let task = tokio::spawn(serve_with_limits(
        Arc::clone(&daemon),
        listener,
        endpoint.clone(),
        Some(DashboardAssets {
            index: test_index,
            lookup: test_lookup,
        }),
        2,
        Duration::from_millis(150),
    ));

    let origin = endpoint.origin();
    let stream = connect_raw(&endpoint, &endpoint.token, &origin)
        .await
        .expect("ws upgrade");
    let mut client = Ws { stream };
    client
        .send(&ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await;
    assert!(matches!(client.recv().await, ServerFrame::Hello { .. }));

    // Remain completely idle for > 2x the HTTP header timeout.
    tokio::time::sleep(Duration::from_millis(320)).await;

    client.send(&ClientRequest::Status).await;
    assert!(
        matches!(client.recv().await, ServerFrame::Hello { .. }),
        "upgraded WebSocket must remain alive past HTTP header timeout"
    );

    client.quit().await;
    task.abort();
    daemon.shutdown_host().await.expect("clean shutdown");
}

#[test]
fn write_token_creates_missing_parent_directory() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("bleng-token-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let token_path = root.join("nested").join("desktop.sock.token");
    write_token(&token_path, "secret-token").expect("write_token creates missing parent dirs");

    let contents = std::fs::read_to_string(&token_path).expect("read token");
    assert_eq!(contents.trim(), "secret-token");
    let mode = std::fs::metadata(&token_path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn http_100_continue_before_101_disarms_header_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let client_task = tokio::spawn(async move {
        let mut client = TcpStream::connect(addr).await.expect("connect");
        let mut sink = [0u8; 256];
        let _ = client.read(&mut sink).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        client.write_all(b"ping").await.expect("write ping");
    });
    let (server_tcp, _) = listener.accept().await.expect("accept");
    let permit = Arc::new(Semaphore::new(1))
        .acquire_owned()
        .await
        .expect("permit");
    let mut bounded = BoundedHttpStream::new(server_tcp, permit, Duration::from_millis(100));
    bounded
        .write_all(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 101 Switching Protocols\r\n\r\n")
        .await
        .expect("write 100+101");
    assert!(matches!(bounded.state, HttpReadState::Upgraded));
    let mut buf = [0u8; 4];
    bounded
        .read_exact(&mut buf)
        .await
        .expect("upgraded read must survive past header timeout");
    assert_eq!(&buf, b"ping");
    client_task.await.expect("client task");
}

#[test]
fn authorize_accepts_case_insensitive_and_port_80_omitted_host_and_origin() {
    let endpoint = Endpoint::new("127.0.0.1:80".parse().unwrap(), "tok".to_owned());
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_static("LOCALHOST"));
    headers.insert(header::ORIGIN, HeaderValue::from_static("http://LOCALHOST"));
    headers.insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static("bleng-token.tok"),
    );
    assert!(authorize(&endpoint, &headers).is_ok());

    headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1"));
    headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1"));
    assert!(authorize(&endpoint, &headers).is_ok());

    headers.insert(header::HOST, HeaderValue::from_static("evil.example"));
    assert!(authorize(&endpoint, &headers).is_err());
}

#[tokio::test]
async fn serve_http_removes_token_file_on_shutdown() {
    let root = std::env::temp_dir().join(format!("bleng-token-cleanup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let token_path = root.join("http.token");
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let path_for_server = token_path.clone();
    let server = tokio::spawn(async move {
        crate::serve::serve_config_with_ready_and_shutdown(
            OwnerSource::backend(
                Arc::new(bleng_backend_in_memory::FakeBackend::new()),
                "fake",
            ),
            None,
            Some(crate::serve::HttpOptions {
                addr: "127.0.0.1:0".parse().unwrap(),
                token_file: Some(path_for_server),
            }),
            ServeOptions::default(),
            None,
            move |_| {
                let _ = ready_tx.send(());
            },
            async move {
                let _ = stop_rx.await;
            },
        )
        .await
    });
    ready_rx.await.expect("server ready");
    assert!(
        token_path.is_file(),
        "token file should exist while serving"
    );
    let _ = stop_tx.send(());
    server.await.expect("join").expect("clean shutdown");
    assert!(
        !token_path.exists(),
        "token file must be unlinked on shutdown"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn slow_reader_times_out_and_releases_http_permit() {
    const LARGE_BODY: &[u8] = &[b'a'; 8 * 1024 * 1024];

    fn large_lookup(path: &str) -> Option<(&'static str, &'static [u8])> {
        match path {
            "large.js" => Some(("application/javascript", LARGE_BODY)),
            _ => test_lookup(path),
        }
    }

    let daemon = Daemon::new(
        fake(),
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 64,
            verbose: false,
        },
    )
    .await
    .expect("daemon");
    let (listener, endpoint) = bind("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("bind");
    let task = tokio::spawn(serve_with_limits(
        Arc::clone(&daemon),
        listener,
        endpoint.clone(),
        Some(DashboardAssets {
            index: test_index,
            lookup: large_lookup,
        }),
        1,
        Duration::from_millis(150),
    ));

    // Client 1 requests an 8 MiB asset (far larger than loopback TCP buffers) and never reads.
    let mut stalled = TcpStream::connect(endpoint.addr).await.expect("connect 1");
    let req = format!("GET /large.js HTTP/1.1\r\nHost: {}\r\n\r\n", endpoint.addr);
    stalled.write_all(req.as_bytes()).await.expect("write req");

    // Once the non-upgraded write deadline expires, the server must abort client 1 and free the
    // single permit so client 2 succeeds well within 2 seconds.
    let resp = tokio::time::timeout(Duration::from_secs(2), http_get(&endpoint, "/", None))
        .await
        .expect("slow reader must not starve HTTP permit pool");
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    drop(stalled);

    task.abort();
    daemon.shutdown_host().await.expect("clean shutdown");
}

#[tokio::test]
async fn websocket_upgrade_releases_http_connection_permit() {
    let daemon = Daemon::new(
        fake(),
        ServeOptions {
            grace: Duration::from_secs(5),
            queue_capacity: 64,
            verbose: false,
        },
    )
    .await
    .expect("daemon");
    let (listener, endpoint) = bind("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("bind");
    let task = tokio::spawn(serve_with_limits(
        Arc::clone(&daemon),
        listener,
        endpoint.clone(),
        Some(DashboardAssets {
            index: test_index,
            lookup: test_lookup,
        }),
        1,
        Duration::from_secs(5),
    ));

    // Occupy the single HTTP accept slot and upgrade it to a live WebSocket.
    let origin = endpoint.origin();
    let ws = connect_raw(&endpoint, &endpoint.token, &origin)
        .await
        .expect("ws upgrade");

    // Because HTTP/1.1 101 releases the HTTP semaphore permit, a concurrent static HTTP fetch
    // must succeed immediately while the WebSocket stays open.
    let resp = tokio::time::timeout(Duration::from_secs(2), http_get(&endpoint, "/", None))
        .await
        .expect("live WebSocket must not hold an HTTP permit");
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");

    drop(ws);
    task.abort();
    daemon.shutdown_host().await.expect("clean shutdown");
}
