# The Tauri plugin ships its Android half

Date: 2026-12-01. Candidate: the worktree after `2026-12-01-android-jni-audit.md` and the
`deviceRecords` consolidation (22/22 managed sequence re-passed twice).

Scope: `integrations/tauri-plugin-bleng` and the workbench that consumes it
(`tests/consumers/tauri-bleng`). The RN package, the Apple lanes and the wire contract are **not**
touched.

## Why

The Android platform half lived in the workbench: a tracked `BlengBootstrap.kt`, a `src/android.rs`
with two `Java_dev_blengine_workbench_BlengNativeKt_*` entry points, and
`tools/tauri_mobile/android_owner_bootstrap.py`, which patched the generated Gradle project. That
shape cannot be **published**: an integrator would have to copy Kotlin and run a patch tool, which
is exactly what a package must not require.

The plugin now uses Tauri's official Android distribution mechanism. `build.rs` declares
`.android_path("android")`; the *consuming app's* `tauri-build` turns that into
`tauri.settings.gradle` + `implementation(project(":tauri-plugin-bleng"))`. An integrator adds the
crate dependency and grants `bleng:default`, and writes no Gradle, no Kotlin and no `MainActivity`
hook.

## What moved

| Before (workbench-owned) | After (plugin-owned) |
|---|---|
| `tests/consumers/tauri-bleng/android/src/main/kotlin/dev/blengine/workbench/BlengBootstrap.kt` | `integrations/tauri-plugin-bleng/android/src/main/java/dev/blengine/bleng/BlengPlugin.kt` |
| `…/BlengNative.kt` (`blengInstallOwner`, `blengInstallFakeOwner`) | `…/BlengNative.kt` (`noteFilesDir` only, development receipt / fake-lane marker) |
| `tests/consumers/tauri-bleng/src/android.rs` | `integrations/tauri-plugin-bleng/src/android.rs` |
| `tools/tauri_mobile/android_owner_bootstrap.py` (Gradle patch: source dirs, JVM 17, permissions, `MainActivity` call) | nothing — `android/build.gradle.kts` + `AndroidManifest.xml` + `.android_path` |
| `tests/consumers/tauri-bleng/android/` | deleted (also its empty directory tree) |
| `tools/tests/tauri_mobile/test_android_owner_bootstrap.py` and its `just/desktop` wiring | deleted |

The plugin module contains only the framework-exclusive work:

- **`build.gradle.kts`** — `com.android.library`, `namespace dev.blengine.bleng`, compileSdk 37,
  minSdk 24, JVM 17. It adds `platforms/android-rust/java` as a source dir, so the Rust backend's
  Java seam (`dev.blengine.blehub.rust.BleHubSeam`) has one definition.
- **`BlengPlugin.kt`** — registered from Rust with
  `api.register_android_plugin("dev.blengine.bleng", "BlengPlugin")`. Its **constructor** calls
  `BleHubSeam.initialize(applicationContext)` and `noteFilesDir(activity.filesDir…)`.
  Initialization is in the constructor because Tauri may register the plugin before a webview
  exists, and `Plugin.load` is skipped in that case. Its one `@Command`,
  `requestBluetoothPermissions`, requests `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT` on API 31+; it is
  called from Rust (next section), never on Activity resume.
- **`BlengNative.kt`** — one top-level `external fun noteFilesDir(path)` (JNI symbol
  `Java_dev_blengine_bleng_BlengNativeKt_noteFilesDir`). Production builds compile its Rust side out.
- **`AndroidManifest.xml`** — `BLUETOOTH_SCAN` with `usesPermissionFlags="neverForLocation"`,
  `BLUETOOTH_CONNECT`, and the legacy entries capped at API 30. Manifest merge supplies them to the
  host app.

After registration returns, `src/android.rs` builds `blehub_android::AndroidBackend` and installs
the one owner. The workbench now only joins the receipt file the plugin started
(`android_files_dir()`), observes the adapter lane and runs a host-pushed plan.

## Permission timing: requested on the first BLE call, not on launch

Merely installing the plugin must not raise a Bluetooth dialog. The first version requested the
permissions from `Plugin.onResume`, i.e. on every host app's first resume even if it never used
BLE. That is now gone:

- `init_deferred` keeps the `PluginHandle` that `register_android_plugin` returns and manages it as
  `android::PermissionRequest<R>`;
- the first radio entry (`initialize`, `begin_scan`, `begin_connect`, `begin_auto_connect`,
  `begin_adapter_control`) spawns
  `handle.run_mobile_plugin_async("requestBluetoothPermissions", ())` — Tauri's official Rust →
  mobile-command channel;
