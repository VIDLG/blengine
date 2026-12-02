//! The BLEngine quickstart window: one process, one in-process BLE owner.
//!
//! One crate, three targets — the platform decides which entry runs.
//!
//! * **Desktop** (`src/main.rs`, binary `bleng-tauri-quickstart`): the binary parses the window's
//!   options and calls [`run`]; the plugin assembles the backend during its own setup.
//! * **Android** ([`run_mobile`], the `mobile_entry_point`): the platform owns the BLE stack, so
//!   the plugin is installed deferred and assembles the Rust Android backend itself during setup.
//! * **iOS** ([`run_mobile`]): the Rust Apple backend creates its central in this process, so the
//!   same assembly the desktop window uses applies. A build without `apple-rust-backend` falls
//!   back to the in-memory backend, which never touches a radio.
//!
//! The automated mobile lanes (scene plans, receipts) belong to `tests/consumers/tauri-bleng`;
//! this sample only opens its own window (`ui/`), never the workbench's dashboard.

use tauri_plugin_bleng::Backend;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

/// The app. The desktop binary hands its parsed backend choice here; the mobile entry passes
/// `None`, because the platform decides (see [`run_mobile`]).
pub fn run(backend: Option<Backend>) {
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

    // Android's platform half is the plugin's: it is registered from Rust and assembles the Rust
    // Android backend during its own setup, so there is no backend for this app to choose.
    #[cfg(target_os = "android")]
    let builder = {
        let _ = backend;
        builder.plugin(tauri_plugin_bleng::init_deferred())
    };
    // The build decides the default; an explicit choice (flag, or the same option through
    // `BLENG_DESKTOP_BACKEND`) always wins.
    #[cfg(not(target_os = "android"))]
    let builder = {
        let backend = match backend {
            Some(backend) => backend,
            None if cfg!(feature = "apple-rust-backend") => Backend::AppleRust,
            #[cfg(feature = "dev-fake-backend")]
            None => {
                tracing::warn!(
                    "no apple-rust-backend linked; using the in-memory fake (not RF evidence)"
                );
                Backend::Fake
            }
            #[cfg(not(feature = "dev-fake-backend"))]
            None => {
                eprintln!(
                    "bleng-tauri-quickstart: no backend: build with \
                     `--features apple-rust-backend`, or pass `--backend`"
                );
                std::process::exit(2);
            }
        };
        builder.plugin(tauri_plugin_bleng::init(backend))
    };

    let app = builder
        .build(tauri::generate_context!())
        .expect("cannot build the BLEngine window");

    app.run(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            // Releasing the owner is a contract, not best-effort: the snapshot proves the
            // native resources reached zero, and a failure must be visible instead of
            // swallowed by a closed window.
            match tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(app)) {
                Ok(snapshot) => tracing::info!("resources at exit: {snapshot:?}"),
                Err(error) => tracing::error!("the owner did not retire cleanly: {error}"),
            }
        }
    });
}

/// The mobile entry point. The attribute — not the body — is what matters: it exports the
/// `start_app` symbol the platform calls, and that symbol takes no arguments, so the body only
/// hands the call to [`run`] with no backend choice.
#[cfg(mobile)]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run_mobile() {
    run(None);
}
