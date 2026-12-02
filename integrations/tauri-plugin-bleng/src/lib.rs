//! A typed Tauri adapter over one BLeng owner.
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
//! Dependency direction is the point: the crate depends on the neutral libraries (`bleng-host` to
//! compose one owner, `bleng-protocol` for the serde projection and the labels) and on **nothing**
//! from `examples/`. The backend is an argument, not a decision made here, so the same adapter
//! serves a Tauri mobile host with its own platform backend (see [`deliver_backend`]).

#![cfg_attr(docsrs, feature(doc_cfg))]

use tauri::Runtime;
use tauri::plugin::{Builder, TauriPlugin};

#[cfg(target_os = "android")]
mod android;
mod assembled;
mod commands;
mod error;
mod host;
mod mobile;
mod models;
mod pending;

#[cfg(target_os = "android")]
pub use android::files_dir as android_files_dir;
pub use bleng_host::FailureDomain;
pub use bleng_protocol::AdapterDto;
pub use error::Failure;
pub use mobile::deliver_backend;
pub use models::{
    AdapterNextView, BondStateView, BondView, CancelView, CompanionPresenceView,
    ConnectionEndedView, ConnectionView, GattView, MtuView, NotificationView, OperationView,
    PeripheralView, ScanEventView, ScanStartedView, ShutdownView, StartView, SubscribedView,
    SubscriptionView, ValueView,
};

/// The plugin name, and its ACL key: Tauri keys the manifest with the crate name minus
/// `tauri-plugin-`.
pub const PLUGIN_NAME: &str = "bleng";

/// The command names, one per line — the same file `build.rs` turns into the ACL.
///
/// A single source for both sides: adding a command is one line here, and a command without a
/// permission fails at invoke time instead of becoming silently unreachable. `guest-js/index.ts`
/// pins the same names, so a rename fails a test rather than a window.
pub const COMMAND_LIST: &str = include_str!("../commands.txt");

/// Every command the webview may invoke (unprefixed; `plugin:bleng|` is the IPC prefix).
pub fn commands() -> impl Iterator<Item = &'static str> {
    COMMAND_LIST
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Initializes the plugin on a host that can build its own backend: the owner is assembled during
/// setup. That is the desktop window today; a host that cannot name a backend (a phone) uses
/// [`init_deferred`] instead.
///
/// `choice` is [`Backend::AppleRust`] in production on macOS (requires the `apple-rust-backend` feature
/// and the Swift staging package) and [`Backend::Fake`] for development — the fake never touches
/// a radio and is not RF evidence.
pub fn init<R: Runtime>(choice: Backend) -> TauriPlugin<R> {
    builder()
        .setup(move |app, _api| {
            assembled::assemble(app, choice)?;
            Ok(())
        })
        .build()
}

/// Initializes the plugin on a mobile host.
///
/// * **Android** — the plugin owns the platform half: its Kotlin class (shipped in `android/`,
///   wired into the consuming app by `.android_path`) hands the seam its `Context`, and the owner
///   is assembled here, during setup. A host app writes no bootstrap code.
/// * **iOS and anything else** — no owner yet: every command waits until the app calls
///   [`deliver_backend`], so a page that loads before the platform callback is fine.
pub fn init_deferred<R: Runtime>() -> TauriPlugin<R> {
    builder()
        .setup(move |app, api| {
            #[cfg(target_os = "android")]
            {
                // Registration constructs the Kotlin class and runs its `init`, which is what
                // initializes the platform seam; the owner can only be built after it. The handle
                // is kept so `initialize` can ask the Kotlin half for the runtime permissions
                // once, when a host actually asks for a radio capability.
                let handle = api.register_android_plugin("dev.blengine.bleng", "BlengPlugin")?;
                tauri::Manager::manage(app, android::PermissionRequest::new(handle));
                android::install(app)?;
            }
            #[cfg(not(target_os = "android"))]
            mobile::assemble_deferred(app)?;
            let _ = api;
            Ok(())
        })
        .build()
}

/// Asks the platform for the Bluetooth permissions a radio operation needs.
///
/// Android only; a no-op elsewhere. Called when a host asks for its first BLE capability
/// ([`commands::initialize`]), so merely installing the plugin never raises a system dialog.
#[cfg(not(target_os = "android"))]
fn request_platform_permissions<R: Runtime>(_app: &tauri::AppHandle<R>) {}

#[cfg(target_os = "android")]
fn request_platform_permissions<R: Runtime>(app: &tauri::AppHandle<R>) {
    android::request_permissions(app);
}

fn builder<R: Runtime>() -> Builder<R> {
    Builder::new(PLUGIN_NAME).invoke_handler(tauri::generate_handler![
        commands::initialize,
        commands::status,
        commands::adapter_next,
        commands::shutdown,
        commands::begin_adapter_control,
        commands::begin_scan,
        commands::wait_scan_started,
        commands::scan_next,
        commands::begin_scan_stop,
        commands::begin_connect,
        commands::begin_auto_connect,
        commands::wait_connect,
        commands::connection_end,
        commands::begin_disconnect,
        commands::begin_discover_gatt,
        commands::begin_read_characteristic,
        commands::begin_write_characteristic,
        commands::begin_read_descriptor,
        commands::begin_write_descriptor,
        commands::begin_read_rssi,
        commands::begin_query_mtu,
        commands::begin_request_mtu,
        commands::begin_set_connection_priority,
        commands::begin_gatt_cache_refresh,
        commands::begin_bond,
        commands::begin_remove_bond,
        commands::bond_next,
        commands::begin_device_query,
        commands::adopt_peripheral,
        commands::adopt_platform,
        commands::begin_companion_association,
        commands::begin_companion_presence,
        commands::companion_presence_next,
        commands::begin_subscription,
        commands::wait_subscription_enabled,
        commands::subscription_next,
        commands::begin_disable_subscription,
        commands::wait_operation,
        commands::cancel_operation,
    ])
}

/// Releases the owner and reports native resource retirement.
///
/// Call this from the app's exit path (for example `tauri::RunEvent::Exit`) with
/// `tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(&app))`. Dropping the state
/// instead would release the owner without verifying resource-zero, which is exactly what the
/// snapshot exists to prove. A second call is a no-op that repeats the same snapshot.
pub async fn shutdown<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<ShutdownView, Failure> {
    let state = {
        use tauri::Manager as _;
        app.state::<std::sync::Arc<host::HostState>>()
            .inner()
            .clone()
    };
    state.retire().await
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
    use tauri::Manager as _;
    let state = app
        .state::<std::sync::Arc<host::HostState>>()
        .inner()
        .clone();
    commands::adapter_next_impl(&state, after, timeout_ms).await
}

/// The backend an app asks this adapter to build.
///
/// A host app passes one to [`init`]; the choice is the app's, never the plugin's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The Rust CoreBluetooth backend (macOS/iOS), `platforms/apple-rust`, built directly.
    AppleRust,
    /// In-memory double for development: no radio, not RF evidence. Only exists when the
    /// `dev-fake-backend` feature is enabled, which a real host never turns on.
    #[cfg(feature = "dev-fake-backend")]
    Fake,
}

impl Backend {
    /// Parses the value an app reads from its environment or configuration.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            // `apple`/`macos` are the spellings older configs use; there is one Apple backend.
            "apple" | "macos" | "apple-rust" | "apple_rust" | "rust" => Some(Self::AppleRust),
            #[cfg(feature = "dev-fake-backend")]
            "fake" => Some(Self::Fake),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
