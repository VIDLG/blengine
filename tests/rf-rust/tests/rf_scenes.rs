//! Direct Rust RF integration scenes aligned with BLEngine's logical scene catalog (`tools/scenes/catalog.py`).
//!
//! - **18 offline contract scenes** run by default (`pixi run just rf::rust`) against
//!   `FakeBackend` covering profile loading, `blengine.local.toml` discovery, scan + negative
//!   service filtering, GATT & descriptor I/O, notifications & indications,
//!   `IndependentSnapshots` vs `Exclusive` conflict matrix, stale GATT session invalidation,
//!   pending-connect & held-read cancellation + lane recovery, connect refusal, `auto_connect`,
//!   passive disconnect, multi-link + independent peer loss, MTU/RSSI/priority/cache-refresh/bonds,
//!   `adopt_platform` reconnect without scan, and canonical single-protocol `nrfix gatt` + burst
//!   PRNG contracts.
//! - **21 hardware RF scenes** (`#[ignore]`) run on macOS against real CoreBluetooth + nRF52840 DK
//!   via `pixi run just rf::rust-apple` (auto-discovering DK-A / DK-B from
//!   `blengine.local.toml`), all speaking the single canonical full-duplex `nrfix gatt` COBS +
//!   CRC-32 protocol with zero hardcoded UUIDs, names, handles, or payloads.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bleng::CancelOutcome;
use bleng::lanes::{ConnectionHandoff, GattSessionValidity};
use bleng_backend_in_memory::FakeBackend;
use bleng_core::{
    AdvertisementObservation, BluetoothUuid, BondState, ConnectionEndReason, ConnectionId,
    ConnectionPriority, DeviceQueryKind, GattDatabase, NotificationModeRequest, ValueCallbackMode,
    WriteType,
};
use bleng_rf_rust::CentralHarness;
use bleng_rf_rust::fixture::{
    FixtureCommand, FixtureEvent, NrfixOwner, NrfixTargetSpec, configured_att_error_code,
    configured_recovery_cycles, expected_burst_payload, parse_local_toml_device,
};
use bleng_rf_rust::profile::{FixtureProfile, encode_hex};

/// FakeBackend built-in contract peer service UUIDs (`backends/in-memory/src/environment.rs`).
const FAKE_BLOCKED_SERVICE: &str = "fd980000-0000-4000-8000-000000000000";
const FAKE_SECOND_SERVICE: &str = "fd990000-0000-4000-8000-000000000000";
const FAKE_FLAKY_SERVICE: &str = "fd9a0000-0000-4000-8000-000000000000";
const FAKE_REFUSING_SERVICE: &str = "fd9b0000-0000-4000-8000-000000000000";
const ABSENT_SERVICE: &str = "fdff0000-0000-4000-8000-000000000000";

fn workspace_profile_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../peripherals/nrf52840/firmware/profiles")
        .join(name)
}

#[test]
fn scene_profile_loader_derives_distinct_a_and_b_profiles() {
    let profile_a = FixtureProfile::load(workspace_profile_path("multifunction-rf-v2-a.json"))
        .expect("load profile A");
    let profile_b = FixtureProfile::load(workspace_profile_path("multifunction-rf-v2-b.json"))
        .expect("load profile B");

    assert_ne!(profile_a.profile_id, profile_b.profile_id);
    assert_ne!(profile_a.local_name(), profile_b.local_name());
    assert_ne!(
        profile_a.primary_service_uuid().unwrap(),
        profile_b.primary_service_uuid().unwrap()
    );

    for profile in [&profile_a, &profile_b] {
        for role in [
            "read-write",
            "updates",
            "indications",
            "read-only",
            "write-only",
        ] {
            let ch = profile.characteristic(role).expect("role present");
            assert!(!ch.uuid.is_empty());
        }
        let rw = profile.characteristic("read-write").unwrap();
        assert_ne!(
            rw.initial_value().unwrap(),
            rw.distinct_write_payload().unwrap(),
            "derived write mutation must never be a no-op"
        );
        let ro = profile.characteristic("read-only").unwrap();
        assert!(!ro.initial_value().unwrap().is_empty());
        let updates = profile.characteristic("updates").unwrap();
        assert!(
            !updates.descriptors.is_empty(),
            "updates role must declare user description descriptor"
        );
        assert!(!profile.notification_value().unwrap().is_empty());
    }
}

