//! Build glue for the macOS `apple-backend` feature.
//!
//! This script is a no-op for every normal build. Only when the `apple-backend`
//! feature is enabled does it build the Apple host assembly package
//! (`platforms/apple-host/`), which depends on `platforms/apple`, and
//! emit link directives for the production `AppleBleBackend`. It deliberately uses only
//! `std` so that ordinary builds never depend on a Swift toolchain.
//!
//! `apple-backend` requires:
//! - a macOS target and a Swift toolchain (`swift` on `PATH`), and
//! - `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` pointing at the **bindings-only** Apple UniFFI
//!   package (`…-bindings`, produced by the Apple staging recipe). The static package
//!   embeds its own copy of `blehub`, and linking it into a Rust process that already
//!   links `blehub` duplicates every uniffi symbol; this script refuses it.
//!
//! The launcher symbol lives in its own `platforms/apple-host/` package, not inside
//! `platforms/apple`: that package is also built into the mobile App, a host-side `@_cdecl`
//! entry does not belong to the platform image, and a SwiftPM package cannot nest inside the
//! package it depends on. It must not live in `examples/` or `tests/` either, because this
//! library's build script is what runs `swift build` — a library never builds a sample or a
//! test host. The iOS app links the same package deliberately, from its own Xcode project.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=BLEHUB_APPLE_UNIFFI_PACKAGE_PATH");
    println!("cargo:rerun-if-env-changed=BLENG_DESKTOP_APPLE_SWIFT_CONFIGURATION");

    if std::env::var_os("CARGO_FEATURE_APPLE_BACKEND").is_none() {
        return;
    }
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {}
        // iOS: the app's Xcode project links the same SwiftPM package (Cargo cannot build a
        // SwiftPM package for an iOS destination), so this script emits no link flags and the
        // `@_cdecl` symbol is resolved by the app. Emitting nothing is the honest answer; the
        // app's link is where a missing package shows up.
        Ok("ios") => return,
        _ => panic!("the `apple-backend` feature only supports macOS and iOS targets"),
    }
    if std::env::var_os("BLEHUB_APPLE_UNIFFI_PACKAGE_PATH").is_none() {
        // No staging package: type-checking still works, but the launcher symbol will
        // be missing at link time. Fail loudly rather than emit misleading flags.
        println!(
            "cargo:warning=apple-backend: BLEHUB_APPLE_UNIFFI_PACKAGE_PATH is not set; \
             the Apple launcher will be missing at link time (run the Apple staging recipe first)"
        );
        return;
    }

    let package_path =
        PathBuf::from(std::env::var("BLEHUB_APPLE_UNIFFI_PACKAGE_PATH").expect("checked above"));
    // Build scripts run from the crate directory, so a relative path would silently
    // resolve somewhere else.
    if !package_path.is_absolute() {
        panic!(
            "apple-backend: BLEHUB_APPLE_UNIFFI_PACKAGE_PATH must be an absolute path \
             (got {}); build scripts do not run from the repository root",
            package_path.display()
        );
    }
    // Re-staging the package rewrites the Swift bindings *and* their UniFFI checksum, while this
    // script only sees an unchanged env value. Without this, the Swift half of the launcher stays
    // cached from the previous staging and the binary aborts at run time with
    // `UniFFI API checksum mismatch` — a stale artifact that type-checks and links happily.
    println!("cargo:rerun-if-changed={}", package_path.display());
    // The static flavour ships `libblehub_uniffi.a`, which contains a second copy of
    // `blehub` and its UniFFI registry. This process already links `blehub`, so the link
    // would define every `uniffi_*` symbol twice: the linker keeps one of each and the
    // two ticket registries can disagree, which breaks the backend handoff. Refuse the
    // wrong package instead of producing a binary that only looks linked.
    if package_path.join("BleHubUniFfiNative.xcframework").exists() {
        panic!(
            "apple-backend: {} is the static-archive UniFFI package; it embeds its own \
             copy of `blehub` and would duplicate every uniffi symbol (two ticket \
             registries). Point BLEHUB_APPLE_UNIFFI_PACKAGE_PATH at the bindings-only \
             package instead (`…-bindings`), staged by \
             `python -m tools.apple.package_uniffi`.",
            package_path.display()
        );
    }

    let package_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../platforms/apple-host");
    let configuration = std::env::var("BLENG_DESKTOP_APPLE_SWIFT_CONFIGURATION")
        .unwrap_or_else(|_| "debug".to_owned());

    // SwiftPM reads BLEHUB_APPLE_UNIFFI_PACKAGE_PATH from this process environment.
    let status = Command::new("swift")
        .arg("build")
        .arg("--package-path")
        .arg(&package_dir)
        .arg("-c")
        .arg(&configuration)
        .status()
        .expect("failed to run `swift build`; a Swift toolchain is required for `apple-backend`");
    if !status.success() {
        panic!("`swift build` for the apple-host package failed");
    }

    let build_dir = package_dir.join(".build").join(&configuration);
    println!("cargo:rustc-link-search=native={}", build_dir.display());
    // SwiftPM merges the launcher, the Apple backend and the UniFFI bindings into this
    // one archive, so there is no separate `-lBleHubApple` to link.
    println!("cargo:rustc-link-lib=static=BlengAppleLauncher");

    // The Swift runtime ships with the macOS SDK; link against the system copies.
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-lib=dylib=swiftCore");
    println!("cargo:rustc-link-lib=dylib=swift_Concurrency");
    println!("cargo:rustc-link-lib=dylib=swift_StringProcessing");

    // `libswift_Concurrency` is the one Swift runtime dylib whose install name is
    // `@rpath/libswift_Concurrency.dylib` (the others are absolute `/usr/lib/swift/…`
    // paths resolved from the dyld shared cache). Without an `LC_RPATH` the binary
    // aborts at launch with `Library not loaded: @rpath/libswift_Concurrency.dylib`;
    // Xcode adds this rpath to Swift binaries for the same reason. `rustc-link-arg`
    // only reaches this package's own tests, so every final binary crate states it too
    // (`examples/desktop/cli/build.rs`, `examples/tauri-quickstart/build.rs` and `tests/consumers/tauri-bleng/build.rs`).
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}
