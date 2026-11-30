use super::*;
use crate::protocol::{
    ClientRequest, ConnectionPriorityDto, DeviceDto, DeviceQueryKindDto, ErrorCategoryDto,
    NotificationModeDto, PROTOCOL_VERSION, ScanState, ServerFrame, WriteTypeDto, base64_decode,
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
        std::sync::Arc::new(blehub_testkit::environment::FakeBackend::new()),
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
            peripheral: "1".to_owned(),
            auto_connect: false,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection } => connection,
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
                characteristic.id.clone(),
                characteristic.descriptors[0].id.clone(),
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
            mode: NotificationModeDto::Notification,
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
            peripheral: "1".to_owned(),
            auto_connect: false,
        })
        .await;
    let connection = match client.recv().await {
        ServerFrame::Connected { connection } => connection,
        other => panic!("expected connected, got {other:?}"),
    };

    client
        .send(&ClientRequest::QueryMtu {
            connection: connection.clone(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Mtu {
            mtu,
            max_write_with_response,
            max_write_without_response,
            ..
        } => {
            assert_eq!(mtu, Some(517), "the fake link's ceiling");
            assert_eq!(max_write_with_response, Some(514));
            assert_eq!(max_write_without_response, Some(514));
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
        ServerFrame::Mtu { mtu, .. } => assert_eq!(mtu, Some(100)),
        other => panic!("expected mtu, got {other:?}"),
    }

    client
        .send(&ClientRequest::SetConnectionPriority {
            connection: connection.clone(),
            priority: ConnectionPriorityDto::High,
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
        async |client: &mut Ws, kind: DeviceQueryKindDto| -> (DeviceQueryKindDto, Vec<DeviceDto>) {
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
    let (kind, listed) = devices(&mut client, DeviceQueryKindDto::Connected).await;
    assert_eq!(kind.to_string(), "connected");
    assert!(listed.is_empty(), "no link yet: {listed:?}");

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

    let (_, listed) = devices(&mut client, DeviceQueryKindDto::Connected).await;
    assert_eq!(listed.len(), 1, "the connected peer: {listed:?}");
    assert!(listed[0].connected);
    assert!(!listed[0].bonded);
    assert_eq!(listed[0].local_name.as_deref(), Some("FakePeripheral"));

    client
        .send(&ClientRequest::CreateBond {
            connection: connection.clone(),
            pin: None,
        })
        .await;
    match client.recv().await {
        ServerFrame::BondState { state, .. } => assert_eq!(state.to_string(), "bonded"),
        other => panic!("expected bond_state, got {other:?}"),
    }

    let (kind, listed) = devices(&mut client, DeviceQueryKindDto::Bonded).await;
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
    let (_, listed) = devices(&mut client, DeviceQueryKindDto::Bonded).await;
    assert!(listed.is_empty(), "the pair was removed: {listed:?}");

    // The fake's platform has no companion-association model: a typed refusal,
    // never a silent empty list.
    client
        .send(&ClientRequest::QueryDevices {
            kind: DeviceQueryKindDto::Companion,
            services: Vec::new(),
        })
        .await;
    match client.recv().await {
        ServerFrame::Error { category, .. } => assert_eq!(category, ErrorCategoryDto::Host),
        other => panic!("expected a host error, got {other:?}"),
    }

    client.quit().await;
    server.stop().await;
}

#[tokio::test]
async fn websocket_sees_radio_state_changes() {
    let server = Server::start(Duration::from_secs(5)).await;
    let mut client = Ws::open(&server).await;

    client
        .send(&ClientRequest::SetAdapterEnabled { enabled: false })
        .await;
    // Acceptance and the reported state are separate frames and may arrive in
    // either order: a command terminal is not a platform observation.
    let mut accepted = false;
    let mut powered_off = false;
    while !(accepted && powered_off) {
        match client.recv_any().await {
            ServerFrame::AdapterSet { enabled } => {
                assert!(!enabled);
                accepted = true;
            }
            ServerFrame::Adapter { adapter } => {
                powered_off = adapter.state.to_string() == "powered_off"
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }

    // `hello` reports the live snapshot, not the assembly-time one.
    client.send(&ClientRequest::Status).await;
    match client.recv().await {
        ServerFrame::Hello { adapter, .. } => assert_eq!(adapter.state.to_string(), "powered_off"),
        other => panic!("expected hello, got {other:?}"),
    }

    client
        .send(&ClientRequest::SetAdapterEnabled { enabled: true })
        .await;
    let mut accepted = false;
    let mut powered_on = false;
    while !(accepted && powered_on) {
        match client.recv_any().await {
            ServerFrame::AdapterSet { enabled } => {
                assert!(enabled);
                accepted = true;
            }
            ServerFrame::Adapter { adapter } => {
                powered_on = adapter.state.to_string() == "powered_on"
            }
            other => panic!("unexpected frame {other:?}"),
        }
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
        ServerFrame::Busy { owner } => assert_eq!(owner, owner_id),
        frame => panic!("expected busy, got {frame:?}"),
    }
    other.send(&ClientRequest::ScanWatch).await;
    assert!(matches!(other.recv().await, ServerFrame::Watching { .. }));

    other.quit().await;
    owner.quit().await;
    server.stop().await;
}
