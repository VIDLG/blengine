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
}
