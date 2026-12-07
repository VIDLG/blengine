//! Process-wide multi-owner retention of JS-owned [`Central`] instances across React Native reloads.
//!
//! Android reaches this module through JNI ([`android`], `dev.blengine.bleng.rust.CentralLifetime`)
//! and iOS through a small C ABI ([`apple`], `bleng_central_retain` / `bleng_central_retire`).
//! Both share a multi-slot token-keyed [`registry::Registry`] and an owner-id lookup table
//! (`Central::owner_id()` — monotonic `u64`, zero raw pointers, zero ABA) with non-blocking `hold`
//! and bounded off-thread `retire`.

#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
mod registry;

#[cfg(target_os = "android")]
mod android;

#[cfg(any(target_os = "ios", target_os = "macos"))]
mod apple;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::Central;

static LIVE_CENTRALS: OnceLock<Mutex<HashMap<u64, Weak<Central>>>> = OnceLock::new();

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

#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
mod imp {
    use std::sync::{Arc, Weak, mpsc};
    use std::time::Duration;

    use super::live_centrals;
    use super::registry::{NOT_HELD, Registry, STALE_TOKEN, Taken};
    use crate::Central;

    /// The owner closed cleanly.
    pub(super) const RETIRED: i32 = 0;
    /// The owner could not be closed (it reported an error or the runtime could not start).
    pub(super) const FAILED: i32 = 3;
    /// The drain exceeded [`SHUTDOWN_BUDGET`]; the future was dropped or timed out.
    pub(super) const TIMED_OUT: i32 = 2;
    /// `hold` could not match the owner id to any live `Central` in this process.
    pub(super) const INVALID_HANDLE: i64 = -1;

    const SHUTDOWN_BUDGET: Duration = Duration::from_secs(10);
    const THREAD_WAIT_GRACE: Duration = Duration::from_secs(1);

    static REGISTRY: Registry<Arc<Central>> = Registry::new();

    /// Safely resolves a monotonic `Central::owner_id()` against the live table.
    fn clone_from_owner_id(owner_id: u64) -> Option<Arc<Central>> {
        if owner_id == 0 {
            return None;
        }
        let table = live_centrals()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let central = table.get(&owner_id).and_then(Weak::upgrade)?;
        if central.cached_close_view().is_some() {
            return None;
        }
        Some(central)
    }

    /// Shuts down `central` on a dedicated short-lived OS thread so callers on JNI/iOS teardown
    /// threads or inside an active Tokio runtime never panic on nested `block_on` and never block
    /// indefinitely past `SHUTDOWN_BUDGET`.
    fn retire_owned(central: Arc<Central>) -> i32 {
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
                            let drive = async {
                                // A `Central` currently in `Starting` or `ShuttingDown` answers
                                // `Busy`; wait briefly for that transition to settle within the
                                // shared `SHUTDOWN_BUDGET` rather than dropping an orphaned owner.
                                loop {
                                    match central.shutdown().await {
                                        Ok(_) => return RETIRED,
                                        Err(crate::CentralFfiError::Busy) => {
                                            tokio::time::sleep(Duration::from_millis(25)).await;
                                        }
                                        Err(_) => return FAILED,
                                    }
                                }
                            };
                            match tokio::time::timeout(SHUTDOWN_BUDGET, drive).await {
                                Ok(code) => code,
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
        match rx.recv_timeout(SHUTDOWN_BUDGET + THREAD_WAIT_GRACE) {
            Ok(outcome) => outcome,
            Err(mpsc::RecvTimeoutError::Timeout) => TIMED_OUT,
            Err(mpsc::RecvTimeoutError::Disconnected) => FAILED,
        }
    }

    /// Retains the live `Central` identified by `owner_id` without blocking on any other owner.
    pub(super) fn hold(owner_id: u64) -> i64 {
        let Some(central) = clone_from_owner_id(owner_id) else {
            return INVALID_HANDLE;
        };
        REGISTRY.retain_unique(central, Arc::ptr_eq)
    }

    /// Retires only the `Central` owned by `token`, without holding any global lock during shutdown.
    pub(super) fn retire(token: i64) -> i32 {
        match REGISTRY.take(token) {
            Taken::Retired(retained) => retire_owned(retained.value),
            Taken::NotHeld => NOT_HELD,
            Taken::Stale => STALE_TOKEN,
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
#[allow(unused_imports)]
use imp::{FAILED, INVALID_HANDLE, RETIRED, hold, retire};
