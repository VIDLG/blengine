use super::*;

fn retain_unique<T>(registry: &Registry<T>, value: T, same: impl Fn(&T, &T) -> bool) -> i64 {
    registry
        .retain_unique_if(value, same, |_| true)
        .expect("unconditional retain_unique always allows")
}

#[test]
fn multi_slot_retention_preserves_distinct_owners_independently() {
    let registry = Registry::new();
    let first = retain_unique(&registry, "first", |a, b| a == b);
    let second = retain_unique(&registry, "second", |a, b| a == b);
    assert_ne!(first, second);
    // Re-retaining an identical value returns the existing token without creating a duplicate slot.
    assert_eq!(retain_unique(&registry, "first", |a, b| a == b), first);
    // Retiring `first` leaves `second` untouched.
    assert!(matches!(registry.take(first), Taken::Retired(v) if v == "first"));
    assert!(matches!(registry.take(first), Taken::Stale));
    assert!(matches!(registry.take(second), Taken::Retired(v) if v == "second"));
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

#[test]
fn retire_by_owner_id_and_c_abi_finalizer_retire_live_owners_idempotently() {
    use std::ffi::c_void;
    use std::sync::Arc;

    use bleng_backend_in_memory::FakeBackend;

    use crate::Central;
    use crate::retention::abi::bleng_central_finalize_owner;
    use crate::retention::{INVALID_HANDLE, RETIRED, hold, retire, retire_by_owner_id};

    // Unknown and zero owner IDs are safe no-ops.
    assert_eq!(retire_by_owner_id(0), NOT_HELD);
    assert_eq!(retire_by_owner_id(u64::MAX - 9), NOT_HELD);
    bleng_central_finalize_owner(std::ptr::null_mut());

    // Direct `retire_by_owner_id` on an unstarted (`Created`) owner closes and unregisters it.
    let unstarted = Central::from_backend(Arc::new(FakeBackend::new()));
    let unstarted_id = unstarted.owner_id();
    assert_eq!(retire_by_owner_id(unstarted_id), RETIRED);
    assert_eq!(retire_by_owner_id(unstarted_id), NOT_HELD);
    assert_eq!(hold(unstarted_id), INVALID_HANDLE);

    // Interplay with `hold`: `retire_by_owner_id` retires the owner while leaving the held token
    // resolvable by a concurrent `retire(token)` call (idempotent `RETIRED`).
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let held = Central::from_backend(Arc::new(FakeBackend::new()));
    rt.block_on(held.start()).unwrap();
    let held_id = held.owner_id();
    let token = hold(held_id);
    assert!(token > 0);
    assert_eq!(retire_by_owner_id(held_id), RETIRED);
    assert!(!held.is_active().unwrap());
    assert_eq!(retire(token), RETIRED);
    assert_eq!(retire(token), NOT_HELD);

    // `bleng_central_finalize_owner` C-ABI callback retires a running owner cleanly.
    let finalized = Central::from_backend(Arc::new(FakeBackend::new()));
    rt.block_on(finalized.start()).unwrap();
    let finalized_id = finalized.owner_id();
    bleng_central_finalize_owner(finalized_id as usize as *mut c_void);
    assert!(!finalized.is_active().unwrap());
    assert_eq!(hold(finalized_id), INVALID_HANDLE);
}

#[test]
fn retire_owned_reports_failed_on_dispose_error_and_times_out_stalled_rollback() {
    use std::sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::{Duration, Instant};

    use bleng_backend_in_memory::FakeBackend;
    use bleng_core::{
        BackendCapabilities, BackendError, BackendEventIngressHandle, BleBackend, BleCommand,
        CancelOperationRequest, CancelOutcome, CommandDispatchError,
    };

    use crate::Central;
    use crate::retention::{FAILED, TIMED_OUT, retire_owned_with_budget};

    struct FailingDisposeBackend(FakeBackend);
    impl BleBackend for FailingDisposeBackend {
        fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
            self.0.capabilities()
        }
        fn bind_event_ingress(
            &self,
            ingress: Arc<BackendEventIngressHandle>,
        ) -> Result<(), BackendError> {
            self.0.bind_event_ingress(ingress)
        }
        fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
            self.0.dispatch(command)
        }
        fn cancel_operation(
            &self,
            request: CancelOperationRequest,
        ) -> Result<CancelOutcome, CommandDispatchError> {
            self.0.cancel_operation(request)
        }
        fn dispose(&self) -> Result<(), BackendError> {
            Err(BackendError::BackendCleanup {
                detail: "simulated dispose failure".to_owned(),
                platform_details: None,
            })
        }
    }

    let failing = Central::from_backend(Arc::new(FailingDisposeBackend(FakeBackend::new())));
    assert_eq!(
        retire_owned_with_budget(Arc::clone(&failing), Duration::from_secs(2)),
        FAILED
    );

    // H2 regression: a stalled `dispose()` triggered via `force_retire()` must run off the Tokio
    // worker so `retire_owned_with_budget` honors `budget` (`TIMED_OUT`) and `ForceRetireGuard`
    // seals `Closed` instead of wedging `ShuttingDown`.
    struct BlockingDisposeBackend {
        inner: FakeBackend,
        gate: Arc<(Mutex<bool>, Condvar)>,
        dispose_calls: Arc<AtomicUsize>,
    }
    impl BleBackend for BlockingDisposeBackend {
        fn capabilities(&self) -> Result<BackendCapabilities, BackendError> {
            self.inner.capabilities()
        }
        fn bind_event_ingress(
            &self,
            ingress: Arc<BackendEventIngressHandle>,
        ) -> Result<(), BackendError> {
            self.inner.bind_event_ingress(ingress)
        }
        fn dispatch(&self, command: BleCommand) -> Result<(), CommandDispatchError> {
            self.inner.dispatch(command)
        }
        fn cancel_operation(
            &self,
            request: CancelOperationRequest,
        ) -> Result<CancelOutcome, CommandDispatchError> {
            self.inner.cancel_operation(request)
        }
        fn dispose(&self) -> Result<(), BackendError> {
            self.dispose_calls.fetch_add(1, Ordering::SeqCst);
            let (lock, cvar) = &*self.gate;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cvar.wait(released).unwrap();
            }
            Ok(())
        }
    }

    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let dispose_calls = Arc::new(AtomicUsize::new(0));
    let stalled = Central::from_backend(Arc::new(BlockingDisposeBackend {
        inner: FakeBackend::new(),
        gate: Arc::clone(&gate),
        dispose_calls: Arc::clone(&dispose_calls),
    }));

    let started = Instant::now();
    let outcome = retire_owned_with_budget(Arc::clone(&stalled), Duration::from_millis(80));
    assert_eq!(outcome, TIMED_OUT);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "stalled dispose must not block the retire runtime past budget"
    );
    assert_eq!(dispose_calls.load(Ordering::SeqCst), 1);

    // Release the blocked disposal thread so shutdown_receipt settles cleanly.
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let receipt = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(2), stalled.shutdown_receipt())
            .await
            .expect("shutdown_receipt must settle after blocked disposal releases")
    });
    assert!(receipt.owner_closed);
}
