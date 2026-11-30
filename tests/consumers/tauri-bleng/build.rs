fn main() {
    tauri_build::build();

    // Tauri treats a build without `custom-protocol` as development: it embeds no assets and
    // points the window at `devUrl`, so a plain `cargo build` produces a window that opens
    // blank. That is a build-mode mistake, not a UI bug, and it is silent — so fail by name.
    // Mobile builds always take the same branch (the assets are packaged into the app).
    if std::env::var_os("CARGO_FEATURE_CUSTOM_PROTOCOL").is_none()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
    {
        panic!(
            "bleng-tauri must be built with the `custom-protocol` feature (it is a default \
             feature): without it Tauri runs in dev mode, embeds `frontendDist` nowhere and \
             the window loads `devUrl` instead"
        );
    }

    // One Apple backend constructor serves both hosts, so both final links carry the flags it
    // needs. `cargo:rustc-link-arg` from a library's build script cannot reach a downstream
    // binary, which is why this lives in each final-link crate.
    if std::env::var_os("CARGO_FEATURE_APPLE_BACKEND").is_some() {
        match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
            // macOS: the Swift package is linked by `bleng-host/build.rs`.
            Ok("macos") => println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift"),
            // iOS: the app's Xcode target links the same SwiftPM package, so the launcher symbol
            // is resolved when the app loads this library. A cdylib/dylib link rejects undefined
            // symbols by default, so the Rust side has to say "resolved by my loader". A typo in
            // the symbol then fails at launch instead of at link time — the price of one shared
            // constructor across two link owners.
            Ok("ios") => println!("cargo:rustc-link-arg=-Wl,-undefined,dynamic_lookup"),
            _ => {}
        }
    }
}
