use super::*;
use bleng_server::serve::{OwnerSource, ServeOptions, serve_with};
use bleng_wire::{
    BluetoothUuid, CharacteristicProperties, DeviceQueryKind, ErrorCategory, FailureDomain,
    GattCharacteristic, GattDescriptor, GattService, OperationFailure,
};
use futures_util::{SinkExt, StreamExt};
use std::path::PathBuf;
use tokio::net::UnixStream;
use tokio_util::codec::Framed;

/// The in-memory backend, injected the same way a foreign platform host injects its own.
fn fake() -> OwnerSource {
    OwnerSource::backend(
        std::sync::Arc::new(bleng_backend_in_memory::FakeBackend::new()),
        "fake",
    )
}

fn socket_path(tag: &str) -> PathBuf {
    // Keep the path short: macOS `temp_dir()` can exceed the Unix-socket limit.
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

const BUDGET: Duration = Duration::from_secs(2);

async fn scripted_client() -> (
    Session,
    Framed<tokio::io::DuplexStream, bleng_server::frame::ServerCodec>,
) {
    let (stream, peer) = tokio::io::duplex(65536);
    let mut peer = Framed::new(peer, bleng_server::frame::ServerCodec::new());
    peer.send(ServerFrame::Hello {
        protocol_version: bleng_wire::PROTOCOL_VERSION,
        backend: "custom".into(),
        contract_version: bleng_core::BLENG_CONTRACT_VERSION,
        client_id: "test-owner".into(),
        platform: Platform::Test,
        adapter: AdapterSnapshot::default(),
        scan: bleng_wire::ScanState::Idle,
        connections: vec![],
        subscriptions: vec![],
    })
    .await
    .unwrap();
    let session = Session::from_channel(Channel::from_stream(stream), BUDGET)
        .await
        .unwrap();
    (session, peer)
}

#[tokio::test]
async fn prelease_refusal_survives_eof_without_bye() {
    let (stream, peer) = tokio::io::duplex(4096);
    let mut peer = Framed::new(peer, bleng_server::frame::ServerCodec::new());
    let actor = tokio::spawn(async move {
        assert!(matches!(
            peer.next().await.unwrap().unwrap(),
            ClientRequest::Hello { .. }
        ));
        peer.send(ServerFrame::protocol_error("incompatible wire version"))
            .await
            .unwrap();
    });
    let result = Session::from_channel(Channel::from_stream(stream), BUDGET).await;
    assert!(
        matches!(result,Err(ClientError::Daemon(detail)) if detail.fatal() && detail.failure.code=="protocol")
    );
    actor.await.unwrap();
}

#[tokio::test]
async fn failed_scan_never_returns_a_partial_success() {
    let (mut session, mut peer) = scripted_client().await;
    peer.send(ServerFrame::ScanStarted {
        session: "1".into(),
    })
    .await
    .unwrap();
    peer.send(ServerFrame::Event {
        peripheral: "9".into(),
        rssi: Some(-42),
        name: None,
        services: vec![],
        manufacturer_data: vec![],
        service_data: vec![],
        connectable: None,
    })
    .await
    .unwrap();
    peer.send(ServerFrame::ScanDone {
        session: "1".into(),
        failure: Some(OperationFailure::new(
            FailureDomain::Delivery,
            "delivery.overflow",
            "lost",
        )),
    })
    .await
    .unwrap();
    assert!(
        matches!(session.scan(100,None).await,Err(ClientError::Daemon(detail)) if detail.failure.code=="delivery.overflow")
    );
}

#[tokio::test]
async fn refresh_and_async_invalidation_revoke_gatt_without_losing_lane_end() {
    for refresh in [false, true] {
        let (mut session, mut peer) = scripted_client().await;
        let target = CharacteristicTarget {
            connection: "1",
            gatt_session: "2",
            characteristic: "3",
        };
        peer.send(ServerFrame::Gatt {
            connection: "1".into(),
            session: "2".into(),
            services: vec![],
        })
        .await
        .unwrap();
        discover_gatt(&mut session, "1", BUDGET).await.unwrap();
        assert!(session.has_gatt("1", "2"));
        peer.send(ServerFrame::Subscribed {
            connection: "1".into(),
            session: "2".into(),
            characteristic: "3".into(),
            subscription: "4".into(),
            actual_mode: None,
        })
        .await
        .unwrap();
        subscribe(
            &mut session,
            target,
            NotificationModeRequest::PlatformDefault,
            BUDGET,
        )
        .await
        .unwrap();
        let value = ServerFrame::Notification {
            connection: "1".into(),
            session: "2".into(),
            characteristic: "3".into(),
            subscription: "4".into(),
            value: "AQ==".into(),
        };
        peer.send(value.clone()).await.unwrap();
        if refresh {
            peer.send(ServerFrame::GattCacheRefreshed {
                connection: "1".into(),
            })
            .await
            .unwrap();
            refresh_gatt_cache(&mut session, "1", BUDGET).await.unwrap();
        } else {
            peer.send(ServerFrame::GattInvalidated {
                connection: "1".into(),
                session: "2".into(),
            })
            .await
            .unwrap();
            peer.send(ServerFrame::Rssi {
                connection: "1".into(),
                rssi: -41,
            })
            .await
            .unwrap();
            assert_eq!(read_rssi(&mut session, "1", BUDGET).await.unwrap(), -41);
        }
        assert!(!session.has_gatt("1", "2"));
        peer.send(value).await.unwrap();
        peer.send(ServerFrame::NotificationEnded {
            subscription: "4".into(),
            reason: NotificationEndReason::GattInvalidated,
        })
        .await
        .unwrap();
        for _ in 0..2 {
            assert!(
                matches!(session.receive_notification(Some("4"),BUDGET).await,Ok(SubscriptionEvent::Notification{value,..}) if value==[1])
            );
        }
        assert!(matches!(
            session.receive_notification(Some("4"), BUDGET).await,
            Ok(SubscriptionEvent::Ended {
                reason: NotificationEndReason::GattInvalidated
            })
        ));
        assert!(!session.has_subscription("4"));
    }
}

#[tokio::test]
async fn notification_overflow_is_sticky_and_never_returns_a_partial_queue() {
    let (mut session, mut peer) = scripted_client().await;
    let target = CharacteristicTarget {
        connection: "1",
        gatt_session: "2",
        characteristic: "3",
    };
    peer.send(ServerFrame::Subscribed {
        connection: "1".into(),
        session: "2".into(),
        characteristic: "3".into(),
        subscription: "4".into(),
        actual_mode: None,
    })
    .await
    .unwrap();
    subscribe(
        &mut session,
        target,
        NotificationModeRequest::PlatformDefault,
        BUDGET,
    )
    .await
    .unwrap();
    for _ in 0..33 {
        peer.send(ServerFrame::Notification {
            connection: "1".into(),
            session: "2".into(),
            characteristic: "3".into(),
            subscription: "4".into(),
            value: "AQ==".into(),
        })
        .await
        .unwrap();
    }
    assert!(matches!(
        read_rssi(&mut session, "1", BUDGET).await,
        Err(ClientError::DeliveryOverflow)
    ));
    assert!(matches!(
        session.receive_notification(Some("4"), BUDGET).await,
        Err(ClientError::DeliveryOverflow)
    ));
}

#[tokio::test]
async fn gatt_invalidation_does_not_consume_a_reply_or_a_subscription_terminal() {
    let (client, server) = UnixStream::pair().unwrap();
    let mut writer = Framed::new(server, bleng_server::frame::ServerCodec::new());
    let mut session = Session {
        channel: Channel::from_stream(client),
        events: Default::default(),
        hello: HelloReport {
            backend: "custom".into(),
            client_id: "owner".into(),
            contract_version: bleng_core::BLENG_CONTRACT_VERSION,
            platform: Platform::Apple,
            adapter: AdapterSnapshot {
                state: bleng_wire::AdapterState::Unknown,
                scan_authorization: bleng_wire::AuthorizationState::NotRequired,
                connection_authorization: bleng_wire::AuthorizationState::NotRequired,
                name: None,
            },
            scan_session: None,
            connections: vec!["1".into()],
        },
    };
    for frame in [
        ServerFrame::GattInvalidated {
            connection: "1".into(),
            session: "10".into(),
        },
        ServerFrame::Gatt {
            connection: "1".into(),
            session: "11".into(),
            services: vec![],
        },
        ServerFrame::GattInvalidated {
            connection: "1".into(),
            session: "11".into(),
        },
        ServerFrame::NotificationEnded {
            subscription: "3".into(),
            reason: NotificationEndReason::GattInvalidated,
        },
    ] {
        writer.send(frame).await.unwrap();
    }
    let timeout = Duration::from_secs(2);
    assert_eq!(
        discover_gatt(&mut session, "1", timeout)
            .await
            .unwrap()
            .session,
        "11"
    );
    assert_eq!(
        next_subscription_event(&mut session, timeout)
            .await
            .unwrap(),
        SubscriptionEvent::Ended {
            reason: NotificationEndReason::GattInvalidated
        }
    );
}

#[tokio::test]
async fn status_reports_a_running_daemon() {
    let socket = socket_path("client");
    let path = socket.clone();
    let server = tokio::spawn(async move {
        serve_with(
            fake(),
            &path,
            ServeOptions {
                grace: Duration::from_millis(500),
                queue_capacity: 8,
                verbose: false,
            },
        )
        .await
    });
    wait_for_socket(&socket).await;

    let report = status(&socket).await.expect("status");
    assert_eq!(report.backend, "custom");
    assert_eq!(report.platform.to_string(), "test");
    assert_eq!(report.adapter.state.to_string(), "poweredOn");
    assert_eq!(report.contract_version, bleng_core::BLENG_CONTRACT_VERSION);
    assert_eq!(report.scan_session, None);
    assert!(!report.client_id.is_empty());

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

#[tokio::test]
async fn a_missing_socket_is_a_typed_io_error() {
    let error = status(&socket_path("missing"))
        .await
        .expect_err("no daemon");
    assert!(matches!(error, ClientError::Io(_)), "{error:?}");
}

/// The whole daemon-client flow a CLI subcommand drives, over the real socket wire.
///
/// One lease: scan for a name, connect, discover, resolve a 16-bit UUID against the
/// 128-bit database, write/read round-trip, subscribe, inventory, adapter acceptance,
/// disconnect. Every step is the same typed exchange the browser and the plugin use.
#[tokio::test]
async fn a_session_drives_the_whole_front_end_flow() {
    let socket = socket_path("client-flow");
    let path = socket.clone();
    let server = tokio::spawn(async move {
        serve_with(
            fake(),
            &path,
            ServeOptions {
                grace: Duration::from_millis(500),
                queue_capacity: 16,
                verbose: false,
            },
        )
        .await
    });
    wait_for_socket(&socket).await;

    let mut session = Session::open(&socket).await.expect("open");
    assert_eq!(session.hello().platform.to_string(), "test");

    let selector = PeerSelector {
        peripheral: None,
        name: Some("FakePeripheral".to_owned()),
        scan_timeout: Duration::from_secs(10),
    };
    let peripheral = resolve_peer(&mut session, &selector).await.expect("peer");
    let connection = connect_peer(&mut session, &peripheral, false, Duration::from_secs(5))
        .await
        .expect("connect");
    let view = discover_gatt(&mut session, &connection, Duration::from_secs(5))
        .await
        .expect("gatt");
    let (characteristic, found) =
        find_characteristic(&view.services, "fff1", None).expect("characteristic");
    assert!(found.properties.readable && found.properties.notifiable);

    let target = CharacteristicTarget {
        connection: &connection,
        gatt_session: &view.session,
        characteristic: &characteristic,
    };
    write_characteristic(
        &mut session,
        target,
        b"hello",
        WriteType::WithResponse,
        Duration::from_secs(5),
    )
    .await
    .expect("write");
    let value = read_characteristic(&mut session, target, Duration::from_secs(5))
        .await
        .expect("read");
    assert_eq!(value, b"hello", "the fake echoes writes on read");

    let subscription = subscribe(
        &mut session,
        target,
        NotificationModeRequest::RequireNotification,
        Duration::from_secs(5),
    )
    .await
    .expect("subscribe");
    let event = next_subscription_event(&mut session, Duration::from_secs(5))
        .await
        .expect("notification");
    assert!(
        matches!(event, SubscriptionEvent::Notification { .. }),
        "{event:?}"
    );
    unsubscribe(
        &mut session,
        &connection,
        &view.session,
        &subscription,
        Duration::from_secs(5),
    )
    .await
    .expect("unsubscribe");

    let (kind, devices) = query_devices(
        &mut session,
        DeviceQueryKind::Connected,
        Vec::new(),
        Duration::from_secs(5),
    )
    .await
    .expect("devices");
    assert_eq!(kind.to_string(), "connected");
    assert!(!devices.is_empty());

    disconnect_peer(&mut session, &connection, Duration::from_secs(5))
        .await
        .expect("disconnect");
    session.close().await;

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

/// A short UUID spelling must resolve both the Bluetooth base alias and a custom
/// 128-bit UUID's leading 32 bits. The nRF fixture advertises `fff10000-…`, which the
/// first implementation refused (measured on the real DK).
#[test]
fn short_uuids_resolve_base_aliases_and_custom_prefixes() {
    let database = vec![GattService {
        id: 2.into(),
        uuid: BluetoothUuid {
            value: "fd600000-0000-4000-8000-000000000000".to_owned(),
        },
        primary: true,
        characteristics: vec![
            GattCharacteristic {
                id: 16.into(),
                uuid: BluetoothUuid {
                    value: "fff30000-0000-4000-8000-000000000000".to_owned(),
                },
                properties: CharacteristicProperties {
                    readable: true,
                    writable_with_response: false,
                    writable_without_response: false,
                    notifiable: false,
                    indicatable: false,
                },
                descriptors: Vec::new(),
            },
            GattCharacteristic {
                id: 13.into(),
                uuid: BluetoothUuid {
                    value: "0000fff1-0000-1000-8000-00805f9b34fb".to_owned(),
                },
                properties: CharacteristicProperties {
                    readable: true,
                    writable_with_response: true,
                    writable_without_response: false,
                    notifiable: false,
                    indicatable: false,
                },
                descriptors: Vec::new(),
            },
        ],
    }];

    assert_eq!(
        find_characteristic(&database, "fff30000", None)
            .expect("custom prefix")
            .0,
        "16"
    );
    assert_eq!(
        find_characteristic(&database, "fff3", None)
            .expect("custom prefix, 16 bits")
            .0,
        "16"
    );
    assert_eq!(
        find_characteristic(&database, "fff1", None)
            .expect("base alias")
            .0,
        "13"
    );
    assert_eq!(
        find_characteristic(&database, "FFF3", None)
            .expect("case-insensitive")
            .0,
        "16"
    );
    assert!(find_characteristic(&database, "fff9", None).is_err());
    // Two services offering the same characteristic must be reported, not guessed.
    let mut second = database[0].clone();
    second.id = 3.into();
    second.uuid = BluetoothUuid {
        value: "fd700000-0000-4000-8000-000000000000".to_owned(),
    };
    let ambiguous = vec![database[0].clone(), second];
    let error = find_characteristic(&ambiguous, "fff3", None).expect_err("ambiguous");
    assert!(error.contains("ambiguous"), "{error}");
    assert!(
        find_characteristic(&ambiguous, "fff3", Some("fd700000")).is_ok(),
        "a service scope resolves the ambiguity"
    );
}

#[test]
fn descriptors_resolve_by_short_or_full_uuid_and_never_guess() {
    let characteristic = GattCharacteristic {
        id: 7.into(),
        uuid: BluetoothUuid {
            value: "fff10000-0000-4000-8000-000000000000".to_owned(),
        },
        properties: CharacteristicProperties {
            readable: true,
            writable_with_response: true,
            writable_without_response: false,
            notifiable: false,
            indicatable: false,
        },
        descriptors: vec![GattDescriptor {
            id: 9.into(),
            uuid: BluetoothUuid {
                value: "00002902-0000-1000-8000-00805f9b34fb".to_owned(),
            },
        }],
    };
    assert_eq!(
        find_descriptor(&characteristic, "2902").expect("short"),
        "9"
    );
    assert_eq!(
        find_descriptor(&characteristic, "00002902-0000-1000-8000-00805F9B34FB").expect("full"),
        "9"
    );
    let error = find_descriptor(&characteristic, "2903").expect_err("absent");
    assert!(error.contains("no descriptor"), "{error}");
}

/// The one-shot client prints one line, so it composes the platform identity the contract's own
/// `Display` uses. The daemon sends the same facts structured; dropping them would make a peer's
/// ATT refusal unwitnessable through the CLI.
#[test]
fn an_error_frame_renders_the_platform_identity_the_engine_uses() {
    let frame = ServerFrame::Error {
        request_id: None,
        cancel_request_id: None,
        category: ErrorCategory::Adapter,
        failure: OperationFailure {
            domain: FailureDomain::Operation,
            code: "bleng.operation.gatt".to_owned(),
            message: "write failed".to_owned(),
            platform_details: Some(PlatformErrorDetails {
                platform: Platform::Apple,
                code: Some("14".to_owned()),
                name: Some("CBATTErrorDomain".to_owned()),
                message: Some("The request was not supported.".to_owned()),
                status: Some(14),
                att_code: Some(14),
            }),
        },
    };
    match reject_error_frame(frame).expect_err("an error frame is a refusal") {
        ClientError::Daemon(detail) => assert_eq!(
            detail.to_string(),
            "adapter/bleng.operation.gatt: write failed [Apple CBATTErrorDomain/14, att 14]"
        ),
        other => panic!("expected a daemon refusal, got {other}"),
    }
    // No platform record means no invented suffix.
    assert_eq!(
        with_platform("write failed".to_owned(), None),
        "write failed"
    );
}

#[test]
fn uuid_eq_rejects_empty_non_hex_and_arbitrary_short_prefixes() {
    let full = "fff30000000040008000000000000000";
    for bad in ["", "f", "ff", "fff", "fff30", "fff3000", "zzzz", "fffg"] {
        assert!(!uuid_eq(bad, full), "unexpected match for {bad:?}");
        assert!(!uuid_eq(full, bad), "unexpected reverse match for {bad:?}");
    }
    assert!(uuid_eq("fff3", full));
    assert!(uuid_eq("fff30000", full));

    // Bluetooth SIG base UUIDs must match only their canonical 16/32-bit expansion,
    // never a raw 4-hex prefix like `"0000"` or an unrelated 32-bit SIG UUID.
    let heart_rate = "0000180d00001000800000805f9b34fb";
    let sig_32bit = "180d000000001000800000805f9b34fb";
    assert!(uuid_eq("180d", heart_rate));
    assert!(uuid_eq("0000180d", heart_rate));
    assert!(!uuid_eq("0000", heart_rate));
    assert!(!uuid_eq("180d", sig_32bit));
}

#[tokio::test]
async fn resolve_peer_watching_another_scan_does_not_send_scan_stop() {
    let (client, server) = UnixStream::pair().unwrap();
    let mut daemon_side = Framed::new(server, bleng_server::frame::ServerCodec::new());
    let mut session = Session {
        channel: Channel::from_stream(client),
        events: Default::default(),
        hello: HelloReport {
            backend: "custom".into(),
            client_id: "watcher".into(),
            contract_version: bleng_core::BLENG_CONTRACT_VERSION,
            platform: Platform::Apple,
            adapter: AdapterSnapshot {
                state: bleng_wire::AdapterState::PoweredOn,
                scan_authorization: bleng_wire::AuthorizationState::NotRequired,
                connection_authorization: bleng_wire::AuthorizationState::NotRequired,
                name: None,
            },
            scan_session: Some("1".into()),
            connections: vec![],
        },
    };
    let server_task = tokio::spawn(async move {
        let first = daemon_side.next().await.unwrap().unwrap();
        assert!(matches!(first, ClientRequest::ScanStart { .. }));
        daemon_side
            .send(ServerFrame::Busy {
                owner: "other".into(),
            })
            .await
            .unwrap();
        let watch = daemon_side.next().await.unwrap().unwrap();
        assert!(matches!(watch, ClientRequest::ScanWatch));
        daemon_side
            .send(ServerFrame::Watching {
                session: "1".into(),
            })
            .await
            .unwrap();
        daemon_side
            .send(ServerFrame::Event {
                peripheral: "42".into(),
                name: Some("Target-Peer".into()),
                rssi: Some(-50),
                services: vec![],
                manufacturer_data: vec![],
                service_data: vec![],
                connectable: Some(true),
            })
            .await
            .unwrap();
        // The watcher must NOT send ScanStop; the next request should be our follow-up Connect.
        let next = daemon_side.next().await.unwrap().unwrap();
        assert!(
            matches!(next, ClientRequest::Connect { ref peripheral, .. } if peripheral == "42"),
            "watcher sent unexpected request before Connect: {next:?}"
        );
        daemon_side
            .send(ServerFrame::Connected {
                request_id: None,
                connection: "7".into(),
            })
            .await
            .unwrap();
    });
    let selector = PeerSelector {
        peripheral: None,
        name: Some("Target".into()),
        scan_timeout: Duration::from_secs(2),
    };
    let peer = resolve_peer(&mut session, &selector).await.unwrap();
    assert_eq!(peer, "42");
    let conn = connect_peer(&mut session, &peer, false, Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(conn, "7");
    server_task.await.unwrap();
}

#[tokio::test]
async fn resolve_peer_retries_scan_start_when_watch_hits_no_active_scan() {
    let (client, server) = UnixStream::pair().unwrap();
    let mut daemon_side = Framed::new(server, bleng_server::frame::ServerCodec::new());
    let mut session = Session {
        channel: Channel::from_stream(client),
        events: Default::default(),
        hello: HelloReport {
            backend: "custom".into(),
            client_id: "retry".into(),
            contract_version: bleng_core::BLENG_CONTRACT_VERSION,
            platform: Platform::Apple,
            adapter: AdapterSnapshot {
                state: bleng_wire::AdapterState::PoweredOn,
                scan_authorization: bleng_wire::AuthorizationState::NotRequired,
                connection_authorization: bleng_wire::AuthorizationState::NotRequired,
                name: None,
            },
            scan_session: None,
            connections: vec![],
        },
    };
    let server_task = tokio::spawn(async move {
        assert!(matches!(
            daemon_side.next().await.unwrap().unwrap(),
            ClientRequest::ScanStart { .. }
        ));
        daemon_side
            .send(ServerFrame::Busy {
                owner: "other".into(),
            })
            .await
            .unwrap();
        assert!(matches!(
            daemon_side.next().await.unwrap().unwrap(),
            ClientRequest::ScanWatch
        ));
        daemon_side
            .send(ServerFrame::Error {
                request_id: None,
                cancel_request_id: None,
                category: ErrorCategory::Request,
                failure: OperationFailure {
                    domain: FailureDomain::Input,
                    code: "invalid_request".into(),
                    message: "no active scan".into(),
                    platform_details: None,
                },
            })
            .await
            .unwrap();
        // Client must retry ScanStart now that the competing scan ended.
        assert!(matches!(
            daemon_side.next().await.unwrap().unwrap(),
            ClientRequest::ScanStart { .. }
        ));
        daemon_side
            .send(ServerFrame::ScanStarted {
                session: "2".into(),
            })
            .await
            .unwrap();
        daemon_side
            .send(ServerFrame::Event {
                peripheral: "99".into(),
                name: Some("Target-Retry".into()),
                rssi: Some(-48),
                services: vec![],
                manufacturer_data: vec![],
                service_data: vec![],
                connectable: Some(true),
            })
            .await
            .unwrap();
        assert!(matches!(
            daemon_side.next().await.unwrap().unwrap(),
            ClientRequest::ScanStop
        ));
        // Simulate natural scan expiry racing ScanStop: ScanDone + "no active scan" error.
        daemon_side
            .send(ServerFrame::ScanDone {
                session: "2".into(),
                failure: None,
            })
            .await
            .unwrap();
        daemon_side
            .send(ServerFrame::Error {
                request_id: None,
                cancel_request_id: None,
                category: ErrorCategory::Request,
                failure: OperationFailure {
                    domain: FailureDomain::Input,
                    code: "invalid_request".into(),
                    message: "no active scan".into(),
                    platform_details: None,
                },
            })
            .await
            .unwrap();
    });
    let selector = PeerSelector {
        peripheral: None,
        name: Some("Target".into()),
        scan_timeout: Duration::from_secs(2),
    };
    let peer = resolve_peer(&mut session, &selector).await.unwrap();
    assert_eq!(peer, "99");
    server_task.await.unwrap();
}

#[tokio::test]
async fn session_close_awaits_bye_before_dropping_socket() {
    let (client_end, server_end) = UnixStream::pair().expect("unix stream pair");
    let mut daemon_side = Framed::new(server_end, bleng_server::frame::ServerCodec::new());
    let server_task = tokio::spawn(async move {
        assert!(matches!(
            daemon_side.next().await.unwrap().unwrap(),
            ClientRequest::Quit
        ));
        tokio::time::sleep(Duration::from_millis(30)).await;
        // Must succeed without EPIPE because Session::close() waits for Bye before dropping.
        daemon_side
            .send(ServerFrame::Bye)
            .await
            .expect("sending Bye must not fail with EPIPE");
    });

    let session = Session {
        channel: Channel::from_stream(client_end),
        events: Default::default(),
        hello: HelloReport {
            backend: "custom".into(),
            client_id: "c1".into(),
            contract_version: bleng_core::BLENG_CONTRACT_VERSION,
            platform: Platform::Apple,
            adapter: AdapterSnapshot {
                state: bleng_wire::AdapterState::PoweredOn,
                scan_authorization: bleng_wire::AuthorizationState::NotRequired,
                connection_authorization: bleng_wire::AuthorizationState::NotRequired,
                name: None,
            },
            scan_session: None,
            connections: vec![],
        },
    };
    session.close().await;
    server_task.await.unwrap();
}