#[tokio::test]
async fn scene_scan_filter_excludes_unmatched_and_times_out_absent_service() {
    let central = CentralHarness::open_in_memory().await.unwrap();

    let adv = central
        .scan_for(Some("fff0"), Some("FakePeripheral"), Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(adv.local_name.as_deref(), Some("FakePeripheral"));

    let absent = central
        .scan_for(Some(ABSENT_SERVICE), None, Duration::from_millis(200))
        .await;
    assert!(absent.is_err(), "absent service UUID must time out cleanly");

    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_scan_connect_gatt_io_and_descriptor_readback() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.unwrap();
    let db = central.discover_gatt(conn_id).await.unwrap();
    let ch = CentralHarness::find_characteristic(&db, "fff1").unwrap();
    let cccd = CentralHarness::find_descriptor(ch, "2902").unwrap();

    let payload_rsp = b"rf-write-rsp".to_vec();
    central
        .write(
            conn_id,
            db.gatt_session_id,
            ch.id,
            payload_rsp.clone(),
            WriteType::WithResponse,
        )
        .await
        .unwrap();
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ch.id)
            .await
            .unwrap(),
        payload_rsp
    );

    let payload_cmd = b"rf-write-cmd".to_vec();
    central
        .write(
            conn_id,
            db.gatt_session_id,
            ch.id,
            payload_cmd.clone(),
            WriteType::WithoutResponse,
        )
        .await
        .unwrap();
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ch.id)
            .await
            .unwrap(),
        payload_cmd
    );

    assert_eq!(
        central
            .read_descriptor(conn_id, db.gatt_session_id, ch.id, cccd.id)
            .await
            .unwrap(),
        vec![0x00, 0x00]
    );
    central
        .write_descriptor(
            conn_id,
            db.gatt_session_id,
            ch.id,
            cccd.id,
            vec![0x01, 0x00],
        )
        .await
        .unwrap();
    assert_eq!(
        central
            .read_descriptor(conn_id, db.gatt_session_id, ch.id, cccd.id)
            .await
            .unwrap(),
        vec![0x01, 0x00]
    );

    central.disconnect(conn_id).await.unwrap();
    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_subscribe_unsubscribe_and_resource_zero() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.unwrap();
    let db = central.discover_gatt(conn_id).await.unwrap();
    let ch = CentralHarness::find_characteristic(&db, "fff1").unwrap();
    let cccd = CentralHarness::find_descriptor(ch, "2902").unwrap();

    let (sub, _delivery) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            ch.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .unwrap();
    assert_eq!(
        central
            .read_descriptor(conn_id, db.gatt_session_id, ch.id, cccd.id)
            .await
            .unwrap(),
        vec![0x01, 0x00]
    );

    central
        .unsubscribe(conn_id, db.gatt_session_id, sub.subscription)
        .await
        .unwrap();
    assert_eq!(
        central
            .read_descriptor(conn_id, db.gatt_session_id, ch.id, cccd.id)
            .await
            .unwrap(),
        vec![0x00, 0x00]
    );

    central.disconnect(conn_id).await.unwrap();
    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_indication_mode_updates_cccd_and_cleans_up() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.unwrap();
    let db = central.discover_gatt(conn_id).await.unwrap();
    let ch = CentralHarness::find_characteristic(&db, "fff1").unwrap();
    let cccd = CentralHarness::find_descriptor(ch, "2902").unwrap();

    let (sub, _delivery) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            ch.id,
            NotificationModeRequest::RequireIndication,
        )
        .await
        .unwrap();
    assert_eq!(
        central
            .read_descriptor(conn_id, db.gatt_session_id, ch.id, cccd.id)
            .await
            .unwrap(),
        vec![0x02, 0x00]
    );

    central
        .unsubscribe(conn_id, db.gatt_session_id, sub.subscription)
        .await
        .unwrap();
    central.disconnect(conn_id).await.unwrap();
    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_characteristic_conflict_matrix_on_active_subscription() {
    let independent = CentralHarness::open_with_backend(Arc::new(
        FakeBackend::with_value_callbacks(ValueCallbackMode::IndependentSnapshots),
    ))
    .await
    .unwrap();
    let adv = independent
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn_id, _) = independent.connect(adv.peripheral_id).await.unwrap();
    let db = independent.discover_gatt(conn_id).await.unwrap();
    let ch = CentralHarness::find_characteristic(&db, "fff1").unwrap();
    let (sub, _delivery) = independent
        .subscribe(
            conn_id,
            db.gatt_session_id,
            ch.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .unwrap();
    let val = independent
        .read(conn_id, db.gatt_session_id, ch.id)
        .await
        .expect("IndependentSnapshots must permit read during active subscription");
    assert!(!val.is_empty());
    independent
        .unsubscribe(conn_id, db.gatt_session_id, sub.subscription)
        .await
        .unwrap();
    independent.disconnect(conn_id).await.unwrap();
    independent.shutdown_zero().await.unwrap();

    let exclusive = CentralHarness::open_with_backend(Arc::new(FakeBackend::with_value_callbacks(
        ValueCallbackMode::Exclusive,
    )))
    .await
    .unwrap();
    let adv2 = exclusive
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn2, _) = exclusive.connect(adv2.peripheral_id).await.unwrap();
    let db2 = exclusive.discover_gatt(conn2).await.unwrap();
    let ch2 = CentralHarness::find_characteristic(&db2, "fff1").unwrap();
    let (sub2, _delivery2) = exclusive
        .subscribe(
            conn2,
            db2.gatt_session_id,
            ch2.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .unwrap();
    assert!(
        exclusive
            .read(conn2, db2.gatt_session_id, ch2.id)
            .await
            .is_err(),
        "Exclusive mode must reject read during active subscription"
    );
    exclusive
        .unsubscribe(conn2, db2.gatt_session_id, sub2.subscription)
        .await
        .unwrap();
    exclusive.disconnect(conn2).await.unwrap();
    exclusive.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_gatt_session_invalidates_after_disconnect() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.unwrap();
    let (db, validity) = central.discover_gatt_with_validity(conn_id).await.unwrap();
    let ch = CentralHarness::find_characteristic(&db, "fff1").unwrap();
    assert!(!validity.is_invalidated());

    central.disconnect(conn_id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), validity.invalidated())
        .await
        .expect("GATT session validity must invalidate on disconnect");
    assert!(validity.is_invalidated());

    assert!(
        central
            .read(conn_id, db.gatt_session_id, ch.id)
            .await
            .is_err()
    );

    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_cancel_pending_connect_leaves_zero_ghost_links() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(Some(FAKE_BLOCKED_SERVICE), None, Duration::from_secs(3))
        .await
        .unwrap();

    let handoff = central.begin_connect(adv.peripheral_id).unwrap();
    let outcome = handoff.operation.cancel().await.unwrap();
    assert_eq!(outcome, CancelOutcome::Requested);
    assert!(handoff.operation.wait(3_000).await.is_err());

    let connected = central
        .query_devices(DeviceQueryKind::Connected, Vec::new())
        .await
        .unwrap();
    assert!(
        connected.is_empty(),
        "cancelled connect must leave zero ghost links"
    );

    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_cancel_held_gatt_read_recovers_lane() {
    let backend = Arc::new(FakeBackend::new());
    let central = CentralHarness::open_with_backend(backend.clone())
        .await
        .unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.unwrap();
    let db = central.discover_gatt(conn_id).await.unwrap();
    let ch = CentralHarness::find_characteristic(&db, "fff1").unwrap();

    backend.hold_next_read();
    let held_op = central
        .engine()
        .begin_read_characteristic(conn_id, db.gatt_session_id, ch.id)
        .unwrap();
    let cancel = held_op.cancel().await.unwrap();
    assert_eq!(cancel, CancelOutcome::Requested);
    assert!(held_op.wait(2_000).await.is_err());

    let recovered = central
        .read(conn_id, db.gatt_session_id, ch.id)
        .await
        .expect("GATT read lane must recover cleanly after cancelling a held read");
    assert!(!recovered.is_empty());

    central.disconnect(conn_id).await.unwrap();
    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_connect_refusal_surfaces_typed_failure() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(Some(FAKE_REFUSING_SERVICE), None, Duration::from_secs(3))
        .await
        .unwrap();

    assert!(central.connect(adv.peripheral_id).await.is_err());
    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_auto_connect_reports_unsupported_cleanly_on_in_memory() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();

    let handoff = central.begin_connect_auto(adv.peripheral_id).unwrap();
    assert!(
        handoff.operation.wait(3_000).await.is_err(),
        "in-memory backend explicitly rejects auto_connect as NotSupported"
    );

    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_passive_disconnect_surfaces_unrequested_end() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(Some(FAKE_FLAKY_SERVICE), None, Duration::from_secs(3))
        .await
        .unwrap();

    let (_conn_id, handoff) = central.connect(adv.peripheral_id).await.unwrap();
    let end = CentralHarness::wait_connection_ended(&handoff.lane, Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(end.reason, ConnectionEndReason::Unrequested);

    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_multi_link_and_independent_peer_loss() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv_a = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let adv_b = central
        .scan_for(Some(FAKE_SECOND_SERVICE), None, Duration::from_secs(3))
        .await
        .unwrap();
    assert_ne!(adv_a.peripheral_id, adv_b.peripheral_id);

    let (conn_a, handoff_a) = central.connect(adv_a.peripheral_id).await.unwrap();
    let (conn_b, handoff_b) = central.connect(adv_b.peripheral_id).await.unwrap();

    let connected = central
        .query_devices(DeviceQueryKind::Connected, Vec::new())
        .await
        .unwrap();
    assert_eq!(connected.len(), 2);

    let db_b = central.discover_gatt(conn_b).await.unwrap();
    let ch_b = CentralHarness::find_characteristic(&db_b, "fff1").unwrap();

    central.disconnect(conn_a).await.unwrap();
    let end_a = CentralHarness::wait_connection_ended(&handoff_a.lane, Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(end_a.reason, ConnectionEndReason::Requested);
    assert!(handoff_b.lane.is_connected());

    let value_b = central
        .read(conn_b, db_b.gatt_session_id, ch_b.id)
        .await
        .unwrap();
    assert!(!value_b.is_empty());

    central.disconnect(conn_b).await.unwrap();
    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_adopt_platform_reconnects_without_scanning() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn1, _handoff1) = central.connect(adv.peripheral_id).await.unwrap();
    assert_eq!(central.create_bond(conn1).await.unwrap(), BondState::Bonded);

    let bonded = central
        .query_devices(DeviceQueryKind::Bonded, Vec::new())
        .await
        .unwrap();
    let platform_id = bonded
        .first()
        .and_then(|d| d.platform_id.clone())
        .expect("bonded device must expose platform_id");
    central.disconnect(conn1).await.unwrap();

    let adopted = central.adopt_platform(platform_id).await.unwrap();
    let (conn2, _handoff2) = central.connect(adopted).await.unwrap();
    let db2 = central.discover_gatt(conn2).await.unwrap();
    let ch2 = CentralHarness::find_characteristic(&db2, "fff1").unwrap();
    assert!(
        !central
            .read(conn2, db2.gatt_session_id, ch2.id)
            .await
            .unwrap()
            .is_empty()
    );

    central.remove_bond(conn2).await.unwrap();
    central.disconnect(conn2).await.unwrap();
    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_set_connection_priority_cycles_all_levels() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.unwrap();

    for priority in [
        ConnectionPriority::High,
        ConnectionPriority::Balanced,
        ConnectionPriority::LowPower,
    ] {
        central
            .set_connection_priority(conn_id, priority)
            .await
            .unwrap();
    }

    central.disconnect(conn_id).await.unwrap();
    central.shutdown_zero().await.unwrap();
}

#[tokio::test]
async fn scene_link_facts_mtu_rssi_cache_refresh_and_bonds() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(None, None, Duration::from_secs(3))
        .await
        .unwrap();
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.unwrap();
    let (_db, validity) = central.discover_gatt_with_validity(conn_id).await.unwrap();

    let mtu = central.query_mtu(conn_id).await.unwrap();
    assert!(mtu.mtu.is_some_and(|v| v >= 23));
    let negotiated = central.request_mtu(conn_id, 247).await.unwrap();
    assert!(negotiated.mtu.is_some_and(|v| v >= 23));

    let initial_phy = central.query_phy(conn_id).await.unwrap();
    assert_eq!(initial_phy.tx_phy, bleng_core::BlePhy::Le1m);
    assert_eq!(initial_phy.rx_phy, bleng_core::BlePhy::Le1m);
    let negotiated_phy = central
        .request_phy(conn_id, bleng_core::PhyPreference::le_2m())
        .await
        .unwrap();
    assert_eq!(negotiated_phy.tx_phy, bleng_core::BlePhy::Le2m);
    assert_eq!(negotiated_phy.rx_phy, bleng_core::BlePhy::Le2m);
    assert_eq!(central.query_phy(conn_id).await.unwrap(), negotiated_phy);
    let coded_phy = central
        .request_phy(
            conn_id,
            bleng_core::PhyPreference::le_coded(bleng_core::CodedPhyOption::S8),
        )
        .await
        .unwrap();
    assert_eq!(coded_phy.tx_phy, bleng_core::BlePhy::LeCoded);
    assert_eq!(coded_phy.rx_phy, bleng_core::BlePhy::LeCoded);

    let rssi = central.read_rssi(conn_id).await.unwrap();
    assert!(rssi < 0);

    central.refresh_gatt_cache(conn_id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), validity.invalidated())
        .await
        .expect("refresh_gatt_cache must invalidate old session");

    assert_eq!(
        central.create_bond(conn_id).await.unwrap(),
        BondState::Bonded
    );
    let bonded = central
        .query_devices(DeviceQueryKind::Bonded, Vec::new())
        .await
        .unwrap();
    assert_eq!(bonded.len(), 1);
    assert_eq!(central.remove_bond(conn_id).await.unwrap(), BondState::None);
    let bonded_after = central
        .query_devices(DeviceQueryKind::Bonded, Vec::new())
        .await
        .unwrap();
    assert!(bonded_after.is_empty());

    central.disconnect(conn_id).await.unwrap();
    central.shutdown_zero().await.unwrap();
}

