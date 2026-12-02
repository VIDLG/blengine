# Tauri mobile bootstrap: from a platform BLE stack to a delivered Bleng owner

Status: **implemented and measured (Android real BLE 2026-11-30; iOS simulator assembly
2026-11-28/30).** Architecture source: `PLAN.md` §5.7; adapter comparison:
[`tauri-and-react-native-adapters.md`](tauri-and-react-native-adapters.md).

## Why there is a deferred path at all

`tauri_plugin_bleng::init(Backend)` assembles an owner during the plugin's `setup` hook. That is
enough on macOS and on iOS, where the plugin itself can build the backend
(`Backend::AppleRust` → `platforms/apple-rust`, which creates the central in this process).

It is not enough on Android: the framework's `BluetoothManager`, the runtime permission result
and the `Activity` all belong to the app, and a JNI request can arrive before Tauri's Rust
start-up has run. So the plugin has a second entry point: `init_deferred()` installs an empty
owner state, every command **waits** on it instead of failing (a page that loads before the
platform callback is fine), and the app delivers an owner when it has one. Nothing else differs —
same commands, same pull cursors, same `guest-js`.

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

`Host::assemble_with` is the mobile seam of `crates/bleng-host`: the caller supplies the backend,
so platform ownership stays where the platform requires it. `deliver_backend` takes a **ready
`Host`**, never a backend object — there is no ticket registry, no UniFFI handoff and no second
runtime to reconcile. Everything after that — supervisor, recovery policy, resource-zero
shutdown — is the desktop path unchanged.

Delivery is one-shot by construction: the plugin refuses a second delivery (`owner_active`) and
refuses one after shutdown (`closed`). That is deliberate — a duplicated platform callback must be
a visible error, not two owners on one radio. Tests
(`tests/consumers/tauri-bleng/src/lib_tests.rs`) pin all three cases;
`pixi run just tauri::workbench-test` runs them on the host with the fake backend.

## Desktop/mobile reuse: one constructor, two moments

The mobile lane does not get its own way of building a radio.
`bleng_host::provider::backend(BackendChoice::AppleRust)` is the one Apple constructor:

| Host | Code | When |
|---|---|---|
| Desktop workbench / iOS | plugin `setup` → `Host::assemble(BackendChoice::AppleRust)` → `provider::backend` → `AppleBackend` (no Swift, no launcher) | at start-up |
| Android (plugin) | the plugin's Kotlin half (`BlengPlugin`) runs `BleHubSeam.initialize`, then the plugin's Rust half builds `AndroidBackend` and installs the owner | when the plugin's setup returns |
| Any host with its own stack | `install_owner(backend, label)` → `Host::assemble_with` → `deliver_backend` | when the caller delivers |

So "deferred" is about **who must create the platform object**, not about a different adapter.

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

Nothing on iOS needs a second bootstrap file and there is no Swift package to link: the plugin
assembles `platforms/apple-rust` during `setup`, and the app only records what it sees.

```sh
cd tests/consumers/tauri-bleng
cargo tauri ios init --ci --skip-targets-install
pixi run just tauri::ios-project
# The pinned pixi toolchain has no iOS std; use the system (rustup) toolchain.
cargo tauri ios build --debug --target aarch64-sim --no-sign --features apple-rust-backend \
  --config '{"build":{"beforeBuildCommand":"true"}}'
pixi run just tauri::ios-bootstrap                # installs, launches, reads the receipt
# ios_bootstrap=installed adapter=unavailable device=<udid> app=dev.blengine.workbench
```

`ios-project` is required: the generated template links neither `CoreBluetooth.framework` (the Rust
staticlib leaves `CBErrorDomain`/`CBATTErrorDomain` for Xcode) nor the Bluetooth usage strings, and
a re-run of `ios init` overwrites `gen/apple`. The patch is re-runnable and fails by name when the
template anchors move.

Two build facts that look like failures and are not:

- **The pinned pixi rust ships only the host std**, so its `cargo` cannot compile
  `aarch64-apple-ios-sim` (`can't find crate for std`) even though `rustup target list --installed`
  reports the target — that list reads `~/.rustup`, the system toolchain. `xcodebuild`'s script
  phase resolves `cargo tauri ios xcode-script` from `PATH`, so any `cargo` carrying the iOS std is
  enough.
- **`beforeBuildCommand` does not run in the app directory.** `tauri.conf.json` resolves the
  dashboard with `git rev-parse --show-toplevel` and builds it through `pixi run pnpm`, so the
  command works from any directory in the checkout.

### How the bootstrap is observed

The app records two facts, one line each, in a file when `BLENG_BOOTSTRAP_RECEIPT` names one
(`simctl` passes `SIMCTL_CHILD_*` without the prefix); an ordinary launch writes nothing:

