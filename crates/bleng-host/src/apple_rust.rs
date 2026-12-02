//! Links the Rust CoreBluetooth backend (`platforms/apple-rust`) into an Apple host.
//!
//! There is no Swift package, no `@_cdecl` launcher and no UniFFI backend handoff: the host
//! constructs `blehub_apple::AppleBackend` directly, so the Rust process is the only owner of the
//! radio and there is no second runtime to reconcile.
//!
//! Enabled by `apple-rust-backend` on Apple targets. On any other build the provider answers
//! `NotLinked`; nothing is substituted.

use std::sync::Arc;

use blehub::BleBackend;

use crate::provider::ProviderError;

pub(crate) fn backend() -> Result<Arc<dyn BleBackend>, ProviderError> {
    let backend = blehub_apple::AppleBackend::new().map_err(ProviderError::AppleRust)?;
    Ok(Arc::new(backend))
}
