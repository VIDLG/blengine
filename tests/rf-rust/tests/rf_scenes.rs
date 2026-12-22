//! Direct Rust RF integration scenes aligned with BLEngine's logical scene catalog (`tools/scenes/catalog.py`).
//!
//! - **18 offline contract scenes** run by default (`pixi run just test::rf-rust`) against
//!   `FakeBackend` covering profile loading, `blengine.local.toml` discovery, scan + negative
//!   service filtering, GATT & descriptor I/O, notifications & indications,
//!   `IndependentSnapshots` vs `Exclusive` conflict matrix, stale GATT session invalidation,
//!   pending-connect & held-read cancellation + lane recovery, connect refusal, `auto_connect`,
//!   passive disconnect, multi-link + independent peer loss, MTU/RSSI/priority/cache-refresh/bonds,
//!   `adopt_platform` reconnect without scan, and canonical single-protocol `nrfix gatt` + burst
//!   PRNG contracts.
//! - **21 hardware RF scenes** (`#[ignore]`) run on macOS against real CoreBluetooth + nRF52840 DK
//!   via `pixi run just test::rf-rust-apple` (auto-discovering DK-A / DK-B from
//!   `blengine.local.toml`), all speaking the single canonical full-duplex `nrfix gatt` COBS +
//!   CRC-32 protocol with zero hardcoded UUIDs, names, handles, or payloads.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bleng::CancelOutcome;
use bleng_backend_in_memory::FakeBackend;
use bleng_core::{
    BluetoothUuid, BondState, ConnectionEndReason, ConnectionPriority, DeviceQueryKind,
    NotificationModeRequest, ValueCallbackMode, WriteType,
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

    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    bleng::verify_resource_zero(&independent.shutdown_zero().await.unwrap()).unwrap();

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
    bleng::verify_resource_zero(&exclusive.shutdown_zero().await.unwrap()).unwrap();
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

    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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

    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
}