#[test]
fn scene_canonical_fixture_protocol_and_burst_prng_contract() {
    let fault = FixtureCommand::ArmFault {
        conn_id: 1,
        seq: 1,
        operation: "write".into(),
        role: Some("read-write".into()),
        handle: None,
        decision: "reject".into(),
        att_error_code: 0x03,
        delay_ms: 0,
        disconnect_on_capture: false,
        hold_ms: 15_000,
    };
    let fault_json: serde_json::Value = serde_json::to_value(&fault).unwrap();
    assert_eq!(fault_json["op"], "arm-fault");
    assert_eq!(fault_json["role"], "read-write");
    assert!(fault_json.get("handle").is_none());

    let burst = FixtureCommand::StartBurst {
        conn_id: 1,
        burst_id: 7,
        role: Some("updates".into()),
        handle: None,
        mode: "notify".into(),
        count: 64,
        interval_ms: 10,
        payload_len: 20,
        progress_every: 16,
        seed: 0x1234_5678,
    };
    let encoded: serde_json::Value = serde_json::to_value(&burst).unwrap();
    assert_eq!(encoded["op"], "start-burst");
    assert_eq!(encoded["role"], "updates");
    assert_eq!(encoded["progress_every"], 16);

    let progress: FixtureEvent = serde_json::from_str(
        r#"{"event":"burst-progress","timestamp_us":50000,"conn_id":1,"generation":1,"burst_id":7,"sent":64,"confirmed":64,"failed":0,"finished":true}"#,
    )
    .unwrap();
    assert!(matches!(
        progress,
        FixtureEvent::BurstProgress {
            sent: 64,
            confirmed: 64,
            finished: true,
            ..
        }
    ));

    let p0 = expected_burst_payload(0, 20, 0x1234_5678);
    let p1 = expected_burst_payload(1, 20, 0x1234_5678);
    assert_eq!(p0.len(), 20);
    assert_eq!(&p0[0..2], &0u16.to_le_bytes());
    assert_eq!(&p1[0..2], &1u16.to_le_bytes());
    assert_ne!(p0, p1);
}

#[test]
fn scene_local_toml_device_parser_resolves_dk_slots() {
    let sample = r#"
[peripheral_nrf52840.devices.dk_a]
probe_serial = "001000000001"
port = "/dev/cu.usbmodemA"
profile = "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-a.json"

[peripheral_nrf52840.devices.dk_b]
probe_serial = "001000000002"
port = "/dev/cu.usbmodemB" # trailing comment
profile = "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-b.json"
"#;
    let (pa, sa, prof_a) = parse_local_toml_device(sample, "dk_a");
    assert_eq!(pa.as_deref(), Some("/dev/cu.usbmodemA"));
    assert_eq!(sa.as_deref(), Some("001000000001"));
    assert!(prof_a.unwrap().ends_with("multifunction-rf-v2-a.json"));

    let (pb, sb, prof_b) = parse_local_toml_device(sample, "dk_b");
    assert_eq!(pb.as_deref(), Some("/dev/cu.usbmodemB"));
    assert_eq!(sb.as_deref(), Some("001000000002"));
    assert!(prof_b.unwrap().ends_with("multifunction-rf-v2-b.json"));

    assert_eq!(parse_local_toml_device(sample, "dk_c"), (None, None, None));
}

struct LiveSession {
    spec: NrfixTargetSpec,
    owner: NrfixOwner,
    central: CentralHarness,
    adv: AdvertisementObservation,
}

impl LiveSession {
    async fn open_with_io_timeout(io_timeout: Option<Duration>) -> Self {
        let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
        let service_uuid = spec.profile.primary_service_uuid().unwrap();
        let local_name = spec.profile.local_name();
        let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
        owner.wait_advertising().expect("wait for advertising");
        let central = match io_timeout {
            Some(timeout) => CentralHarness::open_apple_with_io_timeout(timeout)
                .await
                .expect("open AppleBackend with custom watchdog"),
            None => CentralHarness::open_apple()
                .await
                .expect("open AppleBackend"),
        };
        let adv = central
            .scan_for(
                Some(service_uuid),
                Some(local_name),
                Duration::from_secs(15),
            )
            .await
            .expect("scan fixture from profile");
        Self {
            spec,
            owner,
            central,
            adv,
        }
    }

    async fn open() -> Self {
        Self::open_with_io_timeout(None).await
    }

    async fn into_connected(mut self) -> LiveConnected {
        let (conn_id, handoff) = self
            .central
            .connect(self.adv.peripheral_id)
            .await
            .expect("connect");
        let board_conn = self.owner.wait_connected().expect("peer-connected");
        let (db, validity) = self
            .central
            .discover_gatt_with_validity(conn_id)
            .await
            .expect("discover GATT");
        LiveConnected {
            spec: self.spec,
            owner: self.owner,
            central: self.central,
            adv: self.adv,
            conn_id,
            handoff,
            board_conn,
            db,
            validity,
        }
    }

    async fn finish_disconnected(self) {
        self.central.shutdown_zero().await.unwrap();
        let _summary = self.owner.finish().expect("fixture finish");
    }

    async fn disconnect_and_finish(mut self, conn_id: ConnectionId) {
        self.central.disconnect(conn_id).await.expect("disconnect");
        self.owner.wait_disconnected().expect("peer-disconnected");
        self.finish_disconnected().await;
    }
}

struct LiveConnected {
    spec: NrfixTargetSpec,
    owner: NrfixOwner,
    central: CentralHarness,
    adv: AdvertisementObservation,
    conn_id: ConnectionId,
    handoff: ConnectionHandoff,
    board_conn: u8,
    db: GattDatabase,
    validity: GattSessionValidity,
}

impl LiveConnected {
    async fn open() -> Self {
        LiveSession::open().await.into_connected().await
    }

    async fn open_with_io_timeout(io_timeout: Duration) -> Self {
        LiveSession::open_with_io_timeout(Some(io_timeout))
            .await
            .into_connected()
            .await
    }

    async fn disconnect_and_finish(mut self) {
        self.central
            .disconnect(self.conn_id)
            .await
            .expect("disconnect");
        self.owner.wait_disconnected().expect("peer-disconnected");
        self.finish_disconnected().await;
    }

    async fn finish_disconnected(self) {
        self.central.shutdown_zero().await.unwrap();
        let _summary = self.owner.finish().expect("fixture finish");
    }
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_basic_gatt_io_and_write_reject() {
    let mut live = LiveConnected::open().await;
    let rw_meta = live
        .spec
        .profile
        .characteristic("read-write")
        .unwrap()
        .clone();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    let target_att_code = configured_att_error_code(0x03);
    let rw = CentralHarness::find_characteristic(&live.db, &rw_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();

    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, ro.id)
            .await
            .unwrap(),
        ro_meta.initial_value().unwrap()
    );

