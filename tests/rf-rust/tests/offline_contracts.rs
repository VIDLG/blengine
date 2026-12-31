//! 18 offline direct Rust RF contract scenes against `FakeBackend` (`pixi run just rf::rust`).
//!
//! Covers profile loading, `blengine.local.toml` discovery, scan + negative service filtering,
//! GATT & descriptor I/O, notifications & indications, `IndependentSnapshots` vs `Exclusive`
//! conflict matrix, stale GATT session invalidation, pending-connect & held-read cancellation +
//! lane recovery, connect refusal, `auto_connect`, passive disconnect, multi-link + independent
//! peer loss, MTU/RSSI/priority/cache-refresh/bonds, `adopt_platform` reconnect without scan, and
//! canonical single-protocol `nrfix gatt` + burst PRNG contracts.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bleng::CancelOutcome;
use bleng_backend_in_memory::FakeBackend;
use bleng_core::{
    BleBackend, BondState, ConnectionEndReason, ConnectionPriority, DeviceQueryKind,
    NotificationModeRequest, ValueCallbackMode, WriteType,
};
use bleng_rf_rust::CentralHarness;
use bleng_rf_rust::fixture::{
    FixtureCommand, FixtureEvent, expected_burst_payload, parse_local_toml_device,
};
use bleng_rf_rust::profile::FixtureProfile;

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

    let filtered = central
        .scan_collect(Some("fff0"), Duration::from_millis(250))
        .await
        .unwrap();
    assert!(
        !filtered.is_empty(),
        "fff0 filter must observe matching FakePeripheral"
    );
    assert!(
        filtered
            .iter()
            .all(|adv| adv.local_name.as_deref() == Some("FakePeripheral")),
        "fff0 filter must exclude non-matching peers, saw: {filtered:?}"
    );

    let absent = central
        .scan_for(Some(ABSENT_SERVICE), None, Duration::from_millis(200))
        .await
        .expect_err("absent service UUID must time out cleanly");
    bleng_rf_rust::assert_timeout(&absent, "absent service UUID scan");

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
    let conflict_err = exclusive
        .read(conn2, db2.gatt_session_id, ch2.id)
        .await
        .expect_err("Exclusive mode must reject read during active subscription");
    bleng_rf_rust::assert_conflict_or_busy(&conflict_err, "exclusive read during subscription");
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

    let stale_err = central
        .read(conn_id, db.gatt_session_id, ch.id)
        .await
        .expect_err("read after disconnect must fail");
    bleng_rf_rust::assert_disconnected_or_invalidated(&stale_err, "read after disconnect");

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
    let cancel_err = handoff
        .operation
        .wait(3_000)
        .await
        .expect_err("cancelled connect must fail");
    bleng_rf_rust::assert_bleng_cancelled(&cancel_err, "cancelled pending connect");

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
    // The one-shot hold is consumed only by native dispatch, not by a queued
    // submission. A pre-claim cancellation would leave it armed for the recovery read.
    tokio::time::timeout(Duration::from_secs(2), async {
        while !backend
            .active_resource_counts()
            .iter()
            .any(|(key, count)| key == "pending_io" && *count == 1)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the first read never reached the held backend slot");
    let cancel = held_op.cancel().await.unwrap();
    assert_eq!(cancel, CancelOutcome::Requested);
    let cancel_err = held_op
        .wait(2_000)
        .await
        .expect_err("cancelled held read must fail");
    bleng_rf_rust::assert_bleng_cancelled(&cancel_err, "cancelled held GATT read");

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

    let refusal = central
        .connect(adv.peripheral_id)
        .await
        .err()
        .expect("refusing peer must fail connect");
    bleng_rf_rust::assert_operation_error(&refusal, "connect refusal");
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
    let unsupported = handoff
        .operation
        .wait(3_000)
        .await
        .expect_err("in-memory backend explicitly rejects auto_connect as NotSupported");
    bleng_rf_rust::assert_bleng_not_supported(&unsupported, "in-memory auto_connect");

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
