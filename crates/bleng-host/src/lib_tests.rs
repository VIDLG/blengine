use super::*;
use blehub::{AdapterState, Platform, WriteType};
use blehub_testkit::environment::FakeBackend;
use bleng_protocol::{ConnectionEndByDto, NotificationEndReasonDto, OperationKindDto};
use std::time::Duration;

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("build a current-thread runtime")
        .block_on(future)
}

#[test]
fn fake_backend_reports_capabilities_and_scans() {
    block_on(async {
        let mut host = Host::assemble_with(std::sync::Arc::new(FakeBackend::new()), "fake")
            .await
            .expect("assemble the fake host");

        assert_eq!(host.capabilities().platform, Platform::Test);
        assert_eq!(host.adapter_snapshot().state, AdapterState::PoweredOn);

        let scan = host.begin_scan(ScanOptions::default()).expect("begin scan");
        let session = scan.wait_started(2_000).await.expect("scan started");

        let mut saw_advertisement = false;
        for _ in 0..4 {
            match tokio::time::timeout(Duration::from_secs(1), scan.next_event()).await {
                Ok(Ok(ScanEvent::Advertisement { advertisement })) => {
                    assert_eq!(advertisement.local_name.as_deref(), Some("FakePeripheral"));
                    assert_eq!(advertisement.rssi, Some(-50));
                    saw_advertisement = true;
                    break;
                }
                Ok(Ok(_)) => {}
                Ok(Err(error)) => panic!("unexpected scan delivery error: {error}"),
                Err(_) => break,
            }
        }
        assert!(saw_advertisement, "expected one fake advertisement");

        host.stop_scan(session, 2_000).await.expect("stop scan");
        host.shutdown().await.expect("shutdown");
    });
}

/// The end-to-end shape of attribution: a disconnect this host submitted is the operator's, not a
/// guess about the peer. The mark has to be in place before the platform can publish the terminal,
/// so this exercises the supervisor's `begin_disconnect` seam rather than the lane's state machine.
#[test]
fn a_disconnect_through_the_host_is_attributed_to_the_operator() {
    block_on(async {
        let mut host = Host::assemble_with(std::sync::Arc::new(FakeBackend::new()), "fake")
            .await
            .expect("assemble the fake host");
        let handoff = host.begin_connect(1).expect("begin connect");
        let connection = handoff
            .operation
            .wait(2_000)
            .await
            .expect("the fake confirms the link");

        host.disconnect(connection.value, 2_000)
            .await
            .expect("the fake disconnects");

        let end = handoff
            .lane
            .next_end()
            .await
            .expect("the lane retains the end");
        assert_eq!(
            end.by,
            ConnectionEndBy::Operator,
            "the capability asked for this end, so saying `unrequested` is a wrong fact"
        );
        assert!(
            end.error.is_none(),
            "a clean disconnect carries no platform error"
        );

        host.shutdown().await.expect("shutdown");
    });
}

/// The composition root's GATT path, not just its scan path: one owner, one link, one discovery,
/// and a write whose effect is read back through the same supervisor. The fake echoes writes, so a
/// mismatch means the host assembled the wrong session or characteristic identity — the two ids a
/// GATT attribute is only meaningful with.
#[test]
fn a_host_round_trips_a_write_through_discovery() {
    block_on(async {
        let mut host = Host::assemble_with(std::sync::Arc::new(FakeBackend::new()), "fake")
            .await
            .expect("assemble the fake host");

        let handoff = host.begin_connect(1).expect("begin connect");
        let connection = handoff
            .operation
            .wait(2_000)
            .await
            .expect("the fake confirms the link");
        let database = host
            .discover_gatt(connection.value, 2_000)
            .await
            .expect("discover the fake topology");

        let characteristic = database
            .services
            .iter()
            .flat_map(|service| service.characteristics.iter())
            .find(|item| item.properties.readable && item.properties.writable_with_response)
            .expect("the fake exposes one read/write characteristic");

        host.write_characteristic(
            connection.value,
            database.gatt_session_id.value,
            characteristic.id.value,
            b"from-host".to_vec(),
            WriteType::WithResponse,
            2_000,
        )
        .await
        .expect("the fake acknowledges the write");
        let value = host
            .read_characteristic(
                connection.value,
                database.gatt_session_id.value,
                characteristic.id.value,
                2_000,
            )
            .await
            .expect("read the value back");
        assert_eq!(
            value, b"from-host",
            "the value read back is the one written through this owner's session"
        );

        host.disconnect(connection.value, 2_000)
            .await
            .expect("disconnect");
        host.shutdown().await.expect("shutdown");
    });
}

