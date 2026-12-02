fn main() {
    tauri_build::build();

    // `tauri::is_dev()` is defined as `!cfg!(feature = "custom-protocol")`, so a plain
    // `cargo build` produces a development build of an app that ships only as a bundle. That is a
    // build-mode mistake, not a UI bug, and it is invisible (this app configures no `devUrl`, so
    // nothing announces the mode) — so fail by name. Mobile builds always take the same branch
    // (the assets are packaged into the app), which is why this guard is macOS only.
    if std::env::var_os("CARGO_FEATURE_CUSTOM_PROTOCOL").is_none()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
    {
        panic!(
            "bleng-tauri-quickstart must be built with the `custom-protocol` feature (it is a \
             default feature): without it `tauri::is_dev()` is true, which is not the production \
             shape this app ships as"
        );
    }
}
