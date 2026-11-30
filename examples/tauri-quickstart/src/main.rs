//! The BleHub dashboard in a Tauri window — the smallest app that uses the plugin.
//!
//! This is the usage demo, not the test host: the automated workbench lives in
//! `tests/consumers/tauri-bleng` and owns the scene plans. One process here: the webview
//! renders `frontends/dashboard` and the plugin owns the BLE session in-process, so there
//! is no daemon to start, no socket to find and no token to pass.
//!
//! For the same surface over a Unix socket, stdio or loopback HTTP, see
//! `examples/desktop/cli` (`bleng-desktop serve`).

use tauri_plugin_bleng::Backend;

/// Exit code for a bad argument or a bad backend — matching the CLI.
const USAGE: i32 = 2;

const USAGE_TEXT: &str = "\
bleng-tauri-quickstart — the BleHub dashboard in a Tauri window

Usage:
  bleng-tauri-quickstart [--help]

Environment:
  BLENG_DESKTOP_BACKEND  fake | apple   (default: apple when this build links it, else fake)
";

fn main() {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--help" | "-h") => {
            println!("{USAGE_TEXT}");
            return;
        }
        Some(other) => {
            eprintln!("bleng-tauri-quickstart: unknown argument {other:?}");
            eprintln!("{USAGE_TEXT}");
            std::process::exit(USAGE);
        }
    }

    let backend = match backend() {
        Ok(backend) => backend,
        Err(detail) => {
            eprintln!("bleng-tauri-quickstart: {detail}");
            eprintln!("{USAGE_TEXT}");
            std::process::exit(USAGE);
        }
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_bleng::init(backend))
        .build(tauri::generate_context!())
        .expect("cannot build the BleHub window");

    app.run(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            // Releasing the owner is a contract, not best-effort: the snapshot proves the
            // native resources reached zero, and a failure must be visible instead of
            // swallowed by a closed window.
            match tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(app)) {
                Ok(snapshot) => eprintln!("bleng: resources at exit: {snapshot:?}"),
                Err(error) => eprintln!("bleng: the owner did not retire cleanly: {error}"),
            }
        }
    });
}

/// The backend for this build, overridable with `BLENG_DESKTOP_BACKEND=fake|apple`.
///
/// A build without `--features apple-backend` defaults to the fake, which never touches a
/// radio and is not RF evidence.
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
