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
use std::time::Duration;

use bleng::{Bleng, BlengError};
use bleng_core::{BackendCapabilities, BackendError, BleBackend};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime};

use crate::error::FailureExt;
use crate::host::HostState;

#[cfg(target_os = "android")]
mod android;
mod commands;
mod error;
mod host;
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

/// Maximum time `RunEvent::Exit` waits for owner shutdown before returning to the UI thread.
const EXIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

/// Retires the plugin's BLE owner on `RunEvent::Exit` with a bounded wait and without panicking
/// when plugin state is absent or when called from inside an active async runtime.
pub(crate) fn retire_on_exit<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = host::try_shared(app) else {
        return;
    };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    tauri::async_runtime::spawn(async move {
        let outcome = tokio::time::timeout(EXIT_SHUTDOWN_TIMEOUT, state.retire()).await;
        let _ = tx.send(outcome);
    });
    match rx.recv_timeout(EXIT_SHUTDOWN_TIMEOUT) {
        Ok(Ok(Ok(counts))) => {
            if let Err(remaining) = bleng::verify_resource_zero(&counts) {
                tracing::warn!(
                    target: "tauri_plugin_bleng::lifecycle",
                    nonzero_counters = remaining.len(),
                    "BLE owner still held native resources on app exit"
                );
            }
        }
        Ok(Ok(Err(error))) => {
            tracing::warn!(
                target: "tauri_plugin_bleng::lifecycle",
                code = %error.code,
                message = %error.message,
                "BLE owner shutdown on app exit reported a failure"
            );
        }
        Ok(Err(_)) | Err(_) => {
            tracing::warn!(
                target: "tauri_plugin_bleng::lifecycle",
                timeout_secs = EXIT_SHUTDOWN_TIMEOUT.as_secs(),
                "timed out waiting for BLE owner shutdown on app exit"
            );
        }
    }
}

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
            // A development lane may name the owner it wants for one launch. Its marker is readable
            // only here — the app's data directory exists once the app object does — and the app's
            // own choice stands when there is none. Resolve it before registering the Android
            // Kotlin plugin so a fake/in-memory launch never triggers live Android permission UI
            // or initializes the Android BLE seam unnecessarily.
            #[cfg(all(target_os = "android", feature = "dev-fake-backend"))]
            let choice = take_requested_owner(app)?.unwrap_or(choice);
            // Android alone needs platform work before the backend exists: its BLE stack reads the
            // app's `Context`, which only the shipped Kotlin class hands over — registering it here
            // constructs that class, and the handle it returns is how a webview's permission
            // commands reach the OS.
            #[cfg(target_os = "android")]
            let ask_permission: Arc<dyn Fn() + Send + Sync> =
                if matches!(choice, BackendChoice::Android) {
                    let handle =
                        api.register_android_plugin("dev.blengine.bleng", "BlengPlugin")?;
                    app.manage(Arc::new(android::PermissionRequest::new(handle)));
                    let app = app.clone();
                    Arc::new(move || android::spawn_permission_request(&app))
                } else {
                    let _ = api;
                    Arc::new(|| {})
                };
            // Every other platform has no OS gate to raise: CoreBluetooth prompts by itself the
            // first time a central is used, and a desktop host has no dialog at all.
            #[cfg(not(target_os = "android"))]
            let ask_permission: Arc<dyn Fn() + Send + Sync> = {
                let _ = api;
                Arc::new(|| {})
            };
            // `setup` is not a runtime thread, so assembly blocks here: the one moment every
            // platform creates the owner, after the platform's app object exists and before any
            // webview command can arrive.
            let scope = bleng::ResourceScope::default();
            let (bleng, capabilities) =
                tauri::async_runtime::block_on(assemble_owner(choice, &scope))?;
            install(app, bleng, capabilities, ask_permission, choice, scope);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::initialize,
            commands::status,
            commands::check_permissions,
            commands::request_permissions,
            commands::adapter_next,
            commands::shutdown,
            commands::begin_scan,
            commands::wait_scan_started,
            commands::scan_next,
            commands::scan_next_batch,
            commands::begin_scan_stop,
            commands::detach_scan,
            commands::begin_connect,
            commands::begin_auto_connect,
            commands::wait_connect,
            commands::connection_end,
            commands::begin_disconnect,
            commands::begin_discover_gatt,
            commands::gatt_invalidated,
            commands::begin_read_characteristic,
            commands::begin_write_characteristic,
            commands::begin_read_descriptor,
            commands::begin_write_descriptor,
            commands::begin_read_rssi,
            commands::begin_query_mtu,
            commands::begin_request_mtu,
            commands::begin_query_phy,
            commands::begin_request_phy,
            commands::begin_set_connection_priority,
            commands::begin_gatt_cache_refresh,
            commands::begin_bond,
            commands::begin_remove_bond,
            commands::bond_next,
            commands::begin_device_query,
            commands::adopt_peripheral,
            commands::begin_adopt_platform,
            commands::begin_companion_presence,
            commands::companion_presence_next,
            commands::detach_companion_presence,
            commands::begin_subscription,
            commands::wait_subscription_enabled,
            commands::subscription_next,
            commands::subscription_next_batch,
            commands::begin_disable_subscription,
            commands::detach_subscription,
            commands::wait_operation,
            commands::cancel_operation,
        ])
        .on_event(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                retire_on_exit(app);
            }
        })
        .build()
}

