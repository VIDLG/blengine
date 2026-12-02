//! The desktop entry: parse the window's options, then run the shared app.
//!
//! Everything else — backend assembly, the window, the exit-time release — lives in `lib.rs`, so
//! the same crate is also the mobile library.

use clap::Parser;
use tauri_plugin_bleng::Backend;

/// The BLEngine quickstart window: one process, one in-process BLE owner.
#[derive(Parser)]
#[command(name = "bleng-tauri-quickstart", version)]
struct Args {
    /// Backend to assemble.
    ///
    /// `fake` never touches a radio and is not RF evidence; `apple-rust` is the real
    /// CoreBluetooth backend. Defaults to `apple-rust` when this build links it, else to `fake`.
    #[arg(
        long,
        env = "BLENG_DESKTOP_BACKEND",
        value_name = "BACKEND",
        value_parser = parse_backend
    )]
    backend: Option<Backend>,
}

/// A backend name, parsed by the plugin so the accepted spellings have one owner.
fn parse_backend(value: &str) -> Result<Backend, String> {
    Backend::parse(value).ok_or_else(|| {
        if cfg!(feature = "dev-fake-backend") {
            "expected `fake` or `apple-rust`".to_owned()
        } else {
            "expected `apple-rust`".to_owned()
        }
    })
}

fn main() {
    let args = Args::parse();
    bleng_tauri_quickstart::run(args.backend);
}
