# Tauri consumer split: workbench in `tests/consumers`, quickstart in `examples`

Date: 2026-11-29. Scope: directory ownership and naming, plus a re-verification of the moved
Android and iOS projects. No BLE code, protocol or ABI changed.

> Follow-up the same day: the usage app was renamed from `examples/tauri` (`bleng-tauri-demo`) to
> [`examples/tauri-quickstart`](../../../examples/tauri-quickstart/README.md)
> (`bleng-tauri-quickstart`, identifier `dev.bleng.quickstart`) for parity with the RN
> quickstart, and the plugin gained [`API.md`](../../../integrations/tauri-plugin-bleng/API.md) /
> [`API.zh.md`](../../../integrations/tauri-plugin-bleng/API.zh.md). The names below are the ones
> this run used.

## Why

The Tauri lane had one crate that was both the **sample** and the **test host**, and the shared
React dashboard lived under `examples/`, so a test consumer could only reach its UI by depending
on a sample. The RN lane already had the right shape: the App and its tests live in
`tests/consumers/react-native-bleng`, and a separate quickstart is the sample.

The split:

| Directory | Role |
|---|---|
| `tests/consumers/tauri-bleng/` | **Workbench**: crate `bleng-tauri`, lib `bleng_tauri_lib`, desktop bin `bleng-desktop-window`; macOS/iOS/Android, scene executor, pinned `data-testid` surface, Kotlin bootstrap, `scenes/` |
| `examples/tauri-quickstart/` | **Demo**: crate `bleng-tauri-demo`, bin `bleng-tauri-demo`; one desktop window, no scene apparatus |
| `frontends/dashboard/` | Shared React + TypeScript + Astryx front end, consumed by the daemon, the demo and the workbench |
| `integrations/tauri-plugin-bleng/` | The adapter both apps consume |

Dependency rules now hold in one direction: `crates/`, `integrations/` and `frontends/` are
packages; `examples/` and `tests/consumers/` consume them and never each other. A consumer is
"self-contained" in the sense that it owns its app shell, mobile projects, scenes and evidence —
it still depends on packages, exactly as the RN consumer depends on the Nitro package.

Just follows the ownership: `just/desktop` is the daemon/CLI plus the shared dashboard build;
`just/tauri` has `workbench-*` (test host), `demo-*` (usage demo) and `gate`.

## Evidence

Offline, on the current tree:

```text
pixi run just tauri::gate
  icon-check (both apps)  ok
  bundle-check            13/13 ok  (demo identifier dev.bleng.demo)
  plugin-test             15 passed
  plugin-lint             clean
  workbench-test          passed
  workbench-build         passed
  window-verify           dashboard embedded
  demo-build              passed
  demo-window-verify      dashboard embedded
  tool-test               23 + 12 + 14 + 5 passed

pixi run just tauri::scenes
  11/11 fake scenes passed (scan … adapter)

pixi run just desktop::web-gate
  tsc + 58 unit tests + vite build passed

pixi run just desktop::test
  82 passed, 1 ignored
```

Android, rebuilt from the moved `gen/android` project:

```text
cargo tauri android build --debug --target aarch64 --apk \
  --config '{"build":{"beforeBuildCommand":"true"}}'
  → app-universal-debug.apk

python -m tools.android.install_apk --device physical --serial 3ac5cc09 --apk … --log …
  android_apk_install=passed

# grants are a device step
adb shell su -c 'pm grant dev.bleng.workbench android.permission.BLUETOOTH_SCAN'
adb shell su -c 'pm grant dev.bleng.workbench android.permission.BLUETOOTH_CONNECT'

pixi run just tauri::radio-fixture a
pixi run just tauri::android-scene tests/consumers/tauri-bleng/scenes/radio-gatt.json
  android_bootstrap=installed adapter=powered_on scene=passed device=3ac5cc09
  (11 advertisements observed, connection 2, 21 characteristics, fff30000 read back)
```

Android notification, with a **fresh** coordination directory:

```text
pixi run just tauri::radio-fixture a .work/desktop-radio/notify-20261129b
pixi run just tauri::android-scene \
  tests/consumers/tauri-bleng/scenes/mobile-radio-notify.json \
  .work/desktop-radio/notify-20261129b
  android_bootstrap=installed adapter=powered_on scene=passed notification=applied
```

Running the same notify scene a second time against the **same** coordination directory reports
`scene=failed notification=applied`: the fixture's `subscription-enabled` handshake is consumed
once per directory. That is a runner precondition (one fresh directory per run), not a BLE or App
regression; the first run on a fresh directory passed in full.

iOS, rebuilt from the moved `gen/apple` project:

```text
(cd tests/consumers/tauri-bleng && cargo tauri ios build --debug --target aarch64-sim \
   --no-sign --features apple-backend)
  → gen/apple/build/arm64-sim/BleHub.app

pixi run just tauri::ios-bootstrap
  ios_bootstrap=installed adapter=unavailable device=633606C2-… app=dev.bleng.workbench
```

The simulator has no `bluetoothd`, so `adapter=unavailable` is the expected assembly answer; this
proves the moved Xcode project links the SwiftPM package and installs the deferred owner, not RF.

## Defects the split exposed (fixed in this change)

1. **`beforeBuildCommand` does not run in the app directory.** Measured hook cwd on
   `cargo tauri ios build`: `tests/consumers`. The previous relative `cd …/frontends/dashboard`
   therefore failed for the moved app. Both `tauri.conf.json` files now resolve the dashboard with
   `cd "$(git rev-parse --show-toplevel)/frontends/dashboard"`, and invoke `pnpm` through
   `pixi run`, because a bare `pnpm` is not on a non-pixi `PATH` (measured: `exec: pnpm: not found`).
2. **The platform patches were presence-only, not value-aware.** A moved checkout left the old
   absolute `srcDir("…")` in `gen/android/app/build.gradle.kts` and the old relative `path:` in
   `gen/apple/project.yml`, while `--check` still reported `applied`. Both tools now compare the
   exact expected path and rewrite a stale one in place; each has a regression test for it.
3. **`tools/desktop_bundle.py` still read the old UI path**, so the version check saw
   `package.json: None`. If the UI moves again, `bundle-check` catches it.

Not defects, but worth stating: `examples/tauri-quickstart` and `tests/consumers/tauri-bleng` intentionally
share the same dashboard; the workbench is the test surface and the demo is the usage sample, so
they must show the same UI.

## Not proven

- iOS physical-device BLE (signing is a human step; the simulator has no radio).
- Android background/soak on the split tree (the earlier 12 s window evidence is unchanged and
  still the current claim).
- A bundle, signature, notarization or TCC identity.
