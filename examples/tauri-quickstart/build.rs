fn main() {
    tauri_build::build();

    // Tauri treats a build without `custom-protocol` as development: it embeds no assets and
    // points the window at `devUrl`, so a plain `cargo build` produces a blank window. That is
    // a build-mode mistake, not a UI bug, and it is silent — so fail by name.
    if std::env::var_os("CARGO_FEATURE_CUSTOM_PROTOCOL").is_none() {
        panic!(
            "bleng-tauri-quickstart must be built with the `custom-protocol` feature (it is a default \
             feature): without it Tauri runs in dev mode, embeds `frontendDist` nowhere and \
             the window loads `devUrl` instead"
        );
    }

    // The Apple backend's Swift package brings `@rpath/libswift_Concurrency.dylib`, and only
    // the final link can add the rpath that resolves it.
    if std::env::var_os("CARGO_FEATURE_APPLE_BACKEND").is_some() {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}