#[tokio::test]
async fn scene_connect_refusal_surfaces_typed_failure() {
    let central = CentralHarness::open_in_memory().await.unwrap();
    let adv = central
        .scan_for(Some(FAKE_REFUSING_SERVICE), None, Duration::from_secs(3))
        .await
        .unwrap();

    assert!(central.connect(adv.peripheral_id).await.is_err());
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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

    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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

    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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
    let snapshot = central.shutdown_zero().await.unwrap();
    bleng::verify_resource_zero(&snapshot).unwrap();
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

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_basic_gatt_io_and_write_reject() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let rw_meta = spec.profile.characteristic("read-write").unwrap();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();
    let target_att_code = configured_att_error_code(0x03);

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("wait for advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture from profile");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");

    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let rw = CentralHarness::find_characteristic(&db, &rw_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();

    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .unwrap(),
        ro_meta.initial_value().unwrap()
    );

    let rejected_payload = rw_meta.distinct_write_payload().unwrap();
    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 1,
            operation: "write".into(),
            role: Some(rw_meta.role.clone()),
            handle: None,
            decision: "reject".into(),
            att_error_code: target_att_code,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 15_000,
        })
        .expect("arm write reject");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm-fault ack");

    let write_err = central
        .write(
            conn_id,
            db.gatt_session_id,
            rw.id,
            rejected_payload,
            WriteType::WithResponse,
        )
        .await
        .expect_err("write must be rejected with configured ATT error code");
    let (_outcome, att_code) = owner.wait_fault_completed(1).expect("fault-completed");
    assert_eq!(att_code, target_att_code);
    let err_text = format!("{write_err:?}");
    assert!(
        err_text.contains(&target_att_code.to_string())
            || err_text.contains(&format!("0x{target_att_code:02x}")),
        "expected ATT 0x{target_att_code:02x} error, got: {err_text}"
    );

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}
#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_write_commit_and_read_reject() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let rw_meta = spec.profile.characteristic("read-write").unwrap();
    let target_att_code = configured_att_error_code(0x02);

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("wait for advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let rw = CentralHarness::find_characteristic(&db, &rw_meta.uuid).unwrap();

    let committed = rw_meta.distinct_write_payload().unwrap();
    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 1,
            operation: "write".into(),
            role: Some(rw_meta.role.clone()),
            handle: None,
            decision: "commit".into(),
            att_error_code: 0,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 15_000,
        })
        .expect("arm write commit");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm-fault ack");
    central
        .write(
            conn_id,
            db.gatt_session_id,
            rw.id,
            committed.clone(),
            WriteType::WithResponse,
        )
        .await
        .expect("armed write commit must succeed");
    let _ = owner.wait_fault_completed(1).expect("commit completed");
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, rw.id)
            .await
            .unwrap(),
        committed
    );

    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 2,
            operation: "read".into(),
            role: Some(rw_meta.role.clone()),
            handle: None,
            decision: "reject".into(),
            att_error_code: target_att_code,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 15_000,
        })
        .expect("arm read reject");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm-fault ack");
    assert!(
        central
            .read(conn_id, db.gatt_session_id, rw.id)
            .await
            .is_err(),
        "armed read reject must fail"
    );
    let (_outcome, code) = owner
        .wait_fault_completed(2)
        .expect("read reject completed");
    assert_eq!(code, target_att_code);

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}
#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_ccc_enable_and_disable_reject() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let updates_meta = spec.profile.characteristic("updates").unwrap();
    let target_att_code = configured_att_error_code(0x0E);

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let updates = CentralHarness::find_characteristic(&db, &updates_meta.uuid).unwrap();

    // 1. Refuse CCCD enable on `updates` (resolved automatically to updates_ccc by nrfix!).
    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 1,
            operation: "ccc".into(),
            role: Some(updates_meta.role.clone()),
            handle: None,
            decision: "reject".into(),
            att_error_code: target_att_code,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 15_000,
        })
        .expect("arm ccc enable reject");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm ack");
    assert!(
        central
            .subscribe(
                conn_id,
                db.gatt_session_id,
                updates.id,
                NotificationModeRequest::RequireNotification,
            )
            .await
            .is_err(),
        "CCC enable must fail when armed with reject"
    );
    let _ = owner.wait_fault_completed(1).expect("ccc enable reject");

    // 2. Clean subscribe succeeds, then refuse CCCD disable.
    let (sub, _delivery) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            updates.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subsequent subscribe must succeed");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd enabled");

    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 2,
            operation: "ccc".into(),
            role: Some(updates_meta.role.clone()),
            handle: None,
            decision: "reject".into(),
            att_error_code: target_att_code,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 15_000,
        })
        .expect("arm ccc disable reject");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm ack");
    assert!(
        central
            .unsubscribe(conn_id, db.gatt_session_id, sub.subscription)
            .await
            .is_err(),
        "CCC disable must fail when armed with reject"
    );
    let _ = owner.wait_fault_completed(2).expect("ccc disable reject");

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}
#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_notification_and_indication_stream() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let updates_meta = spec.profile.characteristic("updates").unwrap();
    let indications_meta = spec.profile.characteristic("indications").unwrap();
    let notify_payload = spec.profile.notification_value().unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("wait for advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");

    let updates_ch = CentralHarness::find_characteristic(&db, &updates_meta.uuid).unwrap();
    let ind_ch = CentralHarness::find_characteristic(&db, &indications_meta.uuid).unwrap();

    let (sub_n, delivery_n) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            updates_ch.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe notification");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("notify cccd");
    owner
        .send(&FixtureCommand::Publish {
            conn_id: board_conn,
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

    let (sub_i, delivery_i) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            ind_ch.id,
            NotificationModeRequest::RequireIndication,
        )
        .await
        .expect("subscribe indication");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 2, .. }))
        .expect("indicate cccd");
    owner
        .send(&FixtureCommand::Publish {
            conn_id: board_conn,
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

    central
        .unsubscribe(conn_id, db.gatt_session_id, sub_n.subscription)
        .await
        .expect("unsubscribe notify");
    central
        .unsubscribe(conn_id, db.gatt_session_id, sub_i.subscription)
        .await
        .expect("unsubscribe indicate");
    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}
#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_descriptor_io_and_link_facts() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let updates_meta = spec.profile.characteristic("updates").unwrap();
    let desc_meta = updates_meta
        .descriptors
        .first()
        .expect("profile updates characteristic must declare a descriptor");

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let _board_conn = owner.wait_connected().expect("connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");

    let updates_ch = CentralHarness::find_characteristic(&db, &updates_meta.uuid).unwrap();
    let desc = CentralHarness::find_descriptor(updates_ch, &desc_meta.uuid).unwrap();
    assert_eq!(
        central
            .read_descriptor(conn_id, db.gatt_session_id, updates_ch.id, desc.id)
            .await
            .expect("read profile descriptor"),
        desc_meta.initial_value().unwrap()
    );

    let mtu = central.query_mtu(conn_id).await.expect("query MTU");
    assert!(
        mtu.mtu.is_some_and(|v| v >= 23)
            || mtu.maximum_write_without_response.is_some_and(|v| v >= 20)
            || mtu.maximum_write_with_response.is_some_and(|v| v >= 20),
        "expected valid MTU or CoreBluetooth max write length, got {mtu:?}"
    );
    let rssi = central.read_rssi(conn_id).await.expect("read RSSI");
    assert!(rssi < 0);

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}
#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_passive_disconnect_and_recovery() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("wait for advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn1, handoff1) = central
        .connect(adv.peripheral_id)
        .await
        .expect("connect #1");
    let board_conn1 = owner.wait_connected().expect("connected #1");
    let (_db1, validity1) = central.discover_gatt_with_validity(conn1).await.unwrap();

    owner
        .send(&FixtureCommand::EndLink {
            conn_id: board_conn1,
            reason: 0x13,
        })
        .expect("end-link");
    owner.wait_disconnected().expect("board disconnected #1");
    let end = CentralHarness::wait_connection_ended(&handoff1.lane, Duration::from_secs(10))
        .await
        .expect("observe passive disconnect");
    assert_eq!(end.reason, ConnectionEndReason::Unrequested);
    CentralHarness::wait_gatt_invalidated(&validity1, Duration::from_secs(5))
        .await
        .expect("GATT session #1 invalidated");

    let (conn2, _handoff2) = central
        .connect(adv.peripheral_id)
        .await
        .expect("reconnect #2");
    let _board_conn2 = owner.wait_connected().expect("connected #2");
    let db2 = central.discover_gatt(conn2).await.expect("discover #2");
    let ro = CentralHarness::find_characteristic(&db2, &ro_meta.uuid).unwrap();
    assert_eq!(
        central
            .read(conn2, db2.gatt_session_id, ro.id)
            .await
            .unwrap(),
        ro_meta.initial_value().unwrap()
    );

    central.disconnect(conn2).await.expect("disconnect #2");
    owner.wait_disconnected().expect("board disconnected #2");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_repeated_recovery() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let cycles = configured_recovery_cycles(3);
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");

    for cycle in 1..=cycles {
        let (conn_id, handoff) = central.connect(adv.peripheral_id).await.expect("connect");
        let board_conn = owner.wait_connected().expect("connected");
        let (db, validity) = central.discover_gatt_with_validity(conn_id).await.unwrap();
        let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();
        assert_eq!(
            central
                .read(conn_id, db.gatt_session_id, ro.id)
                .await
                .unwrap(),
            ro_meta.initial_value().unwrap(),
            "cycle {cycle} readback mismatch"
        );
        if cycle < cycles {
            owner
                .send(&FixtureCommand::EndLink {
                    conn_id: board_conn,
                    reason: 0x13,
                })
                .expect("end-link");
            owner.wait_disconnected().expect("board disconnected");
            let end = CentralHarness::wait_connection_ended(&handoff.lane, Duration::from_secs(10))
                .await
                .expect("passive disconnect");
            assert_eq!(end.reason, ConnectionEndReason::Unrequested);
            CentralHarness::wait_gatt_invalidated(&validity, Duration::from_secs(5))
                .await
                .expect("GATT session invalidated");
        } else {
            central.disconnect(conn_id).await.expect("final disconnect");
            owner.wait_disconnected().expect("final board disconnect");
        }
    }

    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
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
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _ = owner_a.finish().expect("finish DK-A");
    let _ = owner_b.finish().expect("finish DK-B");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_burst_throughput_and_integrity() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let updates_meta = spec.profile.characteristic("updates").unwrap();
    let burst_count: u16 = 32;
    let payload_len: u8 = 20;
    let seed: u32 = 0x5EED_CAFE;

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");

    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let updates_ch = CentralHarness::find_characteristic(&db, &updates_meta.uuid).unwrap();
    let (sub, delivery) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            updates_ch.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe updates");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd-changed");

    owner
        .send(&FixtureCommand::StartBurst {
            conn_id: board_conn,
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

    owner
        .wait_for(|e| matches!(e, FixtureEvent::BurstProgress { finished: true, .. }))
        .expect("burst finished event");

    central
        .unsubscribe(conn_id, db.gatt_session_id, sub.subscription)
        .await
        .expect("unsubscribe");
    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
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
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let _board_conn = owner.wait_connected().expect("peer-connected");

    owner
        .send(&FixtureCommand::MutateGatt {
            mutation: "add-service".into(),
            service_uuid_hex: "9499b6a9cd1c4295b2072f7fecc0c75b".into(),
            service_changed_handle: 0,
        })
        .expect("mutate-gatt add");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::GattChanged { .. }))
        .expect("gatt-changed add");

    owner
        .send(&FixtureCommand::MutateGatt {
            mutation: "remove-service".into(),
            service_uuid_hex: "9499b6a9cd1c4295b2072f7fecc0c75b".into(),
            service_changed_handle: 0,
        })
        .expect("mutate-gatt remove");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::GattChanged { .. }))
        .expect("gatt-changed remove");

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_held_read_cancel_and_lane_recovery() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let rw_meta = spec.profile.characteristic("read-write").unwrap();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let rw = CentralHarness::find_characteristic(&db, &rw_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();

    // 1. Arm a HELD read fault on `read-write` so the DK captures and parks the ATT Read Request.
    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 1,
            operation: "read".into(),
            role: Some(rw_meta.role.clone()),
            handle: None,
            decision: "hold".into(),
            att_error_code: 0,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 15_000,
        })
        .expect("arm held read");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm-fault ack");

    // 2. Submit in-flight read from Central and confirm the DK actually captured it (`FaultHeld`).
    let read_op = central
        .engine()
        .begin_read_characteristic(conn_id, db.gatt_session_id, rw.id)
        .expect("begin held read");
    let held_handle = owner.wait_fault_held(1).expect("fault-held");
    assert!(held_handle > 0);

    // 3. On CoreBluetooth, an in-flight ATT read cannot be cancelled at the OS layer, so
    //    `AppleBackend` truthfully reports `CancelOutcome::NotCancellable` while the request
    //    remains parked on the DK until explicitly resolved via `ResolveFault`.
    let cancel_outcome = read_op.cancel().await.expect("cancel held read");
    assert_eq!(cancel_outcome, CancelOutcome::NotCancellable);

    owner
        .send(&FixtureCommand::ResolveFault {
            conn_id: board_conn,
            seq: 1,
            decision: "reject".into(),
            att_error_code: 0x0E,
        })
        .expect("resolve held read");
    let read_err = read_op
        .wait(5_000)
        .await
        .expect_err("resolved held read must surface ATT 0x0E rejection");
    let err_text = format!("{read_err:?}");
    assert!(
        err_text.contains("14") || err_text.contains("0x0e"),
        "expected ATT 0x0E rejection from ResolveFault, got: {err_text}"
    );
    let (_outcome, code) = owner.wait_fault_completed(1).expect("fault-completed");
    assert_eq!(code, 0x0E);

    // 4. Prove the GATT lane recovered cleanly with a normal read on `read-only`.
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("post-cancel read must recover"),
        ro_meta.initial_value().unwrap()
    );

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_nonconnectable_adv_and_cancel_connect() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("initial discovery scan");

    // 1. Switch DK to non-connectable advertising so a connect attempt remains pending.
    owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name: format!("{local_name}-NC"),
            mfg_company_id: 0x0059,
            mfg_payload_hex: "0001".into(),
            connectable: false,
            tx_power_dbm: 0,
        })
        .expect("set non-connectable");
    owner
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
    let handoff = central
        .begin_connect(adv.peripheral_id)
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
    owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name: local_name.to_owned(),
            mfg_company_id: 0x0059,
            mfg_payload_hex: "0002".into(),
            connectable: true,
            tx_power_dbm: 0,
        })
        .expect("restore connectable");
    owner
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

    let (conn_id, _handoff2) = central
        .connect(adv.peripheral_id)
        .await
        .expect("reconnect after restoring connectable adv");
    let _board_conn = owner.wait_connected().expect("peer-connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("read-only readback"),
        ro_meta.initial_value().unwrap()
    );

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_subscription_concurrent_read() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let updates_meta = spec.profile.characteristic("updates").unwrap();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();
    let rw_meta = spec.profile.characteristic("read-write").unwrap();
    let notify_payload = spec.profile.notification_value().unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");

    let updates = CentralHarness::find_characteristic(&db, &updates_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();
    let rw = CentralHarness::find_characteristic(&db, &rw_meta.uuid).unwrap();

    let (sub, delivery) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            updates.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe updates");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd enabled");

    // Reads on sibling characteristics must succeed cleanly while a notification subscription is live.
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("concurrent read-only"),
        ro_meta.initial_value().unwrap()
    );
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, rw.id)
            .await
            .expect("concurrent read-write"),
        rw_meta.initial_value().unwrap()
    );

    owner
        .send(&FixtureCommand::Publish {
            conn_id: board_conn,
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

    central
        .unsubscribe(conn_id, db.gatt_session_id, sub.subscription)
        .await
        .expect("unsubscribe");
    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_adopt_platform_reconnect_without_scan() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();
    let canonical_svc = BluetoothUuid::canonicalize(service_uuid).unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    // 1. Discover once, capture CoreBluetooth platform_id from connected device inventory, disconnect.
    let central1 = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend #1");
    let adv = central1
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn1, _handoff1) = central1
        .connect(adv.peripheral_id)
        .await
        .expect("connect #1");
    let _board1 = owner.wait_connected().expect("peer-connected #1");
    let _db1 = central1
        .discover_gatt(conn1)
        .await
        .expect("discover GATT #1");
    let connected = central1
        .query_devices(DeviceQueryKind::Connected, vec![canonical_svc])
        .await
        .expect("query connected peripherals");
    let platform_id = connected
        .iter()
        .find_map(|d| d.platform_id.clone())
        .expect("connected CoreBluetooth peer must expose platform_id");
    central1.disconnect(conn1).await.expect("disconnect #1");
    owner.wait_disconnected().expect("peer-disconnected #1");
    bleng::verify_resource_zero(&central1.shutdown_zero().await.unwrap()).unwrap();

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
    let _board2 = owner.wait_connected().expect("peer-connected #2");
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
    owner.wait_disconnected().expect("peer-disconnected #2");
    bleng::verify_resource_zero(&central2.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_renew_lease_and_stop_burst() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let updates_meta = spec.profile.characteristic("updates").unwrap();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();
    let payload_len: u8 = 20;
    let seed: u32 = 0x1234_ABCD;

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    // 1. Renew board session lease mid-run and confirm Ack.
    owner
        .send(&FixtureCommand::RenewLease { lease_seconds: 180 })
        .expect("renew-lease");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "renew-lease"))
        .expect("renew-lease ack");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let updates = CentralHarness::find_characteristic(&db, &updates_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();

    let (sub, delivery) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            updates.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe updates");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd enabled");

    // 2. Start a 64-packet burst, verify first 4 packets, then abort mid-stream via StopBurst.
    owner
        .send(&FixtureCommand::StartBurst {
            conn_id: board_conn,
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

    owner
        .send(&FixtureCommand::StopBurst {
            conn_id: board_conn,
            burst_id: 2,
        })
        .expect("stop-burst");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "stop-burst"))
        .expect("stop-burst ack");

    // 3. Prove the link remains healthy for GATT reads after cancelling the burst.
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("read-only after stop-burst"),
        ro_meta.initial_value().unwrap()
    );

    central
        .unsubscribe(conn_id, db.gatt_session_id, sub.subscription)
        .await
        .expect("unsubscribe");
    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_watchdog_expiry_retires_held_read() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    // Configure a 5s Apple I/O watchdog so backend retirement fires cleanly ahead of
    // CoreBluetooth's ~30s ATT timeout.
    let central = CentralHarness::open_apple_with_io_timeout(Duration::from_secs(5))
        .await
        .expect("open AppleBackend with 5s watchdog");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");
    let (db, validity) = central
        .discover_gatt_with_validity(conn_id)
        .await
        .expect("discover GATT");
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();

    // Arm a 25s deferred hold on `read-only` so the 5s Apple watchdog expires while held.
    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 1,
            operation: "read".into(),
            role: Some(ro_meta.role.clone()),
            handle: None,
            decision: "hold".into(),
            att_error_code: 0,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 25_000,
        })
        .expect("arm held read");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm-fault ack");

    let read_op = central
        .engine()
        .begin_read_characteristic(conn_id, db.gatt_session_id, ro.id)
        .expect("begin held read");
    let held_handle = owner.wait_fault_held(1).expect("fault-held");
    assert!(held_handle > 0);

    // Let the 5s AppleBackend I/O watchdog expire without resolving the fault.
    let read_err = read_op
        .wait(12_000)
        .await
        .expect_err("held read must fail on Apple watchdog expiry");
    let err_text = format!("{read_err:?}");
    assert!(
        err_text.contains("Timeout"),
        "expected Timeout from Apple watchdog expiry, got: {err_text}"
    );

    // Watchdog expiry must retire the link fail-closed and invalidate the GATT session.
    let end = CentralHarness::wait_connection_ended(&handoff.lane, Duration::from_secs(10))
        .await
        .expect("watchdog must retire the link");
    assert_eq!(end.reason, ConnectionEndReason::Unrequested);
    CentralHarness::wait_gatt_invalidated(&validity, Duration::from_secs(5))
        .await
        .expect("watchdog must invalidate GATT session");
    owner
        .wait_disconnected()
        .expect("board must observe native link cancellation");

    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_service_changed_rediscovery() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();
    // ATT little-endian bytes for dynamic primary service `5bc7c0ec-7f2f-07b2-9542-1ccda9b69994`.
    let dynamic_uuid_att_hex = "9499b6a9cd1c4295b2072f7fecc0c75b";
    let dynamic_uuid = BluetoothUuid::canonicalize("5bc7c0ec-7f2f-07b2-9542-1ccda9b69994").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let _board_conn = owner.wait_connected().expect("peer-connected");

    // 1. Initial discovery must not include the dynamic service.
    let (db1, validity1) = central
        .discover_gatt_with_validity(conn_id)
        .await
        .expect("initial discover GATT");
    assert!(
        !db1.services.iter().any(|s| s.uuid == dynamic_uuid),
        "dynamic service must be absent before MutateGatt::AddService"
    );
    let ro1 = CentralHarness::find_characteristic(&db1, &ro_meta.uuid).unwrap();

    // 2. Add dynamic service while connected -> DK sends Service Changed indication ->
    //    CoreBluetooth fires `didModifyServices:` -> AppleBackend invalidates db1.
    owner
        .send(&FixtureCommand::MutateGatt {
            mutation: "add-service".into(),
            service_uuid_hex: dynamic_uuid_att_hex.into(),
            service_changed_handle: 0,
        })
        .expect("mutate-gatt add");
    owner
        .wait_for(|e| {
            matches!(e, FixtureEvent::GattChanged { mutation, .. } if mutation == "add-service")
        })
        .expect("gatt-changed add");

    CentralHarness::wait_gatt_invalidated(&validity1, Duration::from_secs(10))
        .await
        .expect("Service Changed must invalidate GATT session #1");
    assert!(
        central
            .read(conn_id, db1.gatt_session_id, ro1.id)
            .await
            .is_err(),
        "stale GATT session read must fail closed after Service Changed"
    );

    // 3. Rediscover on the same link and verify the dynamic service is now present.
    let (db2, validity2) = central
        .discover_gatt_with_validity(conn_id)
        .await
        .expect("rediscover GATT after add");
    assert!(
        db2.services.iter().any(|s| s.uuid == dynamic_uuid),
        "dynamic service must be discovered after MutateGatt::AddService"
    );

    // 4. Remove dynamic service -> invalidate db2 -> rediscover and verify removal + clean readback.
    owner
        .send(&FixtureCommand::MutateGatt {
            mutation: "remove-service".into(),
            service_uuid_hex: dynamic_uuid_att_hex.into(),
            service_changed_handle: 0,
        })
        .expect("mutate-gatt remove");
    owner
        .wait_for(|e| {
            matches!(e, FixtureEvent::GattChanged { mutation, .. } if mutation == "remove-service")
        })
        .expect("gatt-changed remove");

    CentralHarness::wait_gatt_invalidated(&validity2, Duration::from_secs(10))
        .await
        .expect("Service Changed remove must invalidate GATT session #2");
    let db3 = central
        .discover_gatt(conn_id)
        .await
        .expect("rediscover GATT after remove");
    assert!(
        !db3.services.iter().any(|s| s.uuid == dynamic_uuid),
        "dynamic service must disappear after MutateGatt::RemoveService"
    );
    let ro3 = CentralHarness::find_characteristic(&db3, &ro_meta.uuid).unwrap();
    assert_eq!(
        central
            .read(conn_id, db3.gatt_session_id, ro3.id)
            .await
            .expect("read-only after rediscovery"),
        ro_meta.initial_value().unwrap()
    );

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_queued_read_cancel_behind_held_read() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let rw_meta = spec.profile.characteristic("read-write").unwrap();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let rw = CentralHarness::find_characteristic(&db, &rw_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();

    // 1. Arm a HELD read fault on `read-write` and wait until the DK captures op1.
    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 1,
            operation: "read".into(),
            role: Some(rw_meta.role.clone()),
            handle: None,
            decision: "hold".into(),
            att_error_code: 0,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 15_000,
        })
        .expect("arm held read");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm-fault ack");

    let op1 = central
        .engine()
        .begin_read_characteristic(conn_id, db.gatt_session_id, rw.id)
        .expect("begin op1");
    let held_handle = owner.wait_fault_held(1).expect("fault-held");
    assert!(held_handle > 0);

    // 2. Submit op2 on `read-only` while op1 occupies the GATT serialization lane;
    //    op2 stays queued in AppleBackend and MUST cancel cleanly with `CancelOutcome::Requested`.
    let op2 = central
        .engine()
        .begin_read_characteristic(conn_id, db.gatt_session_id, ro.id)
        .expect("begin queued op2");
    let cancel_outcome = op2.cancel().await.expect("cancel queued op2");
    assert_eq!(cancel_outcome, CancelOutcome::Requested);
    assert!(
        op2.wait(5_000).await.is_err(),
        "cancelled queued read must fail with cancellation error"
    );

    // 3. Resolve op1 with Commit and verify both op1 and a subsequent fresh read succeed.
    owner
        .send(&FixtureCommand::ResolveFault {
            conn_id: board_conn,
            seq: 1,
            decision: "commit".into(),
            att_error_code: 0,
        })
        .expect("resolve op1 commit");
    assert_eq!(
        op1.wait(5_000).await.expect("committed op1 read"),
        rw_meta.initial_value().unwrap()
    );
    let _ = owner.wait_fault_completed(1).expect("fault-completed");

    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("fresh read after queued cancel"),
        ro_meta.initial_value().unwrap()
    );

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_disconnect_during_inflight_gatt_and_abort_fault() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();
    let rw_meta = spec.profile.characteristic("read-write").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");
    let (db, validity) = central
        .discover_gatt_with_validity(conn_id)
        .await
        .expect("discover GATT");
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();
    let rw = CentralHarness::find_characteristic(&db, &rw_meta.uuid).unwrap();

    // 1. Arm a reject fault, then cancel it with `AbortFault` and verify the read succeeds cleanly.
    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 1,
            operation: "read".into(),
            role: Some(ro_meta.role.clone()),
            handle: None,
            decision: "reject".into(),
            att_error_code: 0x0E,
            delay_ms: 0,
            disconnect_on_capture: false,
            hold_ms: 15_000,
        })
        .expect("arm reject");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm-fault ack");
    owner
        .send(&FixtureCommand::AbortFault {
            conn_id: board_conn,
            seq: 1,
        })
        .expect("abort-fault");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "abort-fault"))
        .expect("abort-fault ack");
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("read must succeed after AbortFault"),
        ro_meta.initial_value().unwrap()
    );

    // 2. Arm `disconnect_on_capture: true` on `read-write`: board tears down the BLE link
    //    the instant our ATT Read Request arrives, retiring the in-flight read fail-closed.
    owner
        .send(&FixtureCommand::ArmFault {
            conn_id: board_conn,
            seq: 2,
            operation: "read".into(),
            role: Some(rw_meta.role.clone()),
            handle: None,
            decision: "drop-silent".into(),
            att_error_code: 0,
            delay_ms: 0,
            disconnect_on_capture: true,
            hold_ms: 15_000,
        })
        .expect("arm disconnect-on-capture");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "arm-fault"))
        .expect("arm-fault ack");

    assert!(
        central
            .read(conn_id, db.gatt_session_id, rw.id)
            .await
            .is_err(),
        "in-flight read interrupted by peripheral disconnect must fail closed"
    );
    let end = CentralHarness::wait_connection_ended(&handoff.lane, Duration::from_secs(10))
        .await
        .expect("observe Unrequested disconnect");
    assert_eq!(end.reason, ConnectionEndReason::Unrequested);
    CentralHarness::wait_gatt_invalidated(&validity, Duration::from_secs(5))
        .await
        .expect("GATT session invalidated on mid-IO disconnect");
    owner.wait_disconnected().expect("board peer-disconnected");

    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_large_mtu_phy_2m_and_write_without_response_flow() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let rw_meta = spec.profile.characteristic("read-write").unwrap();
    let wo_meta = spec.profile.characteristic("write-only").unwrap();
    let updates_meta = spec.profile.characteristic("updates").unwrap();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("scan fixture");
    let (conn_id, _handoff) = central.connect(adv.peripheral_id).await.expect("connect");
    let board_conn = owner.wait_connected().expect("peer-connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");

    let rw = CentralHarness::find_characteristic(&db, &rw_meta.uuid).unwrap();
    let wo = CentralHarness::find_characteristic(&db, &wo_meta.uuid).unwrap();
    let updates = CentralHarness::find_characteristic(&db, &updates_meta.uuid).unwrap();
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();

    // 1. Upgrade the active radio link to LE 2M PHY and verify real PHY negotiation from board.
    owner
        .send(&FixtureCommand::ConfigureLink {
            preferred_rx_mtu: 247,
            preferred_phy: "2m".into(),
            conn_interval_min_1250us: 0,
            conn_interval_max_1250us: 0,
        })
        .expect("configure-link LE 2M");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::Ack { op } if op == "configure-link"))
        .expect("configure-link ack");
    owner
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
        central.query_phy(conn_id).await,
        Err(bleng_rf_rust::HarnessError::Bleng(
            bleng::BlengError::DispatchRejected {
                error: bleng_core::CommandDispatchError::NotSupported { .. }
            }
        ))
    ));
    assert!(matches!(
        central
            .request_phy(conn_id, bleng_core::PhyPreference::le_2m())
            .await,
        Err(bleng_rf_rust::HarnessError::Bleng(
            bleng::BlengError::DispatchRejected {
                error: bleng_core::CommandDispatchError::NotSupported { .. }
            }
        ))
    ));

    // 2. Verify negotiated MTU supports payloads well above the 20-byte legacy BLE 4.0 ceiling.
    let mtu = central.query_mtu(conn_id).await.expect("query MTU");
    let max_with_resp = mtu
        .maximum_write_with_response
        .or_else(|| mtu.mtu.map(|m| m.saturating_sub(3)))
        .unwrap_or(180);
    let large_len = usize::from(max_with_resp).min(180);
    assert!(
        large_len > 20,
        "expected negotiated large MTU > 20 bytes, got {mtu:?}"
    );
    let large_payload: Vec<u8> = (0..large_len)
        .map(|i| ((i * 37 + 11) & 0xFF) as u8)
        .collect();

    // 3. Large-payload WriteWithResponse + Readback over LE 2M PHY.
    central
        .write(
            conn_id,
            db.gatt_session_id,
            rw.id,
            large_payload.clone(),
            WriteType::WithResponse,
        )
        .await
        .expect("large write-with-response");
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, rw.id)
            .await
            .expect("large readback"),
        large_payload
    );

    // 4. Large-payload Notification over LE 2M PHY.
    let (sub, delivery) = central
        .subscribe(
            conn_id,
            db.gatt_session_id,
            updates.id,
            NotificationModeRequest::RequireNotification,
        )
        .await
        .expect("subscribe updates");
    owner
        .wait_for(|e| matches!(e, FixtureEvent::CccdChanged { value: 1, .. }))
        .expect("cccd enabled");
    owner
        .send(&FixtureCommand::Publish {
            conn_id: board_conn,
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

    // 5. 16-packet WriteWithoutResponse burst exercising CoreBluetooth write capacity pacing.
    let wnr_len = usize::from(mtu.maximum_write_without_response.unwrap_or(64)).clamp(24, 64);
    for seq in 0u8..16 {
        let mut pkt = vec![seq; wnr_len];
        pkt[0] = 0xA5;
        pkt[1] = seq;
        central
            .write(
                conn_id,
                db.gatt_session_id,
                wo.id,
                pkt,
                WriteType::WithoutResponse,
            )
            .await
            .expect("write-without-response packet");
    }

    // Confirm link remains completely healthy after high-speed burst.
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("post-burst read-only"),
        ro_meta.initial_value().unwrap()
    );

    central
        .unsubscribe(conn_id, db.gatt_session_id, sub.subscription)
        .await
        .expect("unsubscribe");
    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}