/// Installs one owner as the plugin's shared state.
///
/// This is the last step of every platform's setup and the only place a [`HostState`] is created.
/// The owner arrives assembled, so nothing here can choose or build a backend; `ask_permission` is
/// how this host raises its OS runtime-permission dialog, called by the submission path so no
/// command can forget it. The adapter lane is opened *before* the owner moves into the shared state,
/// so a snapshot offered between assembly and the first pull is recorded rather than lost.
pub(crate) async fn assemble_owner(
    choice: BackendChoice,
    scope: &bleng::ResourceScope,
) -> Result<(Arc<Bleng>, BackendCapabilities), Box<dyn std::error::Error>> {
    let backend = bleng::provider::backend(choice)?;
    Ok(open_owner(backend, scope).await?)
}

async fn open_owner(
    backend: Arc<dyn BleBackend>,
    scope: &bleng::ResourceScope,
) -> Result<(Arc<Bleng>, BackendCapabilities), BlengError> {
    let (bleng, _) = scope.open(backend, Duration::from_secs(10)).await?;
    let Some(capabilities) = bleng.capabilities() else {
        let detail = "an opened owner reported no backend capabilities".to_owned();
        return Err(rollback_owner(&bleng, detail).await);
    };
    Ok((bleng, capabilities))
}

async fn rollback_owner(bleng: &Bleng, detail: String) -> BlengError {
    let Err(error) = bleng.shutdown_checked().await else {
        return BlengError::Assembly {
            error: BackendError::BackendAssembly { detail },
        };
    };
    let failure = Failure::host(error);
    BlengError::Cleanup {
        error: BackendError::BackendCleanup {
            detail: format!("{detail}, owner rollback failed: {}", failure.message),
            platform_details: failure.platform_details.map(Box::new),
        },
    }
}

fn spawn_adapter_watcher(
    state: &Arc<HostState>,
    mut watch: tokio::sync::watch::Receiver<AdapterSnapshot>,
    generation: u64,
) {
    let state_watch = Arc::clone(state);
    tauri::async_runtime::spawn(async move {
        while watch.changed().await.is_ok() {
            if state_watch.owner_generation() != generation {
                break;
            }
            let snapshot = watch.borrow_and_update().clone();
            if !state_watch.track_adapter_for_generation(generation, &snapshot) {
                break;
            }
        }
    });
}

fn install<R: Runtime>(
    app: &AppHandle<R>,
    bleng: Arc<Bleng>,
    capabilities: BackendCapabilities,
    ask_permission: Arc<dyn Fn() + Send + Sync>,
    choice: BackendChoice,
    scope: bleng::ResourceScope,
) {
    let watch = bleng.watch_adapter();
    let state = HostState::new(bleng, capabilities)
        .with_permission_ask(ask_permission)
        .with_choice(choice, scope);
    let state = Arc::new(state);
    let generation = state.owner_generation();
    spawn_adapter_watcher(&state, watch, generation);
    app.manage(state);
}

