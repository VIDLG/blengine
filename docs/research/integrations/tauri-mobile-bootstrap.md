# Tauri mobile bootstrap: from a platform BLE stack to a delivered Bleng owner

Status: **the Rust seam and the iOS assembly are implemented and measured (2026-11-28); the
Android platform caller is the remaining slice.** Architecture source: `PLAN.md` §5.7; adapter
comparison: [`tauri-and-react-native-adapters.md`](tauri-and-react-native-adapters.md).

## Why there is a deferred path at all

`tauri_plugin_bleng::init(Backend)` assembles an owner during the plugin's `setup` hook. That works
on a Mac, where the plugin itself can name and link a backend (`fake`, `apple`). It cannot work on a
phone:

- iOS: CoreBluetooth requires a `CBCentralManager` created in the app's own process, with the app's
  `Info.plist` usage strings. The plugin's `setup` runs before the app's own Swift code has done that.
- Android: the app's `BluetoothManager`, its runtime permission results and its `Activity` lifetime
  decide when a radio may be used at all.

So the plugin has a second entry point: `init_deferred()` installs an empty owner state, every
command **waits** on it instead of failing (a page that loads before the platform callback is
fine), and the app delivers an owner when it has one. Nothing else differs — same commands, same
`Channel`s, same two global topics, same `guest-js`.

## The whole Rust side (implemented)

`tests/consumers/tauri-bleng/src/lib.rs`:

```rust
pub fn install_owner<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    backend: Arc<dyn BleBackend>,
    backend_label: &str, // "apple" or "android": the recovery identity, never a UI string
) -> Result<(), Box<dyn std::error::Error>> {
    let host = tauri::async_runtime::block_on(Host::assemble_with(backend, backend_label))?;
    tauri_plugin_bleng::deliver_backend(app, host)
}
```

`Host::assemble_with` is the mobile seam of `crates/bleng-host`: the caller supplies the backend, so
platform ownership stays where the platform requires it. Everything after that — supervisor,
recovery policy, resource-zero shutdown — is the desktop path unchanged.

Delivery is one-shot by construction: the plugin refuses a second delivery (`owner_active`) and
refuses one after shutdown (`closed`). That is deliberate — a duplicated platform callback must be
a visible error, not two owners on one radio. Tests (`tests/consumers/tauri-bleng/src/lib_tests.rs`) pin all
three cases; `pixi run just tauri::workbench-test` runs them on the host with the fake backend.

## Desktop/mobile reuse: one constructor, two moments

The mobile lane does not get its own way of building a radio. `bleng_host::provider::backend(
BackendChoice::Apple)` is the one Apple constructor, and both hosts call it:

| Host | Code | When |
|---|---|---|
| Desktop (`tests/consumers/tauri-bleng`, bin `bleng-desktop-window`) | `Host::assemble(BackendChoice::Apple)` → `provider::backend` → `apple::backend()` (Swift launcher, `build.rs`) | at start-up |
| Tauri mobile (this sample) | `install_apple_owner` → `provider::backend(Apple)` → `Host::assemble_with` → `deliver_backend` | when the platform delivers |

So "deferred" is the only difference: the same provider, the same launcher, the same supervisor path,
and the same one-line Swift rpath contract in the final link (`tests/consumers/tauri-bleng/build.rs` mirrors
`examples/desktop/cli/build.rs`). A fix to the Apple link cannot land on one lane and miss the
other.

Measured, not asserted in prose:

```text
BLEHUB_APPLE_UNIFFI_PACKAGE_PATH=<abs>/.work/staged/apple-production-bindings \
  cargo test --manifest-path tests/consumers/tauri-bleng/Cargo.toml --features apple-backend
# the_real_apple_backend_is_built_through_the_desktop_provider_seam … ok   (4 passed)
```

That test builds a **real** adapter (asserts `PoweredOn`) and retires it with `callbacks: 0`.

**Two apps, one crate each, three targets in the workbench.** The former `examples/desktop/tauri`
and `examples/tauri-quickstart-mobile` were merged on 2026-11-28, then split on 2026-11-29 into:

- `tests/consumers/tauri-bleng` (crate `bleng-tauri`, lib `bleng_tauri_lib`, desktop bin
  `bleng-desktop-window`): the automated **workbench**. One crate, three targets; the entry
  differs (`src/main.rs` vs `src/lib.rs` `run()`), the construction seam does not. It owns the
  scene executor, the mobile shells and `scenes/`.
- `examples/tauri-quickstart` (crate `bleng-tauri-quickstart`, bin `bleng-tauri-quickstart`): the desktop **usage demo**,
  with no scene apparatus.

Both use the same `tauri.conf.json` shape, capability set and plugin.

## iOS: what is actually wired

Nothing on iOS needs a second Swift bootstrap file. The app target links the SwiftPM package
`platforms/apple-host` (which depends on `platforms/apple` and the staged UniFFI
bindings), Rust only declares the `@_cdecl` symbol, and `run()`'s `setup` calls
`install_apple_owner` at launch:

