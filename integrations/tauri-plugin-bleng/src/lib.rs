//! A typed Tauri adapter over one Bleng owner.
//!
//! The webview calls **named commands** and gets **typed answers**: `begin_*` submits and answers
//! with an opaque operation id, the matching `wait_*` resolves with the operation's own terminal,
//! and `cancel_operation` is the one cancel entry. A lane that keeps producing is a **pull**
//! (`scan_next`, `subscription_next`, `adapter_next`, `connection_end`), never a push. There is no
//! wire protocol in between — no session, no lease, no frame demultiplexing. Ids are strings and
//! byte payloads are base64 because that is how the BLE contract spells them, not because a carrier
//! demands it.
//!
//! The command vocabulary is the React Native adapter's, verb for verb and word order included
//! (`beginScan` / `begin_scan`, `beginConnect` + `wait` + `cancel`, `beginSubscription`, …), so a
//! project that ships both surfaces teaches one set of verbs. What the Tauri model changes is only
//! *how* a capability travels: RN hands back an object, a webview gets an id. See
//! `docs/research/integrations/tauri-and-react-native-adapters.md`.
//!
//! Dependency direction is the point: the crate depends on the neutral libraries (`bleng` to
//! compose one owner, `bleng-core` for the contract records and wire helpers) and on **nothing**
//! from `examples/` or `bleng-wire`. The owner is **named, never guessed**: the app passes the
//! [`BackendChoice`] it selected, and [`init`] assembles and installs it once the platform is ready
//! — after Android, which ships its own Kotlin half, has registered it.

#![cfg_attr(docsrs, feature(doc_cfg))]
// Tauri IPC commands return `Result<T, OperationFailure>` by value as the serialized rejection payload.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use tauri::Runtime;
use tauri::plugin::{Builder, TauriPlugin};

use crate::error::FailureExt;

/// Non-blocking callback that asks the platform for Bluetooth permissions when needed.
pub(crate) type AskPermission = Arc<dyn Fn() + Send + Sync>;

#[cfg(target_os = "android")]
#[path = "android.rs"]
mod platform;
#[cfg(not(target_os = "android"))]
mod platform {
    use std::sync::Arc;

    use bleng::provider::BackendChoice;
    use bleng_core::AuthorizationState;
    use tauri::plugin::PluginApi;
    use tauri::{AppHandle, Runtime};

    use crate::AskPermission;

    pub(crate) fn setup<R: Runtime>(
        _app: &AppHandle<R>,
        _api: PluginApi<R, ()>,
        choice: BackendChoice,
    ) -> Result<(BackendChoice, AskPermission), Box<dyn std::error::Error>> {
        // Every non-Android platform has no OS gate to raise here: CoreBluetooth prompts by
        // itself on first use, and desktop hosts have no dialog.
        Ok((choice, Arc::new(|| {})))
    }

    pub(crate) async fn permissions<R: Runtime>(
        _app: &AppHandle<R>,
        _ask: bool,
    ) -> Option<AuthorizationState> {
        None
    }
}
mod commands;
mod error;
mod host;
mod lifecycle;
mod pending;
mod views;

pub use bleng::provider::BackendChoice;
pub use bleng_core::{
    AdapterSnapshot, BlePhy, CodedPhyOption, CompanionPresence, FailureDomain, MtuInfo, PhyInfo,
    PhyMask, PhyPreference,
};
pub use commands::{COMMAND_LIST, commands};
pub use error::Failure;
pub use views::{
    AdapterNextView, BondProgressView, BondView, CancelView, ConnectionEndedView, ConnectionView,
    GattView, NotificationView, OperationView, PeripheralView, PermissionsView, ScanEndReason,
    ScanEventView, ScanStartedView, ShutdownView, StartView, SubscriptionView, ValueView,
};

#[cfg(test)]
use bleng_core::{BackendCapabilities, BackendError, BleBackend};
#[cfg(test)]
use lifecycle::{assemble_owner, install, reopen_with, retire_on_exit, spawn_adapter_watcher};

/// The plugin name, and its ACL key: Tauri keys the manifest with the crate name minus
/// `tauri-plugin-`.
pub const PLUGIN_NAME: &str = "bleng";