- `backend=apple-rust|fake` — which owner was assembled;
- `bootstrap=installed|error …` — `setup` assembled it and delivered the owner;
- `adapter=<state>` — each distinct answer the plugin fanned out on `bleng://adapter`.

The file is a convenience, not the only channel: iOS **does** put the app's stderr in the unified
log (`xcrun simctl spawn <device> log show --predicate 'process == "BleHub"'` shows
`[stderr] bleng: …`), but `simctl launch --console` receives nothing and the log line needs a
predicate. `tools/tauri_mobile/ios_bootstrap.py` reads the receipt (install, launch, wait).

**Measured on the simulator (2026-11-28, re-confirmed with the Rust backend):**
`backend=apple-rust bootstrap=installed adapter=unavailable`. The bootstrap is real; the adapter
lane is open but CoreBluetooth never answers, because the simulator has no `bluetoothd` — its own
log says `XPC connection invalid`. No adapter state is invented. A physical iPhone is the only
place `adapter=powered_on` can appear.

> The `no restore identifier` line is expected, not a defect: state restoration is requested only
> when the bundle declares `bluetooth-central` (asking for it otherwise makes CoreBluetooth abort),
> and `platforms/apple-rust/src/restore.rs` owns that rule.

## Android: the plugin ships the platform half (2026-12-01)

Android's backend is **Rust** (`platforms/android-rust`), which creates its own scanner through the
platform crate's Java seam. The plugin therefore owns the Android half, exactly as Tauri plugins
are distributed: `integrations/tauri-plugin-bleng/build.rs` declares `.android_path("android")`,
and the **consuming app's** `tauri-build` turns that into `tauri.settings.gradle` +
`implementation(project(":tauri-plugin-bleng"))`. An integrator adds the crate dependency and grants
`bleng:default`; there is no AAR coordinate, no source-dir patch and no `MainActivity` hook.

The module (`integrations/tauri-plugin-bleng/android/`) contains only the framework-exclusive work:

1. **`BlengPlugin.kt`** (registered from Rust with `api.register_android_plugin("dev.blengine.bleng",
   "BlengPlugin")`) initializes `BleHubSeam.initialize(applicationContext)` in its **constructor**.
   The constructor is the initialization point because Tauri may register the plugin before a
   webview exists, and `Plugin.load` is skipped in that case. Its one `@Command`,
   `requestBluetoothPermissions`, asks for `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT` on API 31+ and is
   called from Rust through the `PluginHandle` Tauri returns at registration (`run_mobile_plugin`),
   from the first radio entry (`initialize`, `begin_scan`, `begin_connect`, `begin_auto_connect`,
   `begin_adapter_control`) — not on Activity resume, so adding the plugin never raises a dialog.
   There is **no BLE command layer in Kotlin and no JSON tunnel**: every BLE command is a Rust
   `#[tauri::command]`.
2. The same file's tail is the **one** JNI call back into Rust: a top-level
   `external fun noteFilesDir(path)` (symbol
   `Java_dev_blengine_bleng_BlengPluginKt_noteFilesDir`). It exists for the development receipt and
   the dev fake-lane marker only; production compiles both out. It stays in `BlengPlugin.kt` rather
   than a second file because the `Kt` facade name would then be a second symbol to keep in sync
   with nothing gained — `tools/tests/test_plugin_jni.py` derives the name from the source.
3. **`AndroidManifest.xml`** declares the permissions so manifest merge supplies them to the host
   app: `BLUETOOTH_SCAN` with `usesPermissionFlags="neverForLocation"` (without it Android 12+
   filters scan results) and `BLUETOOTH_CONNECT` for API 31+, plus `BLUETOOTH`, `BLUETOOTH_ADMIN`
   (required by `startScan`/`createBond` below S) and `ACCESS_FINE_LOCATION` capped at API 30.
4. **`build.gradle.kts`** adds `platforms/android-rust/java` as a source dir, so the Rust backend's
   Java seam (`dev.blengine.blehub.rust.BleHubSeam`) has one definition compiled into whichever image
   links `blehub-android`.
5. **`consumer-rules.pro`** keeps that seam (`-keep class …BleHubSeam { *; }`). Its static methods
   are invoked from Rust by name, so R8 cannot see the callers: a minified release build of the
   quickstart had 26 of 28 of them removed, i.e. one `NoSuchMethodError` per capability. The rest of
   the Kotlin half is kept by `:tauri-android`'s rules and AGP's native-method default.
   `tools/tests/test_plugin_minify.py` pins the rule to the seam's source.