- the Kotlin `@Command` builds the missing-permission list, raises the dialog once per process on
  the UI thread (`activity.runOnUiThread { ActivityCompat.requestPermissions(...) }`), and resolves
  with `{ requested: N }`. A refusal is still not an error: the owner is installed regardless and
  the backend reports the authorization it has.

Measured on the device (OnePlus PHB110 `3ac5cc09`, debug APK): after a force-stop and relaunch,
logcat shows the Rust `initialize` reaching the Kotlin class:

```
I/RustStdoutStderr: bleng: bootstrap=installed
I/RustStdoutStderr: bleng: adapter=powered_on
V/Tauri/Plugin: Tauri plugin: pluginId: bleng, command: requestBluetoothPermissions
```

The dialog itself was **not** exercised in this run: the lab phone's permissions are pre-granted
and this ROM refuses `pm grant`/`pm revoke` from the shell UID, so revoking them to watch the
dialog is not available here. What is proven is the path (Rust → `PluginHandle` → Kotlin command)
and that the existing RF lanes still pass with the change.

## A build fact worth keeping

`app.tauri.plugin.Plugin`'s lifecycle hooks are typed with `AppCompatActivity`, so the plugin
module needs `androidx.appcompat` on its **compile** classpath even though `BlengPlugin` now
overrides none of them. `:tauri-android` only has it as an `implementation` dependency, which is
not exported, so the module declares `androidx.appcompat:appcompat:1.6.0` itself — the same
dependency the official `tauri-cli` plugin template lists.

## Evidence

Build (outside `pixi run`, because the pixi `cargo` has no Android std):

```
cargo tauri android build --debug --target aarch64 --apk \
  --config '{"build":{"beforeBuildCommand":"true"}}'
# Finished 1 APK at gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
```

Both halves are in the APK's dex (`unzip classes*.dex` + `strings`):

```
Ldev/blengine/bleng/BlengPlugin;
Ldev/blengine/bleng/BlengNativeKt;
Ldev/blengine/blehub/rust/BleHubSeam;
```

Installed on the OnePlus PHB110 (`3ac5cc09`), permissions already granted
(`BLUETOOTH_SCAN: granted=true`, `BLUETOOTH_CONNECT: granted=true`). Three real-RF lanes, each
starting and stopping its own fixture:

```
pixi run just tauri android-rust-mobile
# six plans: mobile-radio-scan-company, mobile-radio-scan, radio-gatt,
#            mobile-radio-adopt-platform, mobile-radio-descriptor, mobile-radio-notify
# each: android_bootstrap=installed adapter=powered_on scene=passed
# notify: notification=applied
# radio_sequence_status=0

pixi run just tauri android-rust-background
# android_bootstrap=installed adapter=powered_on scene=passed notification=applied background=away:12s

pixi run just tauri android-auto-connect
# android_bootstrap=installed adapter=powered_on scene=passed
# android_handoff=peer-withdraw/-return requested and acknowledged
```

After the permission-timing change (above), `android-rust-mobile` was re-run on that APK: six plans
`scene=passed`, `radio_sequence_status=0`, the same `android_bootstrap=installed
adapter=powered_on` lines.

`android_bootstrap=installed` is written by the plugin's `dev-fake-backend` receipt path; a
production host writes no files. The important part is that **the app has no bootstrap**: the same
receipt appears because the plugin assembled the owner.

## Gates

```
pixi run just fmt                          # clean
pixi run just lint                         # clippy -D warnings, ruff, profiles: clean
pixi run just verify                       # 809 passed, 4 ignored; 3 API snapshots verified;
                                           # dist_packages=5 verified=5 release_assets=5
pixi run just tauri gate                   # exit 0
pixi run just react-native tools-test      # 1199 passed, 21 skipped, 3854 subtests passed
```

## What this does not prove

- The system permission dialog's **acceptance**: the plugin requests the permissions, but tapping
  "Allow" is a person. Radio runs use a pre-granted lab device.
- A long/Doze/soak background lane: the 12 s away window is a short-window result.
- iOS radio: unchanged; a signed phone is still the missing step.
- Publishing: the plugin is still a path dependency inside this repository. `android_path` is what
  makes an eventual publish possible without integrator code, not a publish itself. One place still
  assumes the monorepo: the module adds `platforms/android-rust/java` as a source dir, so a release
  packaging step must carry that seam inside the published crate (a repackaging of the one
  definition, not a second hand-maintained copy).
