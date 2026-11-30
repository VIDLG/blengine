// swift-tools-version: 5.9
import Foundation
import PackageDescription

// The Apple **host assembly** package: the `@_cdecl` entry a Rust host process calls to obtain the
// production `AppleBleBackend` (from `../apple`). It is deliberately a *separate* SwiftPM package
// next to the backend instead of a target inside it:
//
// * `platforms/apple` is the platform image that ships in the mobile App, and a host-only
//   `@_cdecl` entry has no business in a shipped platform image;
// * a package cannot nest inside another package, and this one depends on `BleHubApple`, so
//   putting the target inside that package would be a package depending on itself;
// * it must not live in `examples/` or `tests/`: `crates/bleng-host/build.rs` is what runs
//   `swift build`, and a library never builds a sample or a test host.
//
// The same package serves iOS: the macOS host links it from `build.rs`, while the iOS app links
// it from its Xcode project (Cargo cannot cross-build for an iOS destination here).
//
// The UniFFI package is a build input, not a checkout dependency: the staging recipe decides
// which flavour is installed, and the launcher's contract is the **bindings-only** flavour.
//
// Two ways to name it, and both must stay quiet when the other one is in use:
//
// * `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` — what `bleng-host/build.rs` sets for the macOS
//   `swift build`. Absolute, validated by the caller.
// * the repository's staging directory, relative to this package — because Xcode evaluates
//   manifests through `cargo tauri ios build` **without the caller's environment** (the same
//   manifest sees `CARGO_TARGET_DIR` and `TAURI_*` but not `BLEHUB_*`). A manifest that only
//   reads the environment therefore cannot be resolved by Xcode. `../apple/Package.swift`
//   names the same directory, and both literals must resolve to one package: two of them make
//   SwiftPM resolve the bindings twice, one of them stale, which aborts at run time with
//   `UniFFI API checksum mismatch` (`tools/test_desktop_apple_link.py` pins the agreement).
//
// Never call `fatalError` here. With no path the manifest assertion fires inside SwiftPM's
// captured output and the manifest process spins at ~45% CPU instead of reporting; a missing
// local package path, by contrast, fails in milliseconds with the path named.
let environmentPath = ProcessInfo.processInfo.environment["BLEHUB_APPLE_UNIFFI_PACKAGE_PATH"]
let stagedPath = "../../.work/staged/apple-production-bindings"
let uniffiPackagePath: String = environmentPath.flatMap { path in
  FileManager.default.fileExists(atPath: path + "/Package.swift") ? path : nil
} ?? stagedPath

let package = Package(
  name: "BlengAppleLauncher",
  platforms: [
    // One launcher for both hosts: macOS links it through `bleng-host/build.rs`; iOS links the
    // same product from the app's Xcode project (Cargo cannot build a SwiftPM package for an iOS
    // destination). The Swift source is platform-neutral on purpose.
    .macOS(.v13),
    .iOS(.v16),
  ],
  products: [
    .library(name: "BlengAppleLauncher", targets: ["BlengAppleLauncher"]),
  ],
  dependencies: [
    .package(name: "BleHubUniFfiPackage", path: uniffiPackagePath),
    .package(name: "BleHubApple", path: "../apple"),
  ],
  targets: [
    .target(
      name: "BlengAppleLauncher",
      dependencies: [
        .product(name: "BleHubUniFfi", package: "BleHubUniFfiPackage"),
        .product(name: "BleHubApple", package: "BleHubApple"),
      ]
    ),
  ]
)
