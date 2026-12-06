use std::sync::Arc;
use std::time::Duration;

use bleng_backend_in_memory::FakeBackend;
use bleng_core::{
    AdapterState, ConnectionEndReason, FailureDomain, OperationFailure, PeripheralId, Platform,
    ScanOptions,
};

use super::*;
use crate::Bleng;
use crate::lanes::ScanEvent;

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("build a current-thread runtime")
        .block_on(future)
}

#[test]
fn backend_names_normalize_and_refuse_what_they_do_not_know() {
    for name in ["apple", "macos"] {
        assert_eq!(
            BackendChoice::parse(name),
            Ok(BackendChoice::Apple),
            "{name}"
        );
    }
    for name in ["fake", "in-memory", "in_memory"] {
        assert_eq!(
            BackendChoice::parse(name),
            Ok(BackendChoice::InMemory),
            "{name}"
        );
    }
    let android = BackendChoice::Android;
    assert_eq!(android.label(), "android");
    assert_eq!(BackendChoice::parse(android.label()), Ok(android));
    assert_eq!(android.feature(), "android-backend");
    let refusal = BackendChoice::parse("nope").expect_err("an unknown name is refused");
    assert!(
        refusal.contains("apple") && refusal.contains("android") && refusal.contains("fake"),
        "the refusal lists the vocabulary: {refusal}"
    );
    assert_eq!(BackendChoice::Apple.label(), "apple");
    assert_eq!(BackendChoice::Apple.feature(), "apple-backend");
}

#[cfg(not(all(target_os = "android", feature = "android-backend")))]
#[test]
fn android_provider_reports_an_unlinked_backend_and_projects_failure() {
    let error = backend(BackendChoice::Android).err().expect("not linked");
    assert!(matches!(
        error,
        ProviderError::NotLinked(BackendChoice::Android)
    ));
    let failure = OperationFailure::from(error);
    assert_eq!(failure.domain, FailureDomain::Lifecycle);
    assert_eq!(failure.code, "provider");
}

#[test]
fn fake_backend_opens_scans_and_attributes_operator_disconnect() {
    block_on(async {
        let (bleng, snapshot) = Bleng::open(Arc::new(FakeBackend::new()), Duration::from_secs(10))
            .await
            .expect("open fake backend");
        assert_eq!(bleng.capabilities().unwrap().platform, Platform::Test);
        assert_eq!(snapshot.state, AdapterState::PoweredOn);

        let handoff = bleng
            .begin_scan_lane(ScanOptions::default())
            .expect("begin scan");
        let session = handoff.operation.wait(2_000).await.expect("scan started");
        let mut saw_advertisement = false;
        for _ in 0..4 {
            if let Ok(Ok(ScanEvent::Advertisement { advertisement })) =
                tokio::time::timeout(Duration::from_secs(1), handoff.delivery.next_event()).await
            {
                assert_eq!(advertisement.local_name.as_deref(), Some("FakePeripheral"));
                saw_advertisement = true;
                break;
            }
        }
        assert!(saw_advertisement);
        bleng
            .begin_stop_scan(session)
            .unwrap()
            .wait(2_000)
            .await
            .unwrap();

        let connect = bleng
            .begin_connect_lane(PeripheralId { value: 1 }, false)
            .unwrap();
        let connection = connect.operation.wait(2_000).await.unwrap();
        bleng
            .begin_disconnect(connection)
            .unwrap()
            .wait(2_000)
            .await
            .unwrap();
        let end = connect.lane.next_end().await.unwrap();
        assert_eq!(end.reason, ConnectionEndReason::Requested);
        assert!(end.error.is_none());

        let resources = bleng.shutdown().await.unwrap();
        assert_eq!(resources.get("callbacks"), Some(&0));
    });
}