/// The subscription half of the same composition root: the enable's terminal carries the typed
/// subscription, and the delivery lane then hands out the peer's value. Reading them in this order
/// is what proves the host wired the *enable* result to the *same* lane the caller polls, instead
/// of two independently plausible facts.
#[test]
fn a_host_subscribes_and_pulls_the_peers_value() {
    block_on(async {
        let mut host = Host::assemble_with(std::sync::Arc::new(FakeBackend::new()), "fake")
            .await
            .expect("assemble the fake host");

        let handoff = host.begin_connect(1).expect("begin connect");
        let connection = handoff
            .operation
            .wait(2_000)
            .await
            .expect("the fake confirms the link");
        let database = host
            .discover_gatt(connection.value, 2_000)
            .await
            .expect("discover the fake topology");
        let characteristic = database
            .services
            .iter()
            .flat_map(|service| service.characteristics.iter())
            .find(|item| item.properties.notifiable)
            .expect("the fake exposes one notifiable characteristic");

        let subscriptions = host
            .begin_notifications(
                connection.value,
                database.gatt_session_id.value,
                characteristic.id.value,
                NotificationModeRequest::RequireNotification,
            )
            .expect("submit the enable");
        let subscription = subscriptions
            .operation
            .wait(2_000)
            .await
            .expect("the fake accepts the subscription");
        let event =
            tokio::time::timeout(Duration::from_secs(1), subscriptions.delivery.next_event())
                .await
                .expect("the fake pushes a value on enable")
                .expect("the lane is still owned");
        assert_eq!(
            event,
            NotificationEvent::Value {
                value: b"notify".to_vec()
            },
            "the value must come from the peer, not from the enable receipt"
        );

        host.disable_notifications(
            connection.value,
            database.gatt_session_id.value,
            subscription.subscription.value,
            2_000,
        )
        .await
        .expect("disable");
        host.disconnect(connection.value, 2_000)
            .await
            .expect("disconnect");
        host.shutdown().await.expect("shutdown");
    });
}

/// The mobile seam: a host assembled around a backend the caller already built. On iOS/Android the
/// platform creates the BLE stack in the app's own process, so the app hands the backend over
/// instead of naming a `BackendChoice`. Everything after that is the same supervisor path.
#[test]
fn a_caller_built_backend_assembles_the_same_owner() {
    block_on(async {
        let backend: std::sync::Arc<dyn BleBackend> = std::sync::Arc::new(FakeBackend::new());
        let mut host = Host::assemble_with(backend, "fake")
            .await
            .expect("assemble around a caller-built backend");

        assert_eq!(host.capabilities().platform, Platform::Test);
        assert_eq!(host.adapter_snapshot().state, AdapterState::PoweredOn);
        // The recovery identity carries the caller's backend label, not a hard-coded one.
        assert_eq!(
            host.context()
                .owner_backend_identity()
                .backend_id()
                .as_str(),
            "fake"
        );

        let scan = host.begin_scan(ScanOptions::default()).expect("begin scan");
        let session = scan.wait_started(2_000).await.expect("scan started");
        host.stop_scan(session, 2_000).await.expect("stop scan");
        host.shutdown().await.expect("shutdown");
    });
}

