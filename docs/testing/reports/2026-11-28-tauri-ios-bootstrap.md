# Tauri iOS: one sample crate, a real Xcode link, and an observed bootstrap

Date: 2026-11-28. Candidate: the uncommitted worktree at `377b30c8` + the desktop/mobile lane
changes. This report is evidence, not a plan change: `PLAN.md` §5.7 owns the design.

## What changed

- `examples/desktop/tauri` and `examples/tauri-mobile` were merged into **`examples/tauri`**:
  crate `bleng-tauri`, lib `bleng_tauri_lib` (`staticlib` + `cdylib` + `rlib`), desktop bin
  `bleng-desktop-window`, one `tauri.conf.json`, one capability, one scene directory. Desktop
  entry `src/main.rs`; mobile entry `src/lib.rs::run()`.
- **Names that claimed a platform were corrected**: the app identifier is
  `dev.bleng.workbench` (it ships on a phone), the shared SwiftPM package is
  `BlengAppleLauncher` with the `@_cdecl` symbol `bleng_apple_launch_backend` (iOS links it too),
  and the plugin's non-deferred module is `assembled.rs` (the path is "the host builds its own
  backend", not "desktop"). The desktop-only names stay: the window binary
  `bleng-desktop-window` and the CLI agent's launchd label `dev.bleng.desktop`.
- The directory is `examples/tauri`, not `examples/desktop/tauri`: the crate targets macOS, iOS
  and Android, so it names the framework and not a platform.
- `crates/bleng-host/apple-launcher` declares `.iOS(.v16)` as well as `.macOS(.v13)`;
  `crates/bleng-host/build.rs` returns early on iOS (the app's Xcode project links the same
  SwiftPM package, Rust only declares the `@_cdecl` symbol), and `mod apple` is
  `any(macos, ios)`.
- `tools/tauri_mobile/ios_apple_link.py` grew a fourth part: the app's deployment target is
  raised to iOS 16.0. `tools/tauri_mobile/ios_bootstrap.py` is new (read the receipt back);
  `pixi run just desktop::tauri-ios-bootstrap` wraps it.
- `examples/tauri/src/lib.rs` reports through `record()`: `bootstrap=installed|error …` after the
  owner is delivered, and `adapter=<state>` for each distinct answer the plugin fans out on
  `bleng://adapter`. Lines go to a file only when `BLENG_BOOTSTRAP_RECEIPT` names one.

## Commands and results

```text
cargo test --manifest-path examples/tauri/Cargo.toml
  17 passed, 1 ignored (3 suites)

BLEHUB_APPLE_UNIFFI_PACKAGE_PATH=…/.work/staged/apple-production-bindings \
  cargo test --manifest-path examples/tauri/Cargo.toml --features apple-backend --lib
  4 passed — the_real_apple_backend_is_built_through_the_desktop_provider_seam … ok

cargo build --manifest-path examples/tauri/Cargo.toml \
  --target aarch64-apple-ios-sim --lib --features apple-backend
  Finished in 47.73 s; one warning: `-undefined dynamic_lookup` is deprecated on iOS-simulator
  (the flag is still what makes a shared Swift constructor linkable; see build.rs)

cd examples/tauri && cargo tauri ios build --debug --target aarch64-sim --no-sign \
  --features apple-backend --config '{"build":{"beforeBuildCommand":"true"}}'
  Finished 1 iOS Bundle at gen/apple/build/arm64-sim/BleHub.app; zero deployment-target warnings
  after the 16.0 patch

xcrun simctl install <iPhone 17 Pro> BleHub.app
SIMCTL_CHILD_BLENG_BOOTSTRAP_RECEIPT=Documents/bleng-bootstrap.txt xcrun simctl launch …
  bleng: bootstrap=installed

pixi run just desktop::tauri-ios-bootstrap
  ios_bootstrap=installed adapter=unavailable device=633606C2-89B2-4707-9CF7-2FEF326D7100 app=dev.bleng.workbench
  app=dev.bleng.workbench

# the app's own stderr is in the unified log (not on `simctl --console`):
xcrun simctl spawn <device> log show --last 5m --predicate 'process == "BleHub"' | rg bleng:
  [stderr] bleng: bootstrap=installed
  CoreBluetooth: API MISUSE: <CBCentralManager: …> has no restore identifier but the delegate
    implements the centralManager:willRestoreState: method. Restoring will not be supported
  CoreBluetooth: XPC connection invalid

pixi run python -m unittest tools.tests.tauri_mobile.test_ios_apple_link \
  tools.tests.tauri_mobile.test_ios_bootstrap
  9 passed
```

### The desktop lane still answers after the merge

```text
pixi run just desktop::app-build       built examples/tauri (UI embedded, window-verify passes)
pixi run just desktop::window-verify   verified embedded frontend (2 script, 2 style assets)
pixi run just desktop::scenes          11/11 scenes passed (scan, scan-filter, cancel-connect, gatt,
                                       io, io-hex, notify, descriptor, link-facts, bonds, adapter)
pixi run just desktop::test            82 passed, 1 ignored (11 suites)
pixi run just desktop::plugin-test     15 passed
pixi run just desktop::plugin-lint     clean
cargo clippy --manifest-path examples/tauri/Cargo.toml --all-targets -- -D warnings   clean
cargo fmt / ruff / just --fmt --check  clean
```

