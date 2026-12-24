//! Android JNI entry points (`dev.blengine.bleng.rust.CentralLifetime`).

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::super::{FAILED, INVALID_HANDLE, hold, retire};

/// JNI: `public static native long hold(long handle)`.
///
/// # Safety
/// Called by the JVM with the class it was declared on; both pointers are unused.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_CentralLifetime_hold(
    _environment: *mut c_void,
    _class: *mut c_void,
    handle: i64,
) -> i64 {
    catch_unwind(AssertUnwindSafe(|| hold(handle as u64))).unwrap_or(INVALID_HANDLE)
}

/// JNI: `public static native int retire(long token)`.
///
/// # Safety
/// Called by the JVM with the class it was declared on; both pointers are unused.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_rust_CentralLifetime_retire(
    _environment: *mut c_void,
    _class: *mut c_void,
    token: i64,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| retire(token))).unwrap_or(FAILED)
}