/// The operation slot is a *recording*, not a promise: what it reports must stop as soon as the
/// wait that filled it is over — including when that wait is dropped instead of finishing, which is
/// a client that disconnects mid-operation.
/// The supervisor's two wire facts are mapped in one place, so the daemon's frames and the Tauri
/// adapter's events cannot disagree about the words a user reads. The wire enum's own spelling is
/// pinned by `bleng-protocol`'s vocabulary test; this pins the supervisor side of the mapping.
#[test]
fn the_supervisor_vocabularies_map_to_the_wire_vocabulary() {
    for (by, expected) in [
        (ConnectionEndBy::Operator, ConnectionEndByDto::Operator),
        (
            ConnectionEndBy::Unrequested,
            ConnectionEndByDto::Unrequested,
        ),
        (ConnectionEndBy::Owner, ConnectionEndByDto::Owner),
    ] {
        assert_eq!(connection_end_by(by), expected);
    }
    for (reason, expected) in [
        (
            NotificationEndReason::Disabled,
            NotificationEndReasonDto::Disabled,
        ),
        (
            NotificationEndReason::ConnectionClosed,
            NotificationEndReasonDto::ConnectionClosed,
        ),
        (
            NotificationEndReason::OwnerClosed,
            NotificationEndReasonDto::OwnerClosed,
        ),
    ] {
        assert_eq!(notification_end_reason(reason), expected);
    }
}

#[test]
fn a_dropped_recording_leaves_the_slot_empty() {
    block_on(async {
        let mut host = Host::assemble_with(std::sync::Arc::new(FakeBackend::new()), "fake")
            .await
            .expect("assemble the fake host");
        let slot = host.operation_slot();
        let scan = host.begin_scan(ScanOptions::default()).expect("begin scan");

        {
            let _recorded = slot.record(OperationKindDto::ScanStart, scan.operation());
            assert_eq!(slot.kind(), Some(OperationKindDto::ScanStart));
        }
        assert_eq!(
            slot.kind(),
            None,
            "the guard, not a separate call, ends the recording"
        );

        host.shutdown().await.expect("shutdown");
    });
}

/// Two recordings can overlap when a caller drops an older guard late; only the current one may be
/// released, or `cancel` would be pointed at an operation that is already gone.
#[test]
fn a_stale_guard_does_not_release_a_newer_recording() {
    block_on(async {
        let mut host = Host::assemble_with(std::sync::Arc::new(FakeBackend::new()), "fake")
            .await
            .expect("assemble the fake host");
        let slot = host.operation_slot();
        let scan = host.begin_scan(ScanOptions::default()).expect("begin scan");

        let older = slot.record(OperationKindDto::ScanStart, scan.operation());
        let newer = slot.record(OperationKindDto::ScanStart, scan.operation());
        assert!(slot.current().is_some());
        drop(older);
        assert!(
            slot.current().is_some(),
            "dropping an older guard leaves the newer recording in place"
        );
        drop(newer);
        assert_eq!(slot.kind(), None, "the current recording still ends");

        host.shutdown().await.expect("shutdown");
    });
}

/// A host error is projected by one table, so an adapter never re-classifies it. The codes below
/// are the ones the React Native bridge reports for the same refusals.
#[test]
fn host_errors_project_onto_the_shared_failure_table() {
    let terminal = OperationFailure::from(HostError::Bleng(bleng::BlengError::Timeout));
    assert_eq!(terminal.domain, FailureDomain::Operation);
    assert_eq!(terminal.code, "bleng.timeout");

    let busy = OperationFailure::from(HostError::Submission(
        bleng_supervisor::ScanSubmissionError::DeliveryBusy,
    ));
    assert_eq!(busy.domain, FailureDomain::Delivery);
    assert_eq!(busy.code, "delivery.busy");

    let retired = OperationFailure::from(HostError::Adapter(
        bleng_supervisor::AdapterSubmissionError::OwnerRetired,
    ));
    assert_eq!(retired.domain, FailureDomain::Lifecycle);
    assert_eq!(retired.code, "adapter.owner_retired");
}
