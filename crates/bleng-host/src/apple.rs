//! Links the production Swift `AppleBleBackend` for an Apple host (macOS, or an iOS app).
//!
//! The Swift `AppleBleBackend` is created by a narrow `@_cdecl` launcher in this crate's own
//! `platforms/apple-host` SwiftPM package (which depends on `platforms/apple`, where the backend
//! lives) and handed back through the canonical one-shot `deliver_backend` handoff, so the Rust
//! process stays the single BLeng/registry owner. The module compiles for macOS and iOS with the
//! `apple-backend` feature; on macOS `build.rs` also builds and links the Swift package, while on
//! iOS the app's Xcode project links it and `build.rs` only declares nothing.

use std::sync::Arc;

use blehub::{BackendHandoff, BleBackend};

use crate::provider::ProviderError;

unsafe extern "C" {
    /// Creates the production Swift `AppleBleBackend` and delivers it into the
    /// backend-handoff slot identified by `ticket`. Returns `0` on success.
    fn bleng_apple_launch_backend(ticket: u64) -> i32;
}

pub(crate) fn backend() -> Result<Arc<dyn BleBackend>, ProviderError> {
    let handoff = BackendHandoff::new();
    let ticket = handoff.ticket();
    // SAFETY: the launcher only reads the numeric ticket and hands the backend
    // back through `deliver_backend`; it retains no Rust references across FFI.
    let status = unsafe { bleng_apple_launch_backend(ticket) };
    if status != 0 {
        // Dropping `handoff` cancels the slot; a delivered-but-unclaimed backend
        // is disposed by the handoff's `Drop`.
        return Err(ProviderError::AppleLaunch { status });
    }
    handoff.take().map_err(ProviderError::AppleHandoff)
}