```sh
cargo tauri ios init --ci --skip-targets-install
pixi run python -m tools.tauri_mobile.ios_apple_link      # packages + dependency + plist + iOS 16
(cd gen/apple && xcodegen generate --spec project.yml)    # Tauri does not re-run this
BLEHUB_APPLE_UNIFFI_PACKAGE_PATH=… cargo tauri ios build \
  --debug --target aarch64-sim --no-sign --features apple-backend \
  --config '{"build":{"beforeBuildCommand":"true"}}'
pixi run just tauri::ios-bootstrap                # installs, launches, reads the receipt
# ios_bootstrap=installed device=<udid> app=dev.blengine.workbench
```

`ios_apple_link.py` is a re-runnable patch over the generated `project.yml`: local package, target
dependency, the two Bluetooth usage strings, and the app's deployment target raised to 16.0 (Tauri's
template starts at 15.0 while the packages are `.iOS(.v16)`).

### Two traps, both measured

- **SwiftPM manifest evaluation does not see the caller's environment** under
  `cargo tauri ios build`: the manifest gets `TAURI_*` and `CARGO_TARGET_DIR`, not
  `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH`. So both manifests (`platforms/apple-host/Package.swift`,
  `platforms/apple/Package.swift`) prefer the variable when it exists and otherwise use the
  repository's staging path, relative to their own package directory.
- **Never `fatalError` in `Package.swift`.** With the variable missing, the manifest assertion fired
  inside SwiftPM's captured output and the manifest process spun at ~45% CPU for 10+ minutes
  (`sample` showed `_assertionFailure` as the hot frame) instead of reporting. A missing local
  package path, by contrast, fails in milliseconds and names itself.
- `xcodebuild` runs with `-quiet`, so a cold Swift compile looks like silence. Once the package graph
  resolves, a full simulator build is about a minute.

### How the bootstrap is observed

The app records two facts, one line each, in a file when `BLENG_BOOTSTRAP_RECEIPT` names one
(`simctl` passes `SIMCTL_CHILD_*` without the prefix); an ordinary launch writes nothing:

- `bootstrap=installed|error …` — `setup` assembled the Apple backend and delivered the owner;
- `adapter=<state>` — each distinct answer the plugin fanned out on `bleng://adapter`.

The file is a convenience, not the only channel: iOS **does** put the app's stderr in the unified
log (`xcrun simctl spawn <device> log show --predicate 'process == "BleHub"'` shows
`[stderr] bleng: …`), but `simctl launch --console` receives nothing and the log line needs a
predicate. `tools/tauri_mobile/ios_bootstrap.py` reads the receipt (install, launch, wait).

**Measured on the simulator (2026-11-28):** `ios_bootstrap=installed adapter=unavailable`. The
bootstrap is real; the adapter lane is open but CoreBluetooth never answers, because the
simulator has no `bluetoothd` — its own log says `XPC connection invalid` and
`CBCentralManager has no restore identifier…`. No adapter state is invented. A physical iPhone
is the only place `adapter=powered_on` can appear.

> The `no restore identifier` line is expected, not a defect: state restoration is requested only
> when the bundle declares `bluetooth-central` (asking for it otherwise makes CoreBluetooth abort),
> and an `@objc` delegate method cannot be conditionally omitted.

## Android (implemented and measured 2026-11-28)

Android's backend is Kotlin, so the direction is reversed compared with iOS: the platform must
create the radio, and Rust takes what it delivers.

1. **Kotlin** (`tests/consumers/tauri-bleng/android/src/main/kotlin/dev/bleng/workbench/BlengBootstrap.kt`,
   tracked) constructs `AndroidBleBackend` on its own looper thread, calls
   `blengBackendTicket()`, delivers the backend with the ordinary UniFFI
   `deliverBackend(ticket, backend)`, then calls `blengInstallOwner(ticket, receiptPath)`.
2. **Rust** (`tests/consumers/tauri-bleng/src/android.rs`) mints and keeps the `BackendHandoff`, and on
   `blengInstallOwner` takes the backend, assembles the owner and delivers it to the deferred
   plugin. Both entry points are ordinary `#[no_mangle] extern "system"` JNI functions in
   `Java_dev_bleng_workbench_BlengNativeKt_*`.
3. **Ordering is not a race.** `MainActivity.onCreate` runs after `super.onCreate`, but Kotlin's
   code is not ordered against Tauri's Rust start-up. `blengInstallOwner` records its request and
   either installs immediately (handle present) or leaves it for `setup`, which installs it as soon
   as the `AppHandle` exists (`2` = deferred). No sleep-and-retry loop.
4. **The generated project is patched, not edited** (`tools/tauri_mobile/android_owner_bootstrap.py`,
   four anchor-checked edits): the staged BleHub Maven repo + `dev.blengine:blehub-android`, the
   tracked Kotlin source dir, the packaging exclusion of the AAR's `libblehub_uniffi.so`, and the
   Bluetooth permissions. `MainActivity` calls `BlengBootstrap.install(this)` after
   `super.onCreate`.

### One Rust image (proven)

The AAR's Kotlin bindings normally load `libblehub_uniffi.so`. Two facts made the cheaper path —
and only that path — correct here:

