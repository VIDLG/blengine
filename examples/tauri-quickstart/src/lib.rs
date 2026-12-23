//! The BLEngine quickstart window: one process, one in-process BLE owner.
//!
//! One crate, three targets — the platform decides which entry runs.
//!
//! * **Desktop** (`src/main.rs`, binary `bleng-tauri-quickstart`): the binary parses the window's
//!   options into a `BackendChoice` and calls [`run`]. The plugin opens `Bleng` with the
//!   selected backend during setup.
//! * **Android** ([`run_mobile`], the `mobile_entry_point`): `init(BackendChoice::Android)`;
//!   the plugin registers its shipped Kotlin class before constructing the Android backend.
//! * **iOS** ([`run_mobile`]): the Rust Apple backend creates its central in this process, so the
//!   same backend selection as on desktop applies. A build without `apple-backend` falls back
//!   to the in-memory backend, which never touches a radio.
//!
//! The automated mobile lanes (scene plans, receipts) belong to `tests/consumers/tauri-bleng`;
//! this sample only opens its own window (`ui/`), never the workbench's dashboard.

use tauri_plugin_bleng::BackendChoice;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

/// The app. The desktop binary hands its `--backend`/`BLENG_DESKTOP_BACKEND` choice here; the
/// mobile entry passes `None`, because the platform decides (see [`run_mobile`]).
pub fn run(backend: Option<BackendChoice>) {
    // Diagnostics go where the platform can show them: stderr on desktop (and in the iOS console,
    // which Tauri's `log_stdout` wires up for both streams), logcat on Android, where a native
    // process has no usable stderr. The library tiers only emit records; the process installs the
    // sink. `RUST_LOG` overrides the default (`info`).
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let registry = tracing_subscriber::registry().with(filter);
    #[cfg(target_os = "android")]
    let _ = registry
        .with(tracing_android::layer("blengine").expect("logcat must be reachable"))
        .try_init();
    #[cfg(not(target_os = "android"))]
    let _ = registry
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
                .with_writer(std::io::stderr),
        )
        .try_init();

    let builder = tauri::Builder::default();

    // A second launch focuses the first window instead of assembling a second owner on the same
    // radio. The plugin has to be registered first, and it exists on desktop only.
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
        use tauri::Manager as _;
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }));

    // The plugin supplies the Android platform bridge and initializes the backend.
    #[cfg(target_os = "android")]
    let builder = {
        let _ = backend;
        builder.plugin(tauri_plugin_bleng::init(BackendChoice::Android))
    };
    // Elsewhere the plugin constructs the selected backend during setup, after the platform's
    // app object exists. The demo's default is the real radio when this build links it, otherwise
    // the in-memory backend — which lets the sample start on a machine with no Bluetooth and
    // no permission prompt. A build with neither answers the in-memory choice, so the plugin fails
    // in setup with `NotLinked` and names the feature to rebuild with.
    #[cfg(not(target_os = "android"))]
    let builder = builder.plugin(tauri_plugin_bleng::init(backend.unwrap_or(
        if cfg!(feature = "apple-backend") {
            BackendChoice::Apple
        } else {
            BackendChoice::InMemory
        },
    )));

    let app = builder
        .build(tauri::generate_context!())
        .expect("cannot build the BLEngine window");

    app.run(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            // Releasing the owner is a contract, not best-effort: bound the wait so a stalled
            // native teardown cannot hang the main thread past the plugin's own exit budget.
            let handle = app.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            tauri::async_runtime::spawn(async move {
                let _ = tx.send(tauri_plugin_bleng::shutdown(&handle).await);
            });
            match rx.recv_timeout(std::time::Duration::from_secs(10)) {
                Ok(Ok(snapshot)) => tracing::info!("resources at exit: {snapshot:?}"),
                Ok(Err(error)) => tracing::error!("the owner did not retire cleanly: {error}"),
                Err(_) => tracing::error!("the owner did not retire within 10s at exit"),
            }
        }
    });
}

/// The mobile entry point. The attribute — not the body — is what matters: it exports the
/// `start_app` symbol the platform calls, and that symbol takes no arguments, so the body only
/// hands the call to [`run`] with no backend override.
#[cfg(mobile)]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run_mobile() {
    run(None);
}