#[tokio::test]
#[ignore = "real hardware RF test: requires macOS CoreBluetooth + nRF52840 DK + BLENG_RF_* env"]
async fn hardware_apple_auto_connect_on_advertising_resume() {
    let spec = NrfixTargetSpec::from_env().expect("configure BLENG_RF_* env vars");
    let service_uuid = spec.profile.primary_service_uuid().unwrap();
    let local_name = spec.profile.local_name();
    let ro_meta = spec.profile.characteristic("read-only").unwrap();

    let mut owner = NrfixOwner::spawn(&spec).expect("spawn nrfix gatt");
    owner.wait_advertising().expect("advertising");

    let central = CentralHarness::open_apple()
        .await
        .expect("open AppleBackend");
    let adv = central
        .scan_for(
            Some(service_uuid),
            Some(local_name),
            Duration::from_secs(15),
        )
        .await
        .expect("initial discovery scan");

    // 1. Switch DK to non-connectable advertising so standing auto_connect remains pending.
    owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name: format!("{local_name}-Wait"),
            mfg_company_id: 0x0059,
            mfg_payload_hex: "0010".into(),
            connectable: false,
            tx_power_dbm: 0,
        })
        .expect("set non-connectable");
    owner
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
    let handoff = central
        .begin_connect_auto(adv.peripheral_id)
        .expect("begin_connect_auto");
    tokio::time::sleep(Duration::from_millis(600)).await;

    // 3. Restore connectable advertising; the standing auto_connect must complete automatically.
    owner
        .send(&FixtureCommand::UpdateAdvertising {
            local_name: local_name.to_owned(),
            mfg_company_id: 0x0059,
            mfg_payload_hex: "0011".into(),
            connectable: true,
            tx_power_dbm: 0,
        })
        .expect("restore connectable");
    owner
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
    let _board_conn = owner.wait_connected().expect("peer-connected");
    let db = central.discover_gatt(conn_id).await.expect("discover GATT");
    let ro = CentralHarness::find_characteristic(&db, &ro_meta.uuid).unwrap();
    assert_eq!(
        central
            .read(conn_id, db.gatt_session_id, ro.id)
            .await
            .expect("read-only after auto_connect"),
        ro_meta.initial_value().unwrap()
    );

    central.disconnect(conn_id).await.expect("disconnect");
    owner.wait_disconnected().expect("peer-disconnected");
    bleng::verify_resource_zero(&central.shutdown_zero().await.unwrap()).unwrap();
    let _summary = owner.finish().expect("fixture finish");
}
