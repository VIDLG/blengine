use super::*;

#[test]
fn multi_slot_retention_preserves_distinct_owners_independently() {
    let registry = Registry::new();
    let first = registry.retain_unique("first", |a, b| a == b);
    let second = registry.retain_unique("second", |a, b| a == b);
    assert_ne!(first, second);
    // Re-retaining an identical value returns the existing token without creating a duplicate slot.
    assert_eq!(registry.retain_unique("first", |a, b| a == b), first);
    // Retiring `first` leaves `second` untouched.
    assert!(matches!(registry.take(first), Taken::Retired(r) if r.value == "first"));
    assert!(matches!(registry.take(first), Taken::Stale));
    assert!(matches!(registry.take(second), Taken::Retired(r) if r.value == "second"));
    assert!(matches!(registry.take(second), Taken::NotHeld));
}

#[test]
fn retiring_without_a_retention_reports_nothing_held() {
    let registry: Registry<&str> = Registry::new();
    assert!(matches!(registry.take(1), Taken::NotHeld));
}

#[test]
fn hold_uses_owner_id_supports_concurrent_centrals_and_rejects_unknown_ids() {
    use std::sync::Arc;

    use bleng_backend_in_memory::FakeBackend;

    use crate::Central;
    use crate::retention::{INVALID_HANDLE, RETIRED, hold, retire};

    // Untrusted / unknown IDs never dereference anything and return INVALID_HANDLE.
    assert_eq!(hold(0), INVALID_HANDLE);
    assert_eq!(hold(u64::MAX - 4), INVALID_HANDLE);
    assert_eq!(hold(u64::MAX), INVALID_HANDLE);

    let first = Central::from_backend(Arc::new(FakeBackend::new()));
    let second = Central::from_backend(Arc::new(FakeBackend::new()));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(first.start()).unwrap();
    rt.block_on(second.start()).unwrap();

    let first_id = first.owner_id();
    let second_id = second.owner_id();

    let token1 = hold(first_id);
    assert!(token1 > 0);
    // Holding the exact same Central twice returns the same token.
    assert_eq!(hold(first_id), token1);
    assert!(first.is_active().unwrap());

    // Multi-root / second Central: holding `second` does NOT retire `first` and does not block.
    let token2 = rt.block_on(async { hold(second_id) });
    assert!(token2 > token1);
    assert!(first.is_active().unwrap());
    assert!(second.is_active().unwrap());

    assert_eq!(retire(token1), RETIRED);
    assert!(!first.is_active().unwrap());
    // Closed Central is unregistered immediately, even before `Arc<Central>` drops.
    assert_eq!(hold(first_id), INVALID_HANDLE);
    assert!(second.is_active().unwrap());

    assert_eq!(retire(token2), RETIRED);
    assert!(!second.is_active().unwrap());
    assert_eq!(hold(second_id), INVALID_HANDLE);

    // After dropping a Central, its former owner_id is unregistered and safely rejected.
    let transient = Central::from_backend(Arc::new(FakeBackend::new()));
    let stale_id = transient.owner_id();
    drop(transient);
    assert_eq!(hold(stale_id), INVALID_HANDLE);
}

#[test]
fn pending_adapter_observation_does_not_pin_central_across_drop() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use bleng_backend_in_memory::FakeBackend;

    use crate::Central;
    use crate::views::adapter::{ForeignAdapterObservation, ForeignStreamEndReason};

    let central = Central::from_backend(Arc::new(FakeBackend::new()));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        central.start().await.unwrap();
        let obs = central.begin_observe_adapter().unwrap();

        let started = Instant::now();
        let pull = tokio::spawn({
            let obs = Arc::clone(&obs);
            async move { obs.next_observation(60_000).await }
        });
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        // Dropping `central` without explicit shutdown must retire `Bleng` immediately,
        // proving `pull_observation` did not hold a strong `Arc<Bleng>` across `.await`.
        drop(central);

        let result = tokio::time::timeout(Duration::from_secs(2), pull)
            .await
            .expect("drop must settle pending next_observation without waiting 60s")
            .unwrap()
            .unwrap();
        assert_eq!(
            result,
            ForeignAdapterObservation::Ended {
                reason: ForeignStreamEndReason::OwnerClosed
            }
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    });
}