Right after registration returns, `src/android.rs` builds `blehub_android::AndroidBackend` and
installs the one owner. There is no second backend image, no
`uniffi.component.blehub.libraryOverride` and no `--backend android-rust` choice.

The workbench (`tests/consumers/tauri-bleng`) is now an **ordinary consumer**: it writes no Kotlin,
no `src/android.rs` and no generated-project patch. It only joins the receipt file the plugin
started (`android_files_dir()`), observes the adapter lane and runs a host-pushed plan. The report
is
[`2026-12-01-tauri-plugin-android-distribution.md`](../../testing/reports/2026-12-01-tauri-plugin-android-distribution.md).

Until 2026-12-01 the platform half lived in the workbench itself: a tracked `BlengBootstrap.kt`, a
`src/android.rs` with two `Java_dev_blengine_workbench_BlengNativeKt_*` entry points, and
`tools/tauri_mobile/android_owner_bootstrap.py`, which patched the generated Gradle project
(anchor-checked, re-runnable). That design could not be published — an integrator had to copy the
Kotlin and run the patch — so it was replaced by `android_path`, which is the official Tauri
mechanism and needs no integrator code. The old Kotlin-constructed backend had already been retired
on 2026-11-30: its handoff ticket, `deliverBackend` call, AAR, `uniffi.component.blehub.libraryOverride`
property and marker all went then (report
[`2026-11-30-tauri-android-kotlin-backend-retirement.md`](../../testing/reports/2026-11-30-tauri-android-kotlin-backend-retirement.md)).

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
- No soak/background lane beyond the declared short window: the `background` scene and its
  foreground service are RN evidence.

The app must also keep the BLE owner alive across `onDestroy`/config changes exactly as it keeps any
other native resource: the owner is the radio, so a recreated `Activity` must not build a second one
— a second `install_owner` is refused, which is the intended answer.

## What proves what

| Claim | Evidence |
|---|---|
| The sample compiles for device/simulator/Android | `tauri::mobile-app-check <target>` (host toolchain) |
| The deferred owner accepts exactly one platform owner | `tauri::workbench-test` (mock runtime, fake backend) |
| The plugin's command surface is identical on both paths | `integrations/tauri-plugin-bleng` tests: `a_deferred_host_waits_for_its_backend` |
| The iOS app assembles the Apple backend at launch | `tauri::ios-bootstrap` → `backend=apple-rust bootstrap=installed adapter=unavailable` (simulator); `unavailable` is CoreBluetooth's assembly answer (no `bluetoothd`), not a pending command |
| Android installs the Rust backend, and the radio answers | `tauri::android-scene` → `android_bootstrap=installed adapter=powered_on` (OnePlus PHB110, Android 16) |
| A command crosses webview → IPC → plugin → host → Android backend → radio | `tauri::android-scene tests/scenes/radio-gatt.json` → `scene=passed`: real advertisements, `connection 2`, 21 characteristics, `fff30000` reads `42 6c 65 48 75 62` |
| A real subscription delivers a real notification | `radio-fixture a <dir>` + `mobile-radio-notify.json <dir>` → `scene=passed notification=applied` |
| The peer's CCCD follows the subscription lifecycle | `mobile-radio-descriptor.json` → `scene=passed`; `fff20000` reads `00 00` before and `01 00` after |
| A short background window still processes a notification | `android_scene --background-after 22 --background-for 12` → `scene=passed notification=applied background=away:12s`; same pid |
| An iPhone reaches a radio through this plugin | **not proven.** Needs a signing identity and a person answering the prompt |

## Human steps, in order

1. `cargo install tauri-cli --version '^2' --locked` (once; this machine keeps it in
   `.work/tools/tauri-cli` with a `cargo-tauri` symlink).
2. `cd tests/consumers/tauri-bleng && cargo tauri ios init` / `cargo tauri android init` — creates `gen/apple` /
   `gen/android`; on iOS then `pixi run just tauri::ios-project` (CoreBluetooth framework + usage
   strings), because `init` overwrites the generated project.
3. Build `--features apple-rust-backend` (iOS) or, on Android, just `cargo tauri android build`
   (the plugin's module is wired in by `tauri-build`), then install.
4. Android: grant `BLUETOOTH_SCAN`/`BLUETOOTH_CONNECT` (`adb shell su -c pm grant …`) until the app
   requests them itself, then `pixi run just tauri::android-scene [plan]`.
5. iOS on a physical iPhone: answer the Bluetooth prompt by hand (signing is human-only); the
   simulator cannot answer at all.
6. Record each pass (install, prompt, one scan, one connect, one read) in a report under
   `docs/testing/reports/`.

Nothing in this note changes the desktop lane, the RN lane or any ABI.
