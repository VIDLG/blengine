//! The desktop entry: parse the window's options, then run the shared app.
//!
//! Everything else — the owner choice, the window, the exit-time release — lives in `lib.rs`, so
//! the same crate is also the mobile library.

use clap::Parser;

use tauri_plugin_bleng::BackendChoice;

/// The BLEngine quickstart window: one process, one in-process BLE owner.
#[derive(Parser)]
#[command(name = "bleng-tauri-quickstart", version)]
struct Args {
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
    let args = Args::parse();
    bleng_tauri_quickstart::run(args.backend);
}
