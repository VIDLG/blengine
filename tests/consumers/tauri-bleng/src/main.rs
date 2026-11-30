//! BleHub desktop window (macOS first).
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

use tauri_plugin_bleng::Backend;

mod scene;

/// Exit code for a bad argument, a bad plan or a bad backend — matching the CLI.
const USAGE: i32 = 2;

const USAGE_TEXT: &str = "\
bleng-desktop-window — the BleHub desktop window

Usage:
  bleng-desktop-window [--scene <plan.json>] [--scene-out <receipt.json>]

Environment:
  BLENG_DESKTOP_BACKEND  fake | apple   (default: apple when this build links it, else fake)
";

struct Arguments {
    scene: Option<PathBuf>,
    receipt: Option<PathBuf>,
}

fn main() {
    let arguments = match parse_arguments() {
        Ok(arguments) => arguments,
        Err(detail) => {
            eprintln!("bleng-desktop-window: {detail}");
            eprintln!("{USAGE_TEXT}");
            std::process::exit(USAGE);
        }
    };
    let backend = match backend() {
        Ok(backend) => backend,
        Err(detail) => {
            eprintln!("bleng-desktop-window: {detail}");
            std::process::exit(USAGE);
        }
    };
    let plan = match &arguments.scene {
        Some(path) => match scene::read_plan(path) {
            Ok(plan) => Some(plan),
            Err(detail) => {
                eprintln!("bleng-desktop-window: {detail}");
                std::process::exit(USAGE);
            }
        },
        None => None,
    };
    let receipt = arguments
        .receipt
        .clone()
        .unwrap_or_else(|| PathBuf::from("scene-receipt.json"));

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_bleng::init(backend))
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
        .build(tauri::generate_context!())
        .expect("cannot build the BleHub window");

    app.run(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            // Releasing the owner is a contract, not best-effort: the snapshot proves the
            // platform's native resources reached zero, and a failure must be visible
            // instead of swallowed by a closed window.
            match tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(app)) {
                Ok(snapshot) => eprintln!("bleng: resources at exit: {snapshot:?}"),
                Err(error) => eprintln!("bleng: the owner did not retire cleanly: {error}"),
            }
        }
    });
}

fn parse_arguments() -> Result<Arguments, String> {
    let mut scene = None;
    let mut receipt = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--scene" => {
                scene = Some(PathBuf::from(
                    arguments
                        .next()
                        .ok_or("--scene needs a plan path".to_owned())?,
                ));
            }
            "--scene-out" => {
                receipt = Some(PathBuf::from(
                    arguments
                        .next()
                        .ok_or("--scene-out needs a receipt path".to_owned())?,
                ));
            }
            "--help" | "-h" => {
                println!("{USAGE_TEXT}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(Arguments { scene, receipt })
}

/// The backend for this build, overridable with `BLENG_DESKTOP_BACKEND=fake|apple`.
///
/// A window built without `--features apple-backend` defaults to the fake, which never
/// touches a radio and is not RF evidence.
fn backend() -> Result<Backend, String> {
    match std::env::var("BLENG_DESKTOP_BACKEND") {
        Ok(value) => Backend::parse(&value).ok_or_else(|| {
            format!("unknown BLENG_DESKTOP_BACKEND {value:?}; expected fake or apple")
        }),
        Err(_) if cfg!(feature = "apple-backend") => Ok(Backend::Apple),
        #[cfg(feature = "dev-fake-backend")]
        Err(_) => {
            eprintln!("bleng: no apple-backend linked; using the in-memory fake (not RF evidence)");
            Ok(Backend::Fake)
        }
        #[cfg(not(feature = "dev-fake-backend"))]
        Err(_) => Err(
            "no backend: build with --features apple-backend, or set BLENG_DESKTOP_BACKEND"
                .to_owned(),
        ),
    }
}