    let rejected_payload = rw_meta.distinct_write_payload().unwrap();
    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            1,
            "write",
            &rw_meta.role,
            "reject",
            target_att_code,
            15_000,
            false,
        )
        .expect("arm write reject");

    let write_err = live
        .central
        .write(
            live.conn_id,
            live.db.gatt_session_id,
            rw.id,
            rejected_payload,
            WriteType::WithResponse,
        )
        .await
        .expect_err("write must be rejected with configured ATT error code");
    let (_outcome, att_code) = live.owner.wait_fault_completed(1).expect("fault-completed");
    assert_eq!(att_code, target_att_code);
    match &write_err {
        bleng_rf_rust::HarnessError::Bleng(bleng::BlengError::Operation { error: err }) => {
            assert_eq!(
                err.platform_details.as_ref().and_then(|d| d.att_code),
                Some(i32::from(target_att_code)),
                "expected ATT 0x{target_att_code:02x} error in platform_details, got: {err:?}"
            );
        }
        other => panic!("expected Operation ATT 0x{target_att_code:02x} error, got: {other:?}"),
    }

    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_write_commit_and_read_reject() {
    let mut live = LiveConnected::open().await;
    let rw_meta = live
        .spec
        .profile
        .characteristic("read-write")
        .unwrap()
        .clone();
    let target_att_code = configured_att_error_code(0x02);
    let rw = CentralHarness::find_characteristic(&live.db, &rw_meta.uuid).unwrap();

    let committed = rw_meta.distinct_write_payload().unwrap();
    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            1,
            "write",
            &rw_meta.role,
            "commit",
            0,
            15_000,
            false,
        )
        .expect("arm write commit");
    live.central
        .write(
            live.conn_id,
            live.db.gatt_session_id,
            rw.id,
            committed.clone(),
            WriteType::WithResponse,
        )
        .await
        .expect("armed write commit must succeed");
    let _ = live
        .owner
        .wait_fault_completed(1)
        .expect("commit completed");
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, rw.id)
            .await
            .unwrap(),
        committed
    );

    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            2,
            "read",
            &rw_meta.role,
            "reject",
            target_att_code,
            15_000,
            false,
        )
        .expect("arm read reject");
    assert!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, rw.id)
            .await
            .is_err(),
        "armed read reject must fail"
    );
    let (_outcome, code) = live
        .owner
        .wait_fault_completed(2)
        .expect("read reject completed");
    assert_eq!(code, target_att_code);

    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_ccc_enable_and_disable_reject() {
    let mut live = LiveConnected::open().await;
    let updates_meta = live.spec.profile.characteristic("updates").unwrap().clone();
    let target_att_code = configured_att_error_code(0x0E);
    let updates = CentralHarness::find_characteristic(&live.db, &updates_meta.uuid).unwrap();

    // 1. Refuse CCCD enable on `updates` (resolved automatically to updates_ccc by nrfix!).
    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            1,
            "ccc",
            &updates_meta.role,
            "reject",
            target_att_code,
            15_000,
            false,
        )
        .expect("arm ccc enable reject");
    assert!(
        live.central
            .subscribe(
                live.conn_id,
                live.db.gatt_session_id,
                updates.id,
                NotificationModeRequest::RequireNotification,
            )
            .await
            .is_err(),
        "CCC enable must fail when armed with reject"
    );
    let _ = live
        .owner
        .wait_fault_completed(1)
        .expect("ccc enable reject");

    // 2. Clean subscribe succeeds, then refuse CCCD disable.
    let (sub, _delivery) = live
        .central
        .subscribe(
            live.conn_id,
            live.db.gatt_session_id,
            updates.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subsequent subscribe must succeed");
    live.owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd enabled");

    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            2,
            "ccc",
            &updates_meta.role,
            "reject",
            target_att_code,
            15_000,
            false,
        )
        .expect("arm ccc disable reject");
    assert!(
        live.central
            .unsubscribe(live.conn_id, live.db.gatt_session_id, sub.subscription)
            .await
            .is_err(),
        "CCC disable must fail when armed with reject"
    );
    let _ = live
        .owner
        .wait_fault_completed(2)
        .expect("ccc disable reject");

    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_notification_and_indication_stream() {
    let mut live = LiveConnected::open().await;
    let updates_meta = live.spec.profile.characteristic("updates").unwrap().clone();
    let indications_meta = live
        .spec
        .profile
        .characteristic("indications")
        .unwrap()
        .clone();
    let notify_payload = live.spec.profile.notification_value().unwrap();

    let updates_ch = CentralHarness::find_characteristic(&live.db, &updates_meta.uuid).unwrap();
    let ind_ch = CentralHarness::find_characteristic(&live.db, &indications_meta.uuid).unwrap();

    let (sub_n, delivery_n) = live
        .central
        .subscribe(
            live.conn_id,
            live.db.gatt_session_id,
            updates_ch.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe notification");
    live.owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("notify cccd");
    live.owner
        .send(&FixtureCommand::Publish {
            conn_id: live.board_conn,
            role: Some(updates_meta.role.clone()),
            handle: None,
            mode: "notify".into(),
            value_hex: encode_hex(&notify_payload),
        })
        .expect("publish notification");
    assert_eq!(
        CentralHarness::next_notification(&delivery_n, Duration::from_secs(5))
            .await
            .expect("receive notification"),
        notify_payload
    );

    let (sub_i, delivery_i) = live
        .central
        .subscribe(
            live.conn_id,
            live.db.gatt_session_id,
            ind_ch.id,
            NotificationModeRequest::RequireIndication,
        )
        .await
        .expect("subscribe indication");
    live.owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 2, .. }))
        .expect("indicate cccd");
    live.owner
        .send(&FixtureCommand::Publish {
            conn_id: live.board_conn,
            role: Some(indications_meta.role.clone()),
            handle: None,
            mode: "indicate".into(),
            value_hex: encode_hex(&notify_payload),
        })
        .expect("publish indication");
    assert_eq!(
        CentralHarness::next_notification(&delivery_i, Duration::from_secs(5))
            .await
            .expect("receive indication"),
        notify_payload
    );

    live.central
        .unsubscribe(live.conn_id, live.db.gatt_session_id, sub_n.subscription)
        .await
        .expect("unsubscribe notify");
    live.central
        .unsubscribe(live.conn_id, live.db.gatt_session_id, sub_i.subscription)
        .await
        .expect("unsubscribe indicate");
    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_descriptor_io_and_link_facts() {
    let live = LiveConnected::open().await;
    let updates_meta = live.spec.profile.characteristic("updates").unwrap();
    let desc_meta = updates_meta
        .descriptors
        .first()
        .expect("profile updates characteristic must declare a descriptor");

    let updates_ch = CentralHarness::find_characteristic(&live.db, &updates_meta.uuid).unwrap();
    let desc = CentralHarness::find_descriptor(updates_ch, &desc_meta.uuid).unwrap();
    assert_eq!(
        live.central
            .read_descriptor(
                live.conn_id,
                live.db.gatt_session_id,
                updates_ch.id,
                desc.id
            )
            .await
            .expect("read profile descriptor"),
        desc_meta.initial_value().unwrap()
    );

    let mtu = live
        .central
        .query_mtu(live.conn_id)
        .await
        .expect("query MTU");
    assert!(
        mtu.mtu.is_some_and(|v| v >= 23)
            || mtu.maximum_write_without_response.is_some_and(|v| v >= 20)
            || mtu.maximum_write_with_response.is_some_and(|v| v >= 20),
        "expected valid MTU or CoreBluetooth max write length, got {mtu:?}"
    );
    let rssi = live
        .central
        .read_rssi(live.conn_id)
        .await
        .expect("read RSSI");
    assert!(rssi < 0);

    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_passive_disconnect_and_recovery() {
    let mut live = LiveConnected::open().await;
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();

    live.owner
        .send(&FixtureCommand::EndLink {
            conn_id: live.board_conn,
            reason: 0x13,
        })
        .expect("end-link");
    live.owner
        .wait_disconnected()
        .expect("board disconnected #1");
    let end = CentralHarness::wait_connection_ended(&live.handoff.lane, Duration::from_secs(10))
        .await
        .expect("observe passive disconnect");
    assert_eq!(end.reason, ConnectionEndReason::Unrequested);
    CentralHarness::wait_gatt_invalidated(&live.validity, Duration::from_secs(5))
        .await
        .expect("GATT session #1 invalidated");

    let (conn2, _handoff2) = live
        .central
        .connect(live.adv.peripheral_id)
        .await
        .expect("reconnect #2");
    let _board_conn2 = live.owner.wait_connected().expect("connected #2");
    let db2 = live
        .central
        .discover_gatt(conn2)
        .await
        .expect("discover #2");
    let ro = CentralHarness::find_characteristic(&db2, &ro_meta.uuid).unwrap();
    assert_eq!(
        live.central
            .read(conn2, db2.gatt_session_id, ro.id)
            .await
            .unwrap(),
        ro_meta.initial_value().unwrap()
    );

    live.central.disconnect(conn2).await.expect("disconnect #2");
    live.owner
        .wait_disconnected()
        .expect("board disconnected #2");
    live.finish_disconnected().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_repeated_recovery() {
    let cycles = configured_recovery_cycles(3);
    let mut live = LiveSession::open().await;
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();

    for cycle in 1..=cycles {
        let (conn_id, handoff) = live
            .central
            .connect(live.adv.peripheral_id)
            .await
            .expect("connect");
        let board_conn = live.owner.wait_connected().expect("connected");
        let (db, validity) = live
            .central
            .discover_gatt_with_validity(conn_id)
            .await
            .unwrap();
        let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();
        assert_eq!(
            live.central
                .read(conn_id, db.gatt_session_id, ro.id)
                .await
                .unwrap(),
            ro_meta.initial_value().unwrap(),
            "cycle {cycle} readback mismatch"
        );
        if cycle < cycles {
            live.owner
                .send(&FixtureCommand::EndLink {
                    conn_id: board_conn,
                    reason: 0x13,
                })
                .expect("end-link");
            live.owner.wait_disconnected().expect("board disconnected");
            let end = CentralHarness::wait_connection_ended(&handoff.lane, Duration::from_secs(10))
                .await
                .expect("passive disconnect");
            assert_eq!(end.reason, ConnectionEndReason::Unrequested);
            CentralHarness::wait_gatt_invalidated(&validity, Duration::from_secs(5))
                .await
                .expect("GATT session invalidated");
        } else {
            live.central
                .disconnect(conn_id)
                .await
                .expect("final disconnect");
            live.owner
                .wait_disconnected()
                .expect("final board disconnect");
        }
    }

    live.finish_disconnected().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + two nRF52840 DKs (BLENG_RF_* & BLENG_RF_B_*)"]
async fn hardware_apple_two_peers_and_peer_loss() {
    let spec_a = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* for DK-A");
    let spec_b = NrfixTargetSpec::from_env_secondary().expect("configure BLENG_RF_B_* for DK-B");

    let mut owner_a = NrfixOwner::spawn(&spec_a).expect("spawn DK-A");
    let mut owner_b = NrfixOwner::spawn(&spec_b).expect("spawn DK-B");
    owner_a.wait_advertising().expect("DK-A advertising");
    owner_b.wait_advertising().expect("DK-B advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv_a = central
        .scan_for(
            Some(spec_a.profile.primary_service_uuid().unwrap()),
            Some(spec_a.profile.local_name()),
            Duration::from_secs(15),
        )
        .await
        .expect("scan DK-A");
    let adv_b = central
        .scan_for(
            Some(spec_b.profile.primary_service_uuid().unwrap()),
            Some(spec_b.profile.local_name()),
            Duration::from_secs(15),
        )
        .await
        .expect("scan DK-B");

    let (_conn_a, handoff_a) = central
        .connect(adv_a.peripheral_id)
        .await
        .expect("connect DK-A");
    let board_a = owner_a.wait_connected().expect("DK-A connected");
    let (conn_b, handoff_b) = central
        .connect(adv_b.peripheral_id)
        .await
        .expect("connect DK-B");
    let _board_b = owner_b.wait_connected().expect("DK-B connected");

    let db_b = central.discover_gatt(conn_b).await.expect("discover DK-B");
    let ro_b_meta = spec_b.profile.characteristic("read-only").unwrap();
    let ro_b = CentralHarness::find_characteristic(&db_b, &ro_b_meta.uuid).unwrap();

    owner_a
        .send(&FixtureCommand::EndLink {
            conn_id: board_a,
            reason: 0x13,
        })
        .expect("drop DK-A");
    owner_a.wait_disconnected().expect("DK-A disconnected");
    let end_a = CentralHarness::wait_connection_ended(&handoff_a.lane, Duration::from_secs(10))
        .await
        .expect("observe DK-A loss");
    assert_eq!(end_a.reason, ConnectionEndReason::Unrequested);
    assert!(handoff_b.lane.is_connected());

    assert_eq!(
        central
            .read(conn_b, db_b.gatt_session_id, ro_b.id)
            .await
            .expect("DK-B read after DK-A loss"),
        ro_b_meta.initial_value().unwrap()
    );

    central.disconnect(conn_b).await.expect("disconnect DK-B");
    owner_b.wait_disconnected().expect("DK-B disconnected");
    central.shutdown_zero().await.unwrap();
    let _ = owner_a.finish().expect("finish DK-A");
    let _ = owner_b.finish().expect("finish DK-B");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_burst_throughput_and_integrity() {
    let mut live = LiveConnected::open().await;
    let updates_meta = live.spec.profile.characteristic("updates").unwrap().clone();
    let burst_count: u16 = 32;
    let payload_len: u8 = 20;
    let seed: u32 = 0x5EED_CAFE;

    let updates_ch = CentralHarness::find_characteristic(&live.db, &updates_meta.uuid).unwrap();
    let (sub, delivery) = live
        .central
        .subscribe(
            live.conn_id,
            live.db.gatt_session_id,
            updates_ch.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe updates");
    live.owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd-changed");

    live.owner
        .send(&FixtureCommand::StartBurst {
            conn_id: live.board_conn,
            burst_id: 1,
            role: Some(updates_meta.role.clone()),
            handle: None,
            mode: "notify".into(),
            count: burst_count,
            interval_ms: 15,
            payload_len,
            progress_every: 8,
            seed,
        })
        .expect("start burst");

    for index in 0..burst_count {
        let received = CentralHarness::next_notification(&delivery, Duration::from_secs(5))
            .await
            .expect("burst notification packet");
        assert_eq!(
            received,
            expected_burst_payload(index, payload_len, seed),
            "burst packet {index} corrupted or out of order"
        );
    }

    live.owner
        .wait_for(|e| matches!(e, FixtureEvent::BurstProgress { finished: true, .. }))
        .expect("burst finished event");

    live.central
        .unsubscribe(live.conn_id, live.db.gatt_session_id, sub.subscription)
        .await
        .expect("unsubscribe");
    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_dynamic_advertising_and_gatt_mutation() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let dynamic_name = format!("{}-Dyn", spec.profile.local_name());

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name: dynamic_name.clone(),
            mfg_company_id: 0x0059,
            mfg_payload_hex: "cafe".into(),
            connectable: true,
            tx_power_dbm: 0,
        })
        .expect("update advertising");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::AdvertisingUpdated { .. }))
        .expect("advertising-updated");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(None, Some(&dynamic_name), Duration::from_secs(15))
        .await
        .expect("scan dynamically updated local name");
    assert!(
        adv.manufacturer_data
            .iter()
            .any(|entry| entry.company_id == 0x0059 && entry.payload == [0xca, 0xfe]),
        "expected updated manufacturer_data (0x0059: cafe), got: {:?}",
        adv.manufacturer_data
    );
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let _board_conn = owner.wait_connected().expect("peer-connected");

    for mutation in ["add-service", "remove-service"] {
        owner
            .send(&FixtureCommand::MutateGatt {
                mutation: mutation.into(),
                service_uuid_hex: "9499b6a9cd1c4295b2072f7fecc0c75b".into(),
                service_changed_handle: 0,
            })
            .expect("mutate-gatt");
        owner
            .wait_for(|e| matches!(e, FixtureEvent::GattChanged { .. }))
            .expect("gatt-changed");
    }

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    central.shutdown_zero().await.unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_held_read_cancel_and_lane_recovery() {
    let mut live = LiveConnected::open().await;
    let rw_meta = live
        .spec
        .profile
        .characteristic("read-write")
        .unwrap()
        .clone();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    let rw = CentralHarness::find_characteristic(&live.db, &rw_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();

    // 1. Arm a HELD read fault on `read-write` so the DK captures and parks the ATT Read Request.
    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            1,
            "read",
            &rw_meta.role,
            "hold",
            0,
            15_000,
            false,
        )
        .expect("arm held read");

    // 2. Submit in-flight read from Central and confirm the DK actually captured it (`FaultHeld`).
    let read_op = live
        .central
        .engine()
        .begin_read_characteristic(live.conn_id, live.db.gatt_session_id, rw.id)
        .expect("begin held read");
    let held_handle = live.owner.wait_fault_held(1).expect("fault-held");
    assert!(held_handle > 0);

    // 3. On CoreBluetooth, an in-flight ATT read cannot be cancelled at the OS layer, so
    //    `AppleBackend` truthfully reports `CancelOutcome::NotCancellable` while the request
    //    remains parked on the DK until explicitly resolved via `ResolveFault`.
    let cancel_outcome = read_op.cancel().await.expect("cancel held read");
    assert_eq!(cancel_outcome, CancelOutcome::NotCancellable);

    live.owner
        .send(&FixtureCommand::ResolveFault {
            conn_id: live.board_conn,
            seq: 1,
            decision: "reject".into(),
            att_error_code: 0x0E,
        })
        .expect("resolve held read");
    let read_err = read_op
        .wait(5_000)
        .await
        .expect_err("resolved held read must surface ATT 0x0E rejection");
    match &read_err {
        bleng::BlengError::Operation { error: err } => {
            assert_eq!(
                err.platform_details.as_ref().and_then(|d| d.att_code),
                Some(0x0E),
                "expected ATT 0x0E rejection in platform_details, got: {err:?}"
            );
        }
        other => panic!("expected Operation ATT 0x0E rejection from ResolveFault, got: {other:?}"),
    }
    let (_outcome, code) = live.owner.wait_fault_completed(1).expect("fault-completed");
    assert_eq!(code, 0x0E);

    // 4. Prove the GATT lane recovered cleanly with a normal read on `read-only`.
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, ro.id)
            .await
            .expect("post-cancel read must recover"),
        ro_meta.initial_value().unwrap()
    );

    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_nonconnectable_adv_and_cancel_connect() {
    let mut live = LiveSession::open().await;
    let local_name = live.spec.profile.local_name().to_owned();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();

    // 1. Switch DK to non-connectable advertising so a connect attempt remains pending.
    live.owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name: format!("{local_name}-NC"),
            mfg_company_id: 0x0059,
            mfg_payload_hex: "0001".into(),
            connectable: false,
            tx_power_dbm: 0,
        })
        .expect("set non-connectable");
    live.owner
        .wait_for(|e| {
            matches!(
                e,
                FixtureEvent::AdvertisingUpdated {
                    connectable: false,
                    ..
                }
            )
        })
        .expect("non-connectable updated");

    // 2. Submit connect and cancel while pending; verify zero ghost links.
    let handoff = live
        .central
        .begin_connect(live.adv.peripheral_id)
        .expect("begin pending connect");
    tokio::time::sleep(Duration::from_millis(350)).await;
    let cancel_outcome = handoff
        .operation
        .cancel()
        .await
        .expect("cancel pending connect");
    assert_eq!(cancel_outcome, CancelOutcome::Requested);
    assert!(
        handoff.operation.wait(5_000).await.is_err(),
        "cancelled connect to non-connectable peer must not succeed"
    );

    // 3. Restore connectable advertising and verify a fresh connect + readback succeeds cleanly.
    live.owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name,
            mfg_company_id: 0x0059,
            mfg_payload_hex: "0002".into(),
            connectable: true,
            tx_power_dbm: 0,
        })
        .expect("restore connectable");
    live.owner
        .wait_for(|e| {
            matches!(
                e,
                FixtureEvent::AdvertisingUpdated {
                    connectable: true,
                    ..
                }
            )
        })
        .expect("connectable restored");

    let (conn_id, _handoff2) = live
        .central
        .connect(live.adv.peripheral_id)
        .await
        .expect("reconnect after restoring connectable adv");
    let _board_conn = live.owner.wait_connected().expect("peer-connected");
    let db = live
        .central
        .discover_gatt(conn_id)
        .await
        .expect("discover GATT");
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();
    assert_eq!(
        live.central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("read-only readback"),
        ro_meta.initial_value().unwrap()
    );

    live.disconnect_and_finish(conn_id).await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_subscription_concurrent_read() {
    let mut live = LiveConnected::open().await;
    let updates_meta = live.spec.profile.characteristic("updates").unwrap().clone();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    let rw_meta = live
        .spec
        .profile
        .characteristic("read-write")
        .unwrap()
        .clone();
    let notify_payload = live.spec.profile.notification_value().unwrap();

    let updates = CentralHarness::find_characteristic(&live.db, &updates_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();
    let rw = CentralHarness::find_characteristic(&live.db, &rw_meta.uuid).unwrap();

    let (sub, delivery) = live
        .central
        .subscribe(
            live.conn_id,
            live.db.gatt_session_id,
            updates.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe updates");
    live.owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd enabled");

    // Reads on sibling characteristics must succeed cleanly while a notification subscription is live.
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, ro.id)
            .await
            .expect("concurrent read-only"),
        ro_meta.initial_value().unwrap()
    );
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, rw.id)
            .await
            .expect("concurrent read-write"),
        rw_meta.initial_value().unwrap()
    );

    live.owner
        .send(&FixtureCommand::Publish {
            conn_id: live.board_conn,
            role: Some(updates_meta.role.clone()),
            handle: None,
            mode: "notify".into(),
            value_hex: encode_hex(&notify_payload),
        })
        .expect("publish notification");
    assert_eq!(
        CentralHarness::next_notification(&delivery, Duration::from_secs(5))
            .await
            .expect("receive notification after concurrent reads"),
        notify_payload
    );

    live.central
        .unsubscribe(live.conn_id, live.db.gatt_session_id, sub.subscription)
        .await
        .expect("unsubscribe");
    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_adopt_platform_reconnect_without_scan() {
    let mut live = LiveConnected::open().await;
    let service_uuid = live.spec.profile.primary_service_uuid().unwrap().to_owned();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    let canonical_svc = BluetoothUuid::canonicalize(&service_uuid).unwrap();

    // 1. Capture CoreBluetooth platform_id from connected device inventory, then disconnect and close #1.
    let connected = live
        .central
        .query_devices(DeviceQueryKind::Connected, vec![canonical_svc])
        .await
        .expect("query connected peripherals");
    let platform_id = connected
        .iter()
        .find_map(|d| d.platform_id.clone())
        .expect("connected CoreBluetooth peer must expose platform_id");
    live.central
        .disconnect(live.conn_id)
        .await
        .expect("disconnect #1");
    live.owner
        .wait_disconnected()
        .expect("peer-disconnected #1");
    live.central.shutdown_zero().await.unwrap();

    // 2. Open a fresh Central and reconnect via adopt_platform WITHOUT scanning.
    let central2 = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend #2");
    let adopted = central2
        .adopt_platform(platform_id)
        .await
        .expect("adopt platform_id");
    let (conn2, _handoff2) = central2
        .connect(adopted)
        .await
        .expect("connect adopted without scan");
    let _board2 = live.owner.wait_connected().expect("peer-connected #2");
    let db2 = central2
        .discover_gatt(conn2)
        .await
        .expect("discover GATT #2");
    let ro = CentralHarness::find_characteristic(&db2, &ro_meta.uuid).unwrap();
    assert_eq!(
        central2
            .read(conn2, db2.gatt_session_id, ro.id)
            .await
            .expect("read-only after adopt_platform"),
        ro_meta.initial_value().unwrap()
    );

    central2.disconnect(conn2).await.expect("disconnect #2");
    live.owner
        .wait_disconnected()
        .expect("peer-disconnected #2");
    central2.shutdown_zero().await.unwrap();
    let _summary = live.owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_renew_lease_and_stop_burst() {
    let mut live = LiveConnected::open().await;
    let updates_meta = live.spec.profile.characteristic("updates").unwrap().clone();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    let payload_len: u8 = 20;
    let seed: u32 = 0x1234_ABCD;

    // 1. Renew board session lease mid-run and confirm Ack.
    live.owner
        .send_and_ack(
            &FixtureCommand::RenewLease { lease_seconds: 180 },
            "renew-lease",
        )
        .expect("renew-lease");

    let updates = CentralHarness::find_characteristic(&live.db, &updates_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();

    let (sub, delivery) = live
        .central
        .subscribe(
            live.conn_id,
            live.db.gatt_session_id,
            updates.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe updates");
    live.owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd enabled");

    // 2. Start a 64-packet burst, verify first 4 packets, then abort mid-stream via StopBurst.
    live.owner
        .send(&FixtureCommand::StartBurst {
            conn_id: live.board_conn,
            burst_id: 2,
            role: Some(updates_meta.role.clone()),
            handle: None,
            mode: "notify".into(),
            count: 64,
            interval_ms: 25,
            payload_len,
            progress_every: 16,
            seed,
        })
        .expect("start burst");

    for index in 0..4u16 {
        let received = CentralHarness::next_notification(&delivery, Duration::from_secs(5))
            .await
            .expect("burst prefix packet");
        assert_eq!(received, expected_burst_payload(index, payload_len, seed));
    }

    live.owner
        .send_and_ack(
            &FixtureCommand::StopBurst {
                conn_id: live.board_conn,
                burst_id: 2,
            },
            "stop-burst",
        )
        .expect("stop-burst");

    // 3. Prove the link remains healthy for GATT reads after cancelling the burst.
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, ro.id)
            .await
            .expect("read-only after stop-burst"),
        ro_meta.initial_value().unwrap()
    );

    live.central
        .unsubscribe(live.conn_id, live.db.gatt_session_id, sub.subscription)
        .await
        .expect("unsubscribe");
    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_watchdog_expiry_retires_held_read() {
    // Configure a 5s Apple I/O watchdog so backend retirement fires cleanly ahead of
    // CoreBluetooth's ~30s ATT timeout.
    let mut live = LiveConnected::open_with_io_timeout(Duration::from_secs(5)).await;
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    let ro = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();

    // Arm a 25s deferred hold on `read-only` so the 5s Apple watchdog expires while held.
    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            1,
            "read",
            &ro_meta.role,
            "hold",
            0,
            25_000,
            false,
        )
        .expect("arm held read");

    let read_op = live
        .central
        .engine()
        .begin_read_characteristic(live.conn_id, live.db.gatt_session_id, ro.id)
        .expect("begin held read");
    let held_handle = live.owner.wait_fault_held(1).expect("fault-held");
    assert!(held_handle > 0);

    // Let the 5s AppleBackend I/O watchdog expire without resolving the fault.
    // Explicitly assert backend Operation(Timeout), rejecting caller-side BlengError::Timeout.
    let read_err = read_op
        .wait(12_000)
        .await
        .expect_err("held read must fail on Apple watchdog expiry");
    assert!(
        matches!(
            &read_err,
            bleng::BlengError::Operation { error }
                if error.category == bleng_core::BleErrorCategory::Timeout
        ),
        "expected backend Operation(Timeout) from Apple watchdog expiry, got: {read_err:?}"
    );

    // Watchdog expiry must retire the link fail-closed and invalidate the GATT session.
    let end = CentralHarness::wait_connection_ended(&live.handoff.lane, Duration::from_secs(10))
        .await
        .expect("watchdog must retire the link");
    assert_eq!(end.reason, ConnectionEndReason::Unrequested);
    CentralHarness::wait_gatt_invalidated(&live.validity, Duration::from_secs(5))
        .await
        .expect("watchdog must invalidate GATT session");
    live.owner
        .wait_disconnected()
        .expect("board must observe native link cancellation");

    live.finish_disconnected().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_service_changed_rediscovery() {
    let mut live = LiveConnected::open().await;
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    // ATT little-endian bytes for dynamic primary service `5bc7c0ec-7f2f-07b2-9542-1ccda9b69994`.
    let dynamic_uuid_att_hex = "9499b6a9cd1c4295b2072f7fecc0c75b";
    let dynamic_uuid = BluetoothUuid::canonicalize("5bc7c0ec-7f2f-07b2-9542-1ccda9b69994").unwrap();

    // 1. Initial discovery must not include the dynamic service.
    assert!(
        !live.db.services.iter().any(|s| s.uuid == dynamic_uuid),
        "dynamic service must be absent before MutateGatt::AddService"
    );
    let ro1 = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();

    // 2. Add dynamic service while connected -> DK sends Service Changed indication ->
    //    CoreBluetooth fires `didModifyServices:` -> AppleBackend invalidates db1.
    live.owner
        .send(&FixtureCommand::MutateGatt {
            mutation: "add-service".into(),
            service_uuid_hex: dynamic_uuid_att_hex.into(),
            service_changed_handle: 0,
        })
        .expect("mutate-gatt add");
    live.owner
        .wait_for(|e| {
            matches!(e, FixtureEvent::GattChanged { mutation, .. } if mutation == "add-service")
        })
        .expect("gatt-changed add");

    CentralHarness::wait_gatt_invalidated(&live.validity, Duration::from_secs(10))
        .await
        .expect("Service Changed must invalidate GATT session #1");
    assert!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, ro1.id)
            .await
            .is_err(),
        "stale GATT session read must fail closed after Service Changed"
    );

    // 3. Rediscover on the same link and verify the dynamic service is now present.
    let (db2, validity2) = live
        .central
        .discover_gatt_with_validity(live.conn_id)
        .await
        .expect("rediscover GATT after add");
    assert!(
        db2.services.iter().any(|s| s.uuid == dynamic_uuid),
        "dynamic service must be discovered after MutateGatt::AddService"
    );

    // 4. Remove dynamic service -> invalidate db2 -> rediscover and verify removal + clean readback.
    live.owner
        .send(&FixtureCommand::MutateGatt {
            mutation: "remove-service".into(),
            service_uuid_hex: dynamic_uuid_att_hex.into(),
            service_changed_handle: 0,
        })
        .expect("mutate-gatt remove");
    live.owner
        .wait_for(|e| {
            matches!(e, FixtureEvent::GattChanged { mutation, .. } if mutation == "remove-service")
        })
        .expect("gatt-changed remove");

    CentralHarness::wait_gatt_invalidated(&validity2, Duration::from_secs(10))
        .await
        .expect("Service Changed remove must invalidate GATT session #2");
    let db3 = live
        .central
        .discover_gatt(live.conn_id)
        .await
        .expect("rediscover GATT after remove");
    assert!(
        !db3.services.iter().any(|s| s.uuid == dynamic_uuid),
        "dynamic service must disappear after MutateGatt::RemoveService"
    );
    let ro3 = CentralHarness::find_characteristic(&db3, &ro_meta.uuid).unwrap();
    assert_eq!(
        live.central
            .read(live.conn_id, db3.gatt_session_id, ro3.id)
            .await
            .expect("read-only after rediscovery"),
        ro_meta.initial_value().unwrap()
    );

    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_queued_read_cancel_behind_held_read() {
    let mut live = LiveConnected::open().await;
    let rw_meta = live
        .spec
        .profile
        .characteristic("read-write")
        .unwrap()
        .clone();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    let rw = CentralHarness::find_characteristic(&live.db, &rw_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();

    // 1. Arm a HELD read fault on `read-write` and wait until the DK captures op1.
    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            1,
            "read",
            &rw_meta.role,
            "hold",
            0,
            15_000,
            false,
        )
        .expect("arm held read");

    let op1 = live
        .central
        .engine()
        .begin_read_characteristic(live.conn_id, live.db.gatt_session_id, rw.id)
        .expect("begin op1");
    let held_handle = live.owner.wait_fault_held(1).expect("fault-held");
    assert!(held_handle > 0);

    // 2. Submit op2 on `read-only` while op1 occupies the GATT serialization lane;
    //    op2 stays queued in AppleBackend and MUST cancel cleanly with `CancelOutcome::Requested`.
    let op2 = live
        .central
        .engine()
        .begin_read_characteristic(live.conn_id, live.db.gatt_session_id, ro.id)
        .expect("begin queued op2");
    let cancel_outcome = op2.cancel().await.expect("cancel queued op2");
    assert_eq!(cancel_outcome, CancelOutcome::Requested);
    assert!(
        op2.wait(5_000).await.is_err(),
        "cancelled queued read must fail with cancellation error"
    );

    // 3. Resolve op1 with Commit and verify both op1 and a subsequent fresh read succeed.
    live.owner
        .send(&FixtureCommand::ResolveFault {
            conn_id: live.board_conn,
            seq: 1,
            decision: "commit".into(),
            att_error_code: 0,
        })
        .expect("resolve op1 commit");
    assert_eq!(
        op1.wait(5_000).await.expect("committed op1 read"),
        rw_meta.initial_value().unwrap()
    );
    let _ = live.owner.wait_fault_completed(1).expect("fault-completed");

    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, ro.id)
            .await
            .expect("fresh read after queued cancel"),
        ro_meta.initial_value().unwrap()
    );

    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_disconnect_during_inflight_gatt_and_abort_fault() {
    let mut live = LiveConnected::open().await;
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();
    let rw_meta = live
        .spec
        .profile
        .characteristic("read-write")
        .unwrap()
        .clone();
    let ro = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();
    let rw = CentralHarness::find_characteristic(&live.db, &rw_meta.uuid).unwrap();

    // 1. Arm a reject fault, then cancel it with `AbortFault` and verify the read succeeds cleanly.
    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            1,
            "read",
            &ro_meta.role,
            "reject",
            0x0E,
            15_000,
            false,
        )
        .expect("arm reject");
    live.owner
        .send_and_ack(
            &FixtureCommand::AbortFault {
                conn_id: live.board_conn,
                seq: 1,
            },
            "abort-fault",
        )
        .expect("abort-fault");
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, ro.id)
            .await
            .expect("read must succeed after AbortFault"),
        ro_meta.initial_value().unwrap()
    );

    // 2. Arm `disconnect_on_capture: true` on `read-write`: board tears down the BLE link
    //    the instant our ATT Read Request arrives, retiring the in-flight read fail-closed.
    live.owner
        .arm_fault_and_ack(
            live.board_conn,
            2,
            "read",
            &rw_meta.role,
            "drop-silent",
            0,
            15_000,
            true,
        )
        .expect("arm disconnect-on-capture");

    assert!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, rw.id)
            .await
            .is_err(),
        "in-flight read interrupted by peripheral disconnect must fail closed"
    );
    let end = CentralHarness::wait_connection_ended(&live.handoff.lane, Duration::from_secs(10))
        .await
        .expect("observe Unrequested disconnect");
    assert_eq!(end.reason, ConnectionEndReason::Unrequested);
    CentralHarness::wait_gatt_invalidated(&live.validity, Duration::from_secs(5))
        .await
        .expect("GATT session invalidated on mid-IO disconnect");
    live.owner
        .wait_disconnected()
        .expect("board peer-disconnected");

    live.finish_disconnected().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_large_mtu_phy_2m_and_write_without_response_flow() {
    let mut live = LiveConnected::open().await;
    let rw_meta = live
        .spec
        .profile
        .characteristic("read-write")
        .unwrap()
        .clone();
    let wo_meta = live
        .spec
        .profile
        .characteristic("write-only")
        .unwrap()
        .clone();
    let updates_meta = live.spec.profile.characteristic("updates").unwrap().clone();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();

    let rw = CentralHarness::find_characteristic(&live.db, &rw_meta.uuid).unwrap();
    let wo = CentralHarness::find_characteristic(&live.db, &wo_meta.uuid).unwrap();
    let updates = CentralHarness::find_characteristic(&live.db, &updates_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&live.db, &ro_meta.uuid).unwrap();

    // 1. Upgrade the active radio link to LE 2M PHY and verify real PHY negotiation from board.
    live.owner
        .send_and_ack(
            &FixtureCommand::ConfigureLink {
                preferred_rx_mtu: 0,
                preferred_phy: "2m".into(),
                conn_interval_min_1250us: 0,
                conn_interval_max_1250us: 0,
            },
            "configure-link",
        )
        .expect("configure-link LE 2M");
    live.owner
        .wait_for(|e| {
            matches!(
                e,
                FixtureEvent::LinkUpdated { tx_phy, rx_phy, .. }
                    if tx_phy == "2m" && rx_phy == "2m"
            )
        })
        .expect("board must report LinkUpdated with LE 2M TX/RX PHY");

    // 1b. Verify Apple CoreBluetooth refuses client-initiated PHY read/request honestly with NotSupported
    // while keeping the live LE 2M link intact.
    assert!(matches!(
        live.central.query_phy(live.conn_id).await,
        Err(bleng_rf_rust::HarnessError::Bleng(
            bleng::BlengError::DispatchRejected {
                error: bleng_core::CommandDispatchError::NotSupported { .. }
            }
        ))
    ));
    assert!(matches!(
        live.central
            .request_phy(live.conn_id, bleng_core::PhyPreference::le_2m())
            .await,
        Err(bleng_rf_rust::HarnessError::Bleng(
            bleng::BlengError::DispatchRejected {
                error: bleng_core::CommandDispatchError::NotSupported { .. }
            }
        ))
    ));

    // 2. Verify negotiated ATT MTU supports payloads well above the 20-byte legacy BLE 4.0 ceiling.
    //    CoreBluetooth reports `maximum_write_with_response = 512` (Long Write constant) regardless
    //    of ATT MTU, while `maximum_write_without_response` directly reflects `ATT_MTU - 3`.
    let mtu = live
        .central
        .query_mtu(live.conn_id)
        .await
        .expect("query MTU");
    let max_wnr = mtu
        .maximum_write_without_response
        .or_else(|| mtu.mtu.map(|m| m.saturating_sub(3)))
        .expect("negotiated ATT write-without-response ceiling");
    assert!(
        max_wnr >= 24,
        "expected negotiated large ATT MTU (ATT_MTU - 3 >= 24), got {mtu:?}"
    );
    let large_len = usize::from(max_wnr).min(180);
    let large_payload: Vec<u8> = (0..large_len)
        .map(|i| ((i * 37 + 11) & 0xFF) as u8)
        .collect();

    // 3. Large-payload WriteWithResponse + Readback over LE 2M PHY.
    live.central
        .write(
            live.conn_id,
            live.db.gatt_session_id,
            rw.id,
            large_payload.clone(),
            WriteType::WithResponse,
        )
        .await
        .expect("large write-with-response");
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, rw.id)
            .await
            .expect("large readback"),
        large_payload
    );

    // 4. Large-payload Notification over LE 2M PHY.
    let (sub, delivery) = live
        .central
        .subscribe(
            live.conn_id,
            live.db.gatt_session_id,
            updates.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe updates");
    live.owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd enabled");
    live.owner
        .send(&FixtureCommand::Publish {
            conn_id: live.board_conn,
            role: Some(updates_meta.role.clone()),
            handle: None,
            mode: "notify".into(),
            value_hex: encode_hex(&large_payload),
        })
        .expect("publish large notification");
    assert_eq!(
        CentralHarness::next_notification(&delivery, Duration::from_secs(5))
            .await
            .expect("receive large notification"),
        large_payload
    );

    // 5. 16-packet WriteWithoutResponse burst exercising CoreBluetooth write capacity pacing,
    // plus a verified WriteWithoutResponse sentinel on read-write proving air-link delivery.
    let wnr_len = usize::from(max_wnr).min(64);
    for seq in 0u8..16 {
        let mut pkt = vec![seq; wnr_len];
        pkt[0] = 0xA5;
        pkt[1] = seq;
        live.central
            .write(
                live.conn_id,
                live.db.gatt_session_id,
                wo.id,
                pkt,
                WriteType::WithoutResponse,
            )
            .await
            .expect("write-without-response packet");
    }
    let mut wnr_sentinel = vec![0x5Au8; wnr_len];
    wnr_sentinel[0] = 0xA5;
    wnr_sentinel[wnr_len - 1] = 0xFE;
    live.central
        .write(
            live.conn_id,
            live.db.gatt_session_id,
            rw.id,
            wnr_sentinel.clone(),
            WriteType::WithoutResponse,
        )
        .await
        .expect("write-without-response sentinel on read-write");
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, rw.id)
            .await
            .expect("read back write-without-response sentinel"),
        wnr_sentinel
    );

    // Confirm link remains completely healthy after high-speed burst.
    assert_eq!(
        live.central
            .read(live.conn_id, live.db.gatt_session_id, ro.id)
            .await
            .expect("post-burst read-only"),
        ro_meta.initial_value().unwrap()
    );

    live.central
        .unsubscribe(live.conn_id, live.db.gatt_session_id, sub.subscription)
        .await
        .expect("unsubscribe");
    live.disconnect_and_finish().await;
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_auto_connect_on_advertising_resume() {
    let mut live = LiveSession::open().await;
    let local_name = live.spec.profile.local_name().to_owned();
    let ro_meta = live
        .spec
        .profile
        .characteristic("read-only")
        .unwrap()
        .clone();

    // 1. Switch DK to non-connectable advertising so standing auto_connect remains pending.
    live.owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name: format!("{local_name}-Wait"),
            mfg_company_id: 0x0059,
            mfg_payload_hex: "0010".into(),
            connectable: false,
            tx_power_dbm: 0,
        })
        .expect("set non-connectable");
    live.owner
        .wait_for(|e| {
            matches!(
                e,
                FixtureEvent::AdvertisingUpdated {
                    connectable: false,
                    ..
                }
            )
        })
        .expect("non-connectable updated");

    // 2. Submit standing auto_connect while peer is non-connectable.
    let handoff = live
        .central
        .begin_connect_auto(live.adv.peripheral_id)
        .expect("begin_connect_auto");
    tokio::time::sleep(Duration::from_millis(600)).await;

    // 3. Restore connectable advertising; the standing auto_connect must complete automatically.
    live.owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name,
            mfg_company_id: 0x0059,
            mfg_payload_hex: "0011".into(),
            connectable: true,
            tx_power_dbm: 0,
        })
        .expect("restore connectable");
    live.owner
        .wait_for(|e| {
            matches!(
                e,
                FixtureEvent::AdvertisingUpdated {
                    connectable: true,
                    ..
                }
            )
        })
        .expect("connectable restored");

    let conn_id =
        handoff.operation.wait(15_000).await.expect(
            "standing auto_connect must complete once peer resumes connectable advertising",
        );
    let _board_conn = live.owner.wait_connected().expect("peer-connected");
    let db = live
        .central
        .discover_gatt(conn_id)
        .await
        .expect("discover GATT");
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();
    assert_eq!(
        live.central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("read-only after auto_connect"),
        ro_meta.initial_value().unwrap()
    );

    live.disconnect_and_finish(conn_id).await;
}