/// The owner this launch asks for, if a development lane dropped the single-use marker.
///
/// Android cannot set an environment variable for another app's process, so a file in the app's
/// data directory is the opt-in: `bleng-scene-backend`, holding an owner name. Reading it
/// **removes** it — presence is the request, and a marker left behind would silently select a
/// backend for a later launch. A read failure or an empty file means "no request", because
/// installing a test double in a radio run is the worse mistake; a name this build cannot parse is
/// an error, so a garbled request never falls back to the radio and produces false evidence.
///
/// The mechanism is portable — Tauri's app data directory and plain file IO — and lives with its
/// caller because the gate is the launch, not the platform code: Android is the only platform whose
/// launch cannot name its owner any other way (a desktop app parses its own flag or environment,
/// and the iOS workbench reads `BLENG_SCENE_BACKEND` in its own process).
///
/// The marker's name is the plugin's only development literal, and the receipt and every other
/// scene-lane artifact belong to the app a lane drives. `tests/scenes/spec/receipts.json` declares it
/// and `tools/tests/scenes/test_receipt_vocabulary.py` pins this literal to it.
#[cfg(all(target_os = "android", feature = "dev-fake-backend"))]
fn take_requested_owner<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<Option<BackendChoice>, Box<dyn std::error::Error>> {
    const MARKER: &str = "bleng-scene-backend";

    let Some(marker) = app.path().app_data_dir().ok().map(|dir| dir.join(MARKER)) else {
        return Ok(None);
    };
    let Ok(name) = std::fs::read_to_string(&marker) else {
        return Ok(None);
    };
    let _ = std::fs::remove_file(&marker);
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    Ok(Some(BackendChoice::parse(name)?))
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
    reopen_with(&state, bleng::provider::backend).await
}

async fn reopen_with(
    state: &Arc<HostState>,
    make_backend: impl FnOnce(BackendChoice) -> Result<Arc<dyn BleBackend>, bleng::ProviderError>,
) -> Result<(), String> {
    let mut blocked = state.lock_reopen().await?;
    // Closed admission does not prove cleanup: wait for the old owner before reusing its scope.
    let counts = state.retire().await.map_err(|error| error.message)?;
    bleng::verify_resource_zero(&counts).map_err(|remaining| {
        format!("cannot reopen while native resources remain: {remaining:?}")
    })?;
    let (choice, scope) = state.reopen_config().ok_or_else(|| {
        "cannot reopen plugin state that was installed without a BackendChoice".to_owned()
    })?;
    let backend = make_backend(*choice).map_err(|error| {
        let reason = format!("cannot assemble reopened BLE owner: {error}");
        if matches!(
            error,
            bleng::ProviderError::Apple(BackendError::BackendCleanup { .. })
                | bleng::ProviderError::Android(BackendError::BackendCleanup { .. })
        ) {
            *blocked = Some(reason.clone());
        }
        reason
    })?;
    // Cancellation after this point can leave a candidate disposing in the background.
    // The previous owner's receipt cannot establish that the candidate reached zero.
    *blocked = Some("cannot reopen: replacement cleanup is unverified".to_owned());
    let result = async {
        let (bleng, _) = open_owner(backend, scope).await?;
        let watch = bleng.watch_adapter();
        let generation = match state.install_reopened(Arc::clone(&bleng)) {
            Ok(generation) => generation,
            Err(detail) => return Err(rollback_owner(&bleng, detail).await),
        };
        spawn_adapter_watcher(state, watch, generation);
        Ok(())
    }
    .await;
    if let Err(error) = result {
        let reason = format!("cannot assemble reopened BLE owner: {error}");
        let unverified = matches!(
            error,
            BlengError::Cleanup { .. }
                | BlengError::WorkerStopped
                | BlengError::RollbackWorkerStopped { .. }
                | BlengError::Assembly {
                    error: BackendError::BackendCleanup { .. }
                }
        );
        *blocked = unverified.then(|| reason.clone());
        return Err(reason);
    }
    *blocked = None;
    Ok(())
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