## Three failures worth keeping

### 1. A SwiftPM manifest that only reads the environment hangs Xcode

First symptom: `cargo tauri ios build` printed nothing after
`Updated CFBundleVersion in …/Info.plist` for 11 minutes. `xcodebuild` runs with `-quiet`, so
the log stayed silent; `ps` showed `xcodebuild` at 0% CPU and a child
`apple-launcher-manifest` at **45% CPU sustained**.

`sample` of that child showed the hot frame as `_assertionFailure` inside libswiftCore — our
`Package.swift` `guard let uniffiPackagePath = ProcessInfo…environment[...] else { fatalError }`.
Its environment (from `ps eww`) contained `TAURI_*` and `CARGO_TARGET_DIR` but **not**
`BLEHUB_APPLE_UNIFFI_PACKAGE_PATH`: the Tauri/Xcode path does not forward the caller's variable
to manifest evaluation. Reproduced in isolation:

```text
timeout 20 swift package dump-package --package-path crates/bleng-host/apple-launcher   # no env
  exit=124 (hang)
same command with BLEHUB_APPLE_UNIFFI_PACKAGE_PATH set
  exit=0
```

Repeated interrupted builds had left four such manifests spinning at 45% CPU each — that is why
*everything* on the machine felt slow afterwards, not only the iOS build. They were killed.

Fix, in both manifests (`crates/bleng-host/apple-launcher/Package.swift`,
`platforms/apple/Package.swift`): the environment wins when it names an existing package,
otherwise the repository's staging directory is used, relative to the manifest's package
directory (`../../../.work/staged/apple-production-bindings` and
`../../.work/staged/apple-production-bindings`). `fatalError` is gone: a missing local package
path now fails in milliseconds with the path named, which is the diagnostic the hang was hiding.

After the fix the same build finished in about a minute, and
`xcodebuild -resolvePackageDependencies` resolves without the variable at all.

### 2. Linking iOS 16 objects into an iOS 15 target

Tauri's template declares `deploymentTarget.iOS: 15.0`; `platforms/apple` and the launcher
package are `.iOS(.v16)`. The link succeeded with four warnings
(`object file … was built for newer 'iOS-simulator' version (16.0) than being linked (15.0)`),
which is both noise and a false minimum-OS claim for the bundle. `ios_apple_link.py` now owns
that line: it raises the target to 16.0 (idempotent, anchor-checked, and it leaves a newer
value alone — 5 unit tests).

## What is proven

- The merged crate is one workspace with three targets; the host test suite and the real Apple
  seam test pass.
- An iOS simulator app links the local SwiftPM package (`BlengAppleLauncher` → `BleHubApple` →
  `BleHubUniFfi` bindings) and the Rust `libapp.a`, produces `BleHub.app`, installs, launches,
  and loads its WebView.
- At launch, `run()`'s `setup` calls `install_apple_owner`: `provider::backend(Apple)` builds the
  Swift `AppleBleBackend`, `Host::assemble_with` assembles one owner, and
  `deliver_backend` hands it to the deferred plugin — recorded as `bootstrap=installed`.
- The supervisor's adapter lane is open (`begin_observe_adapter` succeeded; the plugin's pump is
  waiting), and the receipt would record `adapter=<state>` the moment the platform answered.

### 3. The simulator answers nothing at the BLE layer (platform fact, not a defect)

The simulator's own log says why no further state ever arrives:

```text
CoreBluetooth: XPC connection invalid
CoreBluetooth: API MISUSE: <CBCentralManager: …> has no restore identifier but the delegate
  implements the centralManager:willRestoreState: method. Restoring will not be supported
```

There is no `bluetoothd` in the simulator, so `CBCentralManager` never delivers a state update.
The receipt's `adapter=` line is therefore the backend's **assembly** answer (`Host::start` asks
it before the owner is delivered), which is `unavailable` — not a missing line, and not an
invented `unsupported`. The restore-identifier line is the known companion of the earlier
decision to pass `CBCentralManagerOptionRestoreIdentifierKey` only when the bundle declares
`bluetooth-central` (passing it otherwise makes CoreBluetooth abort); an `@objc` delegate method
cannot be omitted conditionally, so the warning is unavoidable until the delegate is split. It is
a log line, not a behaviour change.

One documentation claim was corrected by this run: iOS **does** route app stderr to the unified log
(`[stderr] bleng: …`), it is only `simctl launch --console` that receives nothing. The receipt
remains because it is a stable machine-readable channel, not because the log has no copy.

## What is not proven

- **Any radio behaviour through Tauri.** The iOS simulator has no Bluetooth; the platform never
  even reports a state. This is not a Tauri defect and not an RN result — it is the simulator
  boundary.
- Android's platform bootstrap: the generated project builds, installs and launches, but no
  Kotlin code calls `install_owner`, so nothing there is evidence yet.
- The adapter receipt line itself: no run on this machine has produced one.

## Next

1. Android: Kotlin `install_owner` caller (UniFFI ticket → `deliver_backend`) + manifest
   permissions, then the same receipt shape over `logcat`.
2. iOS on a physical iPhone: needs a signing identity (human), then one scan/connect/read.
3. Desktop gates re-run after the merge: `desktop::app-build`, `window-verify`, `scenes`,
   `scenes-radio`, `mobile-test`.
