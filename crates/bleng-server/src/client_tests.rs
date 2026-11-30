use super::*;
use crate::serve::{OwnerSource, ServeOptions, serve_with};
use std::path::PathBuf;

/// The in-memory backend, injected the same way a foreign platform host injects its own.
fn fake() -> OwnerSource {
    OwnerSource::backend(
        std::sync::Arc::new(blehub_testkit::environment::FakeBackend::new()),
        "fake",
    )
}

fn socket_path(tag: &str) -> PathBuf {
    // Keep the path short: macOS `temp_dir()` can exceed the Unix-socket limit.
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
    assert_eq!(report.platform.to_string(), "test");
    assert_eq!(report.adapter.to_string(), "powered_on");
    assert_eq!(report.contract_version, 7);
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

    write_characteristic(
        &mut session,
        &connection,
        &view.session,
        &characteristic,
        b"hello",
        WriteTypeDto::WithResponse,
        Duration::from_secs(5),
    )
    .await
    .expect("write");
    let value = read_characteristic(
        &mut session,
        &connection,
        &view.session,
        &characteristic,
        Duration::from_secs(5),
    )
    .await
    .expect("read");
    assert_eq!(value, b"hello", "the fake echoes writes on read");

    let subscription = subscribe(
        &mut session,
        &connection,
        &view.session,
        &characteristic,
        NotificationModeDto::Notification,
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
        crate::protocol::DeviceQueryKindDto::Connected,
        Vec::new(),
        Duration::from_secs(5),
    )
    .await
    .expect("devices");
    assert_eq!(kind.to_string(), "connected");
    assert!(!devices.is_empty());

    set_adapter_enabled(&mut session, true, Duration::from_secs(5))
        .await
        .expect("adapter");
    disconnect_peer(&mut session, &connection, Duration::from_secs(5))
        .await
        .expect("disconnect");
    session.close().await;

    server.abort();
    let _ = std::fs::remove_file(&socket);
}

/// A short UUID spelling must resolve both the Bluetooth base alias and a custom
/// 128-bit UUID's leading 32 bits. BleHub's own fixture advertises `fff10000-…`, which the
/// first implementation refused (measured on the real DK).
#[test]
fn short_uuids_resolve_base_aliases_and_custom_prefixes() {
    let database = vec![crate::protocol::GattServiceDto {
        id: "2".to_owned(),
        uuid: "fd600000-0000-4000-8000-000000000000".to_owned(),
        primary: true,
        characteristics: vec![
            crate::protocol::GattCharacteristicDto {
                id: "16".to_owned(),
                uuid: "fff30000-0000-4000-8000-000000000000".to_owned(),
                properties: crate::protocol::PropertiesDto {
                    readable: true,
                    writable_with_response: false,
                    writable_without_response: false,
                    notifiable: false,
                    indicatable: false,
                },
                descriptors: Vec::new(),
            },
            crate::protocol::GattCharacteristicDto {
                id: "13".to_owned(),
                uuid: "0000fff1-0000-1000-8000-00805f9b34fb".to_owned(),
                properties: crate::protocol::PropertiesDto {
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
    second.id = "3".to_owned();
    second.uuid = "fd700000-0000-4000-8000-000000000000".to_owned();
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
    let characteristic = GattCharacteristicDto {
        id: "7".to_owned(),
        uuid: "fff10000-0000-4000-8000-000000000000".to_owned(),
        properties: crate::protocol::PropertiesDto {
            readable: true,
            writable_with_response: true,
            writable_without_response: false,
            notifiable: false,
            indicatable: false,
        },
        descriptors: vec![crate::protocol::GattDescriptorDto {
            id: "9".to_owned(),
            uuid: "00002902-0000-1000-8000-00805f9b34fb".to_owned(),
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
