//! Process-wide multi-owner retention of foreign-owned [`Central`] instances across host reloads.
//!
//! Foreign hosts reach this module through [`abi`] (`bleng_central_retain`, `bleng_central_retire`,
//! `bleng_central_finalize_owner`, plus JNI `dev.blengine.bleng.rust.CentralLifetime` on Android).
//! All surfaces share one multi-slot token-keyed [`registry::Registry`] and an owner-id lookup
//! table (`Central::owner_id()` — monotonic `u64`, zero raw pointers, zero ABA) with non-blocking
//! `hold` and bounded off-thread `retire`.

mod abi;
mod registry;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::time::Duration;

use crate::Central;
use registry::{NOT_HELD, Registry, STALE_TOKEN, Taken};

/// The owner closed cleanly.
pub(crate) const RETIRED: i32 = 0;
/// The owner could not be closed (it reported an error or the runtime could not start).
pub(crate) const FAILED: i32 = 3;
/// The drain exceeded [`SHUTDOWN_BUDGET`]; the future was dropped or timed out.
pub(crate) const TIMED_OUT: i32 = 2;
/// `hold` could not match the owner id to any live `Central` in this process.
pub(crate) const INVALID_HANDLE: i64 = -1;

const SHUTDOWN_BUDGET: Duration = Duration::from_secs(10);
const THREAD_WAIT_GRACE: Duration = Duration::from_secs(1);

static LIVE_CENTRALS: OnceLock<Mutex<HashMap<u64, Weak<Central>>>> = OnceLock::new();
static REGISTRY: Registry<Arc<Central>> = Registry::new();

fn live_centrals() -> &'static Mutex<HashMap<u64, Weak<Central>>> {
    LIVE_CENTRALS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registers a newly constructed `Central` by its monotonic [`Central::owner_id`] so retention can
/// safely upgrade an untrusted FFI identifier without raw pointers or address reuse (ABA).
pub(crate) fn register_live(central: &Arc<Central>) {
    let key = central.owner_id();
    let mut table = live_centrals()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    table.insert(key, Arc::downgrade(central));
}

/// Removes a `Central` from the live lookup table once it closes, even before `Drop`, so
/// late `hold(owner_id)` calls cannot retain an already-closed instance.
pub(crate) fn unregister_live_now(owner_id: u64) {
    let mut table = live_centrals()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    table.remove(&owner_id);
}

/// Removes a `Central` from the live lookup table on drop.
pub(crate) fn unregister_live(owner_id: u64) {
    let mut table = live_centrals()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if table
        .get(&owner_id)
        .is_some_and(|weak| weak.strong_count() == 0)
    {
        table.remove(&owner_id);
    }
}

/// Safely resolves a monotonic `Central::owner_id()` against the live table.
fn clone_from_owner_id(owner_id: u64) -> Option<Arc<Central>> {
    if owner_id == 0 {
        return None;
    }
    let table = live_centrals()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    table.get(&owner_id).and_then(Weak::upgrade)
}

/// Shuts down `central` on a dedicated short-lived OS thread so callers on JNI/iOS teardown
/// threads or inside an active Tokio runtime never panic on nested `block_on` and never block
/// indefinitely past `budget`. Uses `force_retire()` so an abandoned foreign `RustFuture` in
/// `Starting` or `ShuttingDown` never wedges the process lease.
pub(crate) fn retire_owned_with_budget(central: Arc<Central>, budget: Duration) -> i32 {
    if let Some(outcome) = central.settled_close_outcome() {
        drop(central);
        return if outcome.is_ok() { RETIRED } else { FAILED };
    }
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("bleng-ffi-retire".to_owned())
        .spawn(move || {
            let outcome = match tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            {
                Ok(runtime) => {
                    let outcome = runtime.block_on(async {
                        match tokio::time::timeout(budget, central.force_retire()).await {
                            Ok(Ok(_)) => RETIRED,
                            Ok(Err(_)) => FAILED,
                            Err(_) => TIMED_OUT,
                        }
                    });
                    // Never block this retire thread on stuck background tasks after timeout.
                    runtime.shutdown_background();
                    outcome
                }
                Err(_) => FAILED,
            };
            drop(central);
            let _ = tx.send(outcome);
        });
    if spawned.is_err() {
        return FAILED;
    }
    match rx.recv_timeout(budget + THREAD_WAIT_GRACE) {
        Ok(outcome) => outcome,
        Err(mpsc::RecvTimeoutError::Timeout) => TIMED_OUT,
        Err(mpsc::RecvTimeoutError::Disconnected) => FAILED,
    }
}

fn retire_owned(central: Arc<Central>) -> i32 {
    retire_owned_with_budget(central, SHUTDOWN_BUDGET)
}

/// Retains the live `Central` identified by `owner_id` without blocking on any other owner.
pub(crate) fn hold(owner_id: u64) -> i64 {
    let Some(central) = clone_from_owner_id(owner_id) else {
        return INVALID_HANDLE;
    };
    REGISTRY
        .retain_unique_if(central, Arc::ptr_eq, |current| {
            current.is_retirable_for_hold()
        })
        .unwrap_or(INVALID_HANDLE)
}

/// Retires only the `Central` owned by `token`, without holding any global lock during shutdown.
pub(crate) fn retire(token: i64) -> i32 {
    match REGISTRY.take(token) {
        Taken::Retired(central) => retire_owned(central),
        Taken::NotHeld => NOT_HELD,
        Taken::Stale => STALE_TOKEN,
    }
}

/// Retires a live `Central` directly by its monotonic `owner_id` (used by Dart `NativeFinalizer`
/// when a Dart isolate tears down before `MethodChannel.hold()` completes or when a handle is
/// garbage-collected without explicit `close()`). Leaves any existing plugin registry token
/// intact so a concurrent Hot Restart barrier still awaits the same retirement completion.
pub(crate) fn retire_by_owner_id(owner_id: u64) -> i32 {
    let Some(central) = clone_from_owner_id(owner_id) else {
        return NOT_HELD;
    };
    retire_owned(central)
}
