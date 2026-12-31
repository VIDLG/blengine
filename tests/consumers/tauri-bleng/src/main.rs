//! BLEngine desktop window (macOS first).
//!
//! One process: the webview renders `frontends/dashboard` and the plugin owns the BLE session
//! in-process, so there is no daemon to start, no socket to find and no token to pass.
//! Every other carrier (`bleng-desktop serve` over a Unix socket, stdio or loopback HTTP) speaks
//! the same typed protocol to the same dispatch.
//!
//! `--scene <plan.json>` runs a host-owned scene against the window's pinned `data-testid`
//! surface instead of waiting for a person: see [`scene`]. With the fake backend that is
//! fully automatic (no radio, no permission prompt); the receipt is the evidence.

use std::path::PathBuf;

use clap::{CommandFactory, Parser};

use tauri_plugin_bleng::BackendChoice;

mod scene;

/// The desktop workbench: the dashboard window, plus the host-owned scene lane.
#[derive(Parser)]
#[command(name = "bleng-desktop-window", version)]
struct Args {
    /// Run this plan against the window's pinned surface instead of waiting for a person.
    #[arg(long, value_name = "PLAN")]
    scene: Option<PathBuf>,

    /// Where the scene writes its receipt (default: `scene-receipt.json`).
    #[arg(long = "scene-out", value_name = "RECEIPT", requires = "scene")]
    receipt: Option<PathBuf>,

    /// Owner to build.
    ///
    /// `apple` is the real CoreBluetooth backend (`apple`/`macos`/`rust` are accepted
    /// spellings); `fake` is the in-memory owner, which never touches a radio and is not RF
    /// evidence. Defaults to `apple` when this build links it, else to `fake`.
    #[arg(
        long,
        env = "BLENG_DESKTOP_BACKEND",
        value_name = "BACKEND",
        value_parser = BackendChoice::parse
    )]
    backend: Option<BackendChoice>,
}

fn main() {
    bleng_tauri_lib::init_logging();
    let args = Args::parse();

    // The plan is read before the window exists, so a bad plan is a usage error (exit 2) rather
    // than a window that opens and then fails. It is read before the backend is resolved too, so
    // an invalid invocation reports only the thing that is wrong with it.
    let plan = args.scene.as_ref().map(|path| {
        scene::read_plan(path).unwrap_or_else(|detail| {
            Args::command()
                .error(clap::error::ErrorKind::ValueValidation, detail)
                .exit()
        })
    });
    let receipt = args
        .receipt
        .unwrap_or_else(|| PathBuf::from("scene-receipt.json"));

    let builder = tauri::Builder::default();

    // An interactive launch is single-instance: a second click focuses the window that already owns
    // the radio. A `--scene` run never registers it, because the plugin's second instance exits 0
    // *before* `run()` happens — a scene launch colliding with a live instance would then look
    // like a pass with no receipt, which is exactly the false pass the lanes must not have. The
    // scene lane runs one plan at a time by construction.
    #[cfg(desktop)]
    let builder = if args.scene.is_some() {
        builder
    } else {
        builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            use tauri::Manager as _;
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
    };

    // The build decides the default; an explicit choice (flag, or the same option through
    // `BLENG_DESKTOP_BACKEND`) always wins. A build with no backend at all stops the process in
    // setup — a window that cannot answer one BLE command is not a workbench.
    let choice = bleng_tauri_lib::launch_choice(args.backend)
        .unwrap_or_else(|error| panic!("cannot resolve the owner: {error}"));

    let app = builder
        .plugin(tauri_plugin_bleng::init(choice))
        .setup(move |app| {
            if let Some(plan) = plan {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let code = scene::run(&handle, &plan, &receipt).await;
                    // The receipt is written before this, and `shutdown` already ran
                    // inside the scene; the exit hook's second call is a no-op.
                    handle.exit(code);
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!());
    bleng_tauri_lib::record_bootstrap(&app);
    let app = app.expect("cannot build the BLEngine window");

    app.run(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            // Releasing the owner is a contract, not best-effort: bound the wait so a stalled
            // native teardown cannot hang the main thread past the plugin's own exit budget.
            match tauri::async_runtime::block_on(async {
                tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    tauri_plugin_bleng::shutdown(app),
                )
                .await
            }) {
                Ok(Ok(snapshot)) => tracing::info!("resources at exit: {snapshot:?}"),
                Ok(Err(error)) => tracing::error!("the owner did not retire cleanly: {error}"),
                Err(_) => tracing::error!("the owner did not retire within 10s at exit"),
            }
        }
    });
}
