//! The deferred path a mobile Tauri host uses.
//!
//! On iOS/Android the platform's BLE stack must be created by the app's own platform code (Core
//! Bluetooth needs a `CBCentralManager` with the app's `Info.plist` strings; Android needs the
//! app's own `BluetoothManager` and permission results). So the plugin cannot assemble an owner
//! in its setup hook. It installs an empty [`HostState`] instead, every command waits on it, and
//! the app calls [`deliver_backend`] once with the owner it built.
//!
//! Nothing else differs: the command surface, the pull lanes and the guest-js API are the ones the
//! assembled host serves, so a Tauri mobile app is the same adapter with a different backend.

use std::error::Error;
use std::sync::Arc;

use bleng_host::Host;
use tauri::{AppHandle, Manager, Runtime};

use crate::assembled::pump_adapter;
use crate::host::HostState;

/// Installs the empty state a mobile host fills later.
///
/// Android does not use this path: the plugin ships a Kotlin half that hands the seam its context
/// during setup, so the owner is assembled eagerly. iOS and any host that creates its own backend
/// still hand over an owner, and this is where their commands wait for it.
#[cfg(not(target_os = "android"))]
pub(crate) fn assemble_deferred<R: Runtime>(app: &AppHandle<R>) -> Result<(), Box<dyn Error>> {
    app.manage(Arc::new(HostState::awaiting_owner()));
    Ok(())
}

/// Hands the plugin the owner the app assembled from its own platform backend.
///
/// A second delivery is refused rather than replacing a live owner, so a duplicate platform
/// callback is a visible error instead of two owners on one radio.
pub fn deliver_backend<R: Runtime>(app: &AppHandle<R>, host: Host) -> Result<(), Box<dyn Error>> {
    let state = app.state::<Arc<HostState>>().inner().clone();
    tauri::async_runtime::block_on(state.deliver(host))?;
    pump_adapter(state);
    Ok(())
}
