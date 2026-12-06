//! Apple C ABI entry points for owner retention (`bleng_central_retain` / `bleng_central_retire`).

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{FAILED, INVALID_HANDLE, hold, retire};

/// Retains the live `Central` registered under `handle` and returns the new token, or `-1` if no
/// live `Central` matches `handle`.
#[unsafe(no_mangle)]
pub extern "C" fn bleng_central_retain(handle: u64) -> i64 {
    catch_unwind(AssertUnwindSafe(|| hold(handle))).unwrap_or(INVALID_HANDLE)
}

/// Closes the retention `token` owns, if it still owns it.
#[unsafe(no_mangle)]
pub extern "C" fn bleng_central_retire(token: i64) -> i32 {
    catch_unwind(AssertUnwindSafe(|| retire(token))).unwrap_or(FAILED)
}