| Fact | Measured value |
|---|---|
| The app `.so` exports the published contract symbol | `ffi_blehub_uniffi_contract_version` (NDK `llvm-nm`) |
| The app `.so` exports the component symbols the bindings call | `uniffi_blehub_fn_*`, `uniffi_blehub_checksum_*` |
| The loader is overridable | `findLibraryName("blehub")` → `System.getProperty("uniffi.component.blehub.libraryOverride")` |

So `BlengBootstrap` sets that property to `bleng_tauri_lib` before the first binding use, and the
patch excludes the AAR's own `.so` from packaging. Shipping both would be two Rust images and two
ticket registries: a ticket minted in one is unknown to the other, and `deliver_backend` answers
`unknown backend handoff ticket`.

### Two defects this lane caught

- **`BLUETOOTH_SCAN` without `neverForLocation` scans but delivers nothing.** The first device run
  logged `scan started` / `scan finished` and zero advertisements. Android 12+ filters results for
  an app that does not hold location access, so the manifest now mirrors the RN host:
  `BLUETOOTH_SCAN` with `usesPermissionFlags="neverForLocation"`, plus
  `ACCESS_FINE_LOCATION maxSdkVersion=30` and the legacy entries. The same plan then delivered 19
  advertisements.
- **The adapter lane's first snapshot is order-dependent.** Relying on `bleng://adapter` for
  `adapter=…` wrote the line only sometimes. The bootstrap now records the state the assembly
  already asked the backend for (`Host::start` → `adapter_snapshot`) before delivery, and
  `receipt::record` collapses consecutive identical lines, so two launches print the same
  `adapter=powered_on`.

### What remains on Android

- A runtime permission request (API 31+); today grants are an `adb shell su -c pm grant` step.
- No soak/background lane: the `background` scene and its foreground service are RN evidence.
- The remaining plans (`radio-io`, `notify`, `descriptor`) are platform-neutral and unrun.

The app must also keep the BLE owner alive across `onDestroy`/config changes exactly as it keeps any
other native resource: the owner is the radio, so a recreated `Activity` must not build a second one
— a second `install_owner` is refused, which is the intended answer.

## What proves what

| Claim | Evidence |
|---|---|
| The sample compiles for device/simulator/Android | `tauri::mobile-app-check <target>` (host toolchain; see the cross-check report) |
| The deferred owner accepts exactly one platform backend | `tauri::workbench-test` (mock runtime, fake backend) |
| The plugin's command surface is identical on both paths | `integrations/tauri-plugin-bleng` tests: `a_deferred_host_waits_for_its_backend` |
| The iOS app links the Swift package and assembles the Apple backend at launch | `tauri::ios-bootstrap` → `ios_bootstrap=installed adapter=unavailable` (simulator, 2026-11-28); `unavailable` is the backend's assembly answer (no `bluetoothd`), not a pending command |
| Android builds the Kotlin backend, installs the owner, and the radio answers | `tauri::android-scene` → `android_bootstrap=installed adapter=powered_on` (OnePlus PHB110, Android 16) |
| A command crosses webview → IPC → plugin → host → Android backend → radio | `tauri::android-scene tests/scenes/radio-gatt.json` → `scene=passed`: real advertisements, `connection 2`, 21 characteristics, `fff30000` reads `42 6c 65 48 75 62` |
| A real subscription delivers a real notification | `radio-fixture a <dir>` + `mobile-radio-notify.json <dir>` → `scene=passed notification=applied`; the fixture's `value-applied`/`post-disable-triggered` markers complete |
| The peer's CCCD follows the subscription lifecycle | `mobile-radio-descriptor.json` → `scene=passed`; `fff20000` reads `00 00` before and `01 00` after (descriptor rows render `of <characteristic-uuid>` so the plan can scope) |
| A short background window still processes a notification | `android_scene --background-after 22 --background-for 12` → `scene=passed notification=applied background=away:12s`; scene window ends 4.7 s after HOME, before the resume, same pid |
| A Tauri iOS/Android app prompts and reaches a radio | **not proven.** Needs a physical device (iOS needs a signing identity) and a person answering the prompt |

## Human steps, in order

1. `cargo install tauri-cli --version '^2' --locked` (once; this machine keeps it in
   `.work/tools/tauri-cli` with a `cargo-tauri` symlink).
2. `cd tests/consumers/tauri-bleng && cargo tauri ios init` / `cargo tauri android init` — creates `gen/apple` /
   `gen/android`.
3. Run the platform patch for the target (iOS: `ios_apple_link` + `xcodegen generate`; Android:
   `android_owner_bootstrap`), then build and install.
4. Android: grant `BLUETOOTH_SCAN`/`BLUETOOTH_CONNECT` (`adb shell su -c pm grant …`) until the app
   requests them itself, then `pixi run just tauri::android-scene [plan]`.
5. iOS on a physical iPhone: answer the Bluetooth prompt by hand (signing is human-only); the
   simulator cannot answer at all.
6. Record each pass (install, prompt, one scan, one connect, one read) in a report under
   `docs/testing/reports/`.

Nothing in this note changes the desktop lane, the RN lane or any ABI.
