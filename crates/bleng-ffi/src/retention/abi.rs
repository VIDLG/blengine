//! Foreign ABI shims for process-level owner retention.
//!
//! The three platform-neutral C ABI entry points (`bleng_central_retain`, `bleng_central_retire`,
//! `bleng_central_finalize_owner`) compile on all targets so the safe Rust retention registry and
//! forced-retirement state machine are compiled and linted uniformly without platform `#[cfg]`
//! scatter. Android additionally exports the JNI entry points in [`android`].

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{FAILED, INVALID_HANDLE, hold, retire, retire_by_owner_id};

#[cfg(target_os = "android")]
#[path = "android.rs"]
mod android;

/// Retains the live `Central` registered under `handle` and returns the new token, or `-1` if no
/// live `Central` matches `handle`.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn bleng_central_retain(handle: u64) -> i64 {
    catch_unwind(AssertUnwindSafe(|| hold(handle))).unwrap_or(INVALID_HANDLE)
}

/// Closes the retention `token` owns, if it still owns it.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn bleng_central_retire(token: i64) -> i32 {
    catch_unwind(AssertUnwindSafe(|| retire(token))).unwrap_or(FAILED)
}

/// C-ABI `Dart_FinalizableHandle` / `NativeFinalizer` callback.
///
/// `owner_id_token` carries the monotonic `Central::owner_id()` cast to a pointer-sized integer
/// (`usize as *mut c_void`). Idempotent and panic-safe: retires any unclosed `Central` under the
/// bounded shutdown budget so Flutter Hot Restart during the pre-`hold` async window or GC of an
/// unclosed `BlengCentral` never leaks the native process lease.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn bleng_central_finalize_owner(owner_id_token: *mut c_void) {
    let owner_id = owner_id_token as usize as u64;
    if owner_id == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _ = retire_by_owner_id(owner_id);
    }));
}