/// Initializes the plugin around the owner `choice` names.
///
/// Assembly happens exactly once, during plugin setup: after the platform's app object exists and
/// before any webview command can arrive. The app decides *which* backend it runs (a `--backend`
/// flag, its environment, or the build's default), the plugin decides *when* it is created, and the
/// moment is the one every mobile lane is device-verified against.
///
/// ```ignore
/// tauri::Builder::default()
///     .plugin(tauri_plugin_bleng::init(tauri_plugin_bleng::BackendChoice::Apple))
/// ```
///
/// On Android the choice is [`BackendChoice::Android`]: the plugin ships that platform half, and
/// setup registers its Kotlin bridge (which hands the seam the app's `Context`) before assembly. A
/// `dev-fake-backend` build may name another owner from a single-use launch marker: that feature is
/// the opt-in, so in every other build the app's own choice stands.
pub fn init<R: Runtime>(choice: BackendChoice) -> TauriPlugin<R> {
    Builder::new(PLUGIN_NAME)
        .setup(move |app, api| {
            let (choice, ask_permission) = platform::setup(app, api, choice)?;
            // `setup` is not a runtime thread, so assembly blocks here: the one moment every
            // platform creates the owner, after the platform's app object exists and before any
            // webview command can arrive.
            let scope = bleng::ResourceScope::default();
            let (bleng, capabilities) =
                tauri::async_runtime::block_on(lifecycle::assemble_owner(choice, &scope))?;
            lifecycle::install(app, bleng, capabilities, ask_permission, choice, scope);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::initialize,
            commands::status,
            commands::check_permissions,
            commands::request_permissions,
            commands::adapter_next,
            commands::shutdown,
            commands::ipc::begin_scan,
            commands::ipc::wait_scan_started,
            commands::scan_next,
            commands::scan_next_batch,
            commands::ipc::begin_scan_stop,
            commands::detach_scan,
            commands::ipc::begin_connect,
            commands::ipc::begin_auto_connect,
            commands::ipc::wait_connect,
            commands::connection_end,
            commands::ipc::begin_disconnect,
            commands::ipc::begin_discover_gatt,
            commands::gatt_invalidated,
            commands::ipc::begin_read_characteristic,
            commands::ipc::begin_write_characteristic,
            commands::ipc::begin_read_descriptor,
            commands::ipc::begin_write_descriptor,
            commands::ipc::begin_read_rssi,
            commands::ipc::begin_query_mtu,
            commands::ipc::begin_request_mtu,
            commands::ipc::begin_query_phy,
            commands::ipc::begin_request_phy,
            commands::ipc::begin_set_connection_priority,
            commands::ipc::begin_gatt_cache_refresh,
            commands::ipc::begin_bond,
            commands::ipc::begin_remove_bond,
            commands::ipc::bond_next,
            commands::ipc::begin_device_query,
            commands::adopt_peripheral,
            commands::ipc::begin_adopt_platform,
            commands::begin_companion_presence,
            commands::companion_presence_next,
            commands::detach_companion_presence,
            commands::ipc::begin_subscription,
            commands::ipc::wait_subscription_enabled,
            commands::subscription_next,
            commands::subscription_next_batch,
            commands::ipc::begin_disable_subscription,
            commands::detach_subscription,
            commands::ipc::wait_operation,
            commands::ipc::cancel_operation,
        ])
        .on_event(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                lifecycle::retire_on_exit(app);
            }
        })
        .build()
}

/// Releases the owner and reports native resource retirement.
///
/// Call this from the app's exit path (for example `tauri::RunEvent::Exit`) with
/// `tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(&app))`. Dropping the state
/// instead would release the owner without verifying resource-zero, which is exactly what the
/// snapshot exists to prove. A second call is a no-op that repeats the same snapshot.
pub async fn shutdown<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<ShutdownView, Failure> {
    let Some(state) = host::try_shared(app) else {
        return Err(Failure::shutting_down());
    };
    state.retire().await
}

/// Returns whether the plugin's current BLE owner has already been retired via [`shutdown`].
pub fn is_retired<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    host::try_shared(app).is_none_or(|state| state.is_retired())
}

/// Assembles and installs a fresh BLE owner after [`shutdown`] retired the previous one.
///
/// Only available to Rust hosts (such as batched scene runners) so each scene in a batched mobile
/// session still gets an independent `Bleng` owner and proves resource-zero on shutdown without
/// reinstalling or cold-launching the app between scenes.
pub async fn reopen<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<(), String> {
    let state = host::try_shared(app).ok_or_else(|| {
        "cannot reopen plugin state before the plugin has been installed".to_owned()
    })?;
    lifecycle::reopen_with(&state, bleng::provider::backend).await
}

/// Pulls one adapter change for a host that is not a webview.
///
/// The webview command is the same code path; a Rust host (the mobile bootstrap, a test harness)
/// uses this instead of listening for an event.
pub async fn adapter_next<R: Runtime>(
    app: &tauri::AppHandle<R>,
    after: u64,
    timeout_ms: Option<u64>,
) -> Result<AdapterNextView, Failure> {
    let Some(state) = host::try_shared(app) else {
        return Err(Failure::shutting_down());
    };
    commands::adapter_next_impl(&state, after, timeout_ms).await
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
