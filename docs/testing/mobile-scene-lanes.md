# Mobile in-process RF scene lanes (React Native, Flutter, Tauri × Android, iOS)

[English](mobile-scene-lanes.md) · [简体中文](mobile-scene-lanes.zh-CN.md)

This guide explains how the unified **3×2 mobile verification lanes** (`rn`, `flutter`, `tauri` ×
`android`, `ios`) work, what each tier proves, and the exact order to execute them when physical
phones and an **nRF52840 Multifunction Fault v2 + BTP** peripheral are attached.

## 1. Execution order at a glance

```mermaid
flowchart LR
    S1["1. Offline & R8 Gates"] --> S2["2. Phone & DK Preflight"]
    S2 --> S3["3. Single scan Smoke"]
    S3 --> S4["4. Gate Tier (17 Scenes)"]
    S4 --> S5["5. 10-Cycle Recovery"]
    S5 --> S6["6. Manual Bonding"]
```

## 2. Three surfaces over one `tools.rf` 18-scene kernel

All three mobile frameworks share the declarative 18-scene catalog in `tools/rf/plans.py`, the
38-field `run-status` + `action-ledger` vocabulary in
[`frontends/scene-contract/`](../../frontends/scene-contract/README.md), and atomic file IPC
(`bleng-scene.json` / `bleng-scene-result.json`). None of them use Appium, WebDriverAgent, or an
external UI-automation server.

| Surface (`--surface`) | Consumer host directory | Managed RF entry points | In-process runner |
|---|---|---|---|
| **React Native** (`rn`) | [`tests/consumers/react-native-bleng`](../../tests/consumers/react-native-bleng/README.md) | `just react-native::formal-host-{android,ios}-managed-{scene,sequence}` | `src/sceneRunner.ts` + `SceneBridgeModule.kt` / iOS `Documents/` |
| **Flutter** (`flutter`) | [`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.md) | `just flutter::consumer-{android,ios}-managed-{scene,sequence}` | `lib/scene/scene_runner.dart` + atomic file IPC |
| **Tauri 2** (`tauri`) | [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.md) | `just tauri::{android,ios}-managed-{scene,sequence}` (+ fake-backend software gate `just tauri::{android,ios}-scenes`) | Tauri WebView + `tauri-plugin-bleng` + atomic file IPC |

Keep the three evidence boundaries distinct:

1. **Software / simulator (`in-memory` fake backend)**: proves command routing, schema serialization,
   and pinned UI state transitions — **never RF**.
2. **Physical RF (`tools.rf`)**: real phone Bluetooth controller + attested physical nRF52840 v2 BTP
   peer + per-scene sealed evidence bundle (`result.json`, `manifest.json`, fixture and phone logs).
3. **ABI freeze / release**: governed solely by reviewed `api-snapshots/`, `just binding::closed-loop`,
   and `.plan/PLAN.md` phase exits; a green RF run records candidate facts under `docs/testing/reports/`
   and never freezes an ABI on its own.

## 3. Prerequisites before touching hardware

- **Authorization**: physical-device and RF runs require explicit user authorization in the current
  session. Never flash firmware, reset a DK, toggle DUT Bluetooth, kill a foreign `adb` daemon, or
  close an unknown app implicitly.
- **Android phone**:
  - Single target device authorized over USB (`adb devices`), **screen unlocked and awake**, and the
    host app **stopped** beforehand (`adb -s <serial> shell am force-stop <app-id>`); runners refuse
    to adopt an already-running process.
  - Candidate APK built with fresh native artifacts (`just ffi::android-bleng-build`, plus rebuilt
    `frontends/dashboard` when testing Tauri).
  - Runtime `BLUETOOTH_SCAN` and `BLUETOOTH_CONNECT` granted (or explicitly scoped via
    `--authorize-bluetooth-permissions --use-root`).
- **iPhone**:
  - Screen unlocked and awake (`ios-device-doctor` read-only preflight passes).
  - Signed physical-device `.app` built using local Xcode signing material (`blehub.local.toml`
    `[apple].development_team`; keychain unlock remains a human step).
- **nRF52840 Multifunction Fault v2 + BTP fixture (`dk_a` / `dk_b`)**:
  - Mapped in local git-ignored `blehub.local.toml` with matching reviewed v2 contract and profile
    under `tests/peripherals/nrf52840/firmware/{contracts,profiles}/`.
  - `--output` must name a **non-existent** directory for every run (`-a`, `-b`, …); the runner
    refuses to overwrite prior evidence.

## 4. Step-by-step execution commands

### Step 1 — Run hardware-free gates & R8 seam audits first

Catch pure software, binding, or ProGuard/R8 regressions offline before taking a hardware lease:

```sh
pixi run just test::tools                            # scene catalog, fixture protocol, runner guards
pixi run just binding::api-parity                    # RN / Tauri / Flutter API & failure parity
pixi run just react-native::formal-host-android-minify # RN R8 release APK: 28/28 BlengSeam JNI methods
pixi run just flutter::gate                          # Flutter bindings + analyze + unit & widget tests
pixi run just flutter::consumer-android-minify       # Flutter R8 release APK: 28/28 BlengSeam JNI methods
pixi run just tauri::gate                            # Tauri plugin, workbench, quickstart & plan guards
```

### Step 2 — Android physical RF (`--platform android`)

Android enforces a **5 scans per 30 seconds** per-app OS throttle. Back-to-back manual single-scene
invocations that start scanning within 30 s will silently receive zero advertisements on the 6th
scan; `managed-sequence` automatically spaces scan-heavy scenes to stay clear of the OS throttle.

```sh
# 1. Single-scene smoke (`scan`) — pick surface: rn | flutter | tauri
pixi run python -m tools.rf scene --surface flutter --platform android --scene scan \
  --output .work/flutter-android-managed/$(date +%F)-scan \
  <device / candidate / fixture / --authorize-* flags; see --help>

# 2. Unattended 17-scene gate tier (`--tier gate`, excludes `recovery-ten` & OS-popup bonding)
pixi run just react-native::formal-host-android-managed-sequence --tier gate \
  --output .work/android-native-sequence/$(date +%F)-rn-a <admission flags>

pixi run just flutter::consumer-android-managed-sequence --tier gate \
  --output .work/flutter-android-managed/$(date +%F)-gate-a <admission flags>

pixi run just tauri::android-managed-sequence --tier gate \
  --output .work/tauri-android-managed/$(date +%F)-gate-a <admission flags>

# 3. 10-cycle passive-disconnect endurance (`--only recovery-ten`, or `--tier full` for all 18)
pixi run python -m tools.rf sequence --surface flutter --platform android \
  --only recovery-ten --output .work/flutter-android-managed/$(date +%F)-rec10 <admission flags>
```

### Step 3 — iOS physical RF with single-session batching (`--platform ios`)

On iOS, `managed-sequence` opens **one batched App session** (`open_ios_session`): it freezes,
installs, and launches the signed `.app` once, acquires one `IosRadioLease`
(`SCAN_OBSERVATION_SCOPE`), verifies the native challenge-response nonce once, and runs all selected
scenes sequentially while giving each scene its own `DirectFixture` BTP session and sealed bundle
(`phone_status=borrowed`). At teardown, `session.json` records the single phone release and
`verify_ios_session(session, bundles)` validates the session and every child bundle together.

```sh
# Run the 17-scene gate tier or full 18-scene suite in one batched iPhone session:
pixi run just react-native::formal-host-ios-managed-sequence --tier full \
  --output .work/ios-native-sequence/$(date +%F)-rn-a <admission flags>

pixi run just flutter::consumer-ios-managed-sequence --tier full \
  --output .work/flutter-ios-managed/$(date +%F)-full-a <admission flags>

pixi run just tauri::ios-managed-sequence --tier full \
  --output .work/tauri-ios-managed/$(date +%F)-full-a <admission flags>

# Re-run specific scenes in canonical dependency order:
pixi run just flutter::consumer-ios-managed-sequence \
  --only inventory-adopt,cancel-connect,recovery \
  --output .work/flutter-ios-managed/$(date +%F)-subset <admission flags>
```

If an iOS sequence is interrupted (`Ctrl-C`) while a link is still active, iOS `bluetooth-central`
may keep the BLE link alive in the background and the next fixture start will fail closed with
`fixture startup refuses an unowned connected peer`. Terminate only the owned test app
(`just react-native::formal-host-ios-release-app`), archive the interrupted observation lease
(`python -m tools.platform.ios.radio_lease archive-observation … --authorize-archive`), and verify
`peer_present=false` on the DK before starting a fresh run.

### Step 4 — Interactive OS-popup bonding check (`manual-bonding`)

`CreateBond` / `RemoveBond` triggers an OS pairing confirmation dialog on Android and persists system
bond state, so it stays separate from unattended `smoke` / `gate` / `full` sequences:

```sh
# Android: enables BTP Just Works bondable mode; human approves the OS pairing dialog within 60 s.
# Verifies: create-bond (bonded) -> devices-bonded (yes) -> remove-bond (removed) -> devices-bonded (no).
pixi run just react-native::formal-host-android-manual-bonding <device / fixture flags> --authorize-manual-bonding
pixi run just flutter::consumer-android-manual-bonding <device / fixture flags> --authorize-manual-bonding
pixi run just tauri::android-manual-bonding <device / fixture flags> --authorize-manual-bonding

# iOS: verifies Apple honestly returns `bond=unsupported` with a `*.not_supported` failure code.
pixi run just react-native::formal-host-ios-manual-bonding <device / fixture flags> --authorize-manual-bonding
pixi run just flutter::consumer-ios-manual-bonding <device / fixture flags> --authorize-manual-bonding
pixi run just tauri::ios-manual-bonding <device / fixture flags> --authorize-manual-bonding
```

## 5. Verdict & interpretation rules

- **`scene=passed` / `scene_sequence=passed`**: proves the app's pinned surface reached every
  declared state, the BTP peer receipt matched (including fault-hook winners on `write-reject`,
  `ccc-*-reject`, `cancellation`, and `recovery`), and host cleanup recorded `cleanup_errors=[]`.
- **Pinned surface must fit without scrolling**: `action-ledger` is the bottom anchor of the pinned
  viewport; if a UI change pushes it off screen, the Android driver fails immediately with
  `PlanError: the pinned surface overflows the screen`. Fix the layout density rather than adding
  scroll gestures.
- **Timeouts are never valid capability answers**: platform-optional operations (`auto-connect`,
  `request-mtu`, `connection-priority`, `gatt-cache-refresh`, `bond`) must settle explicitly to
  `done` or `unsupported` carrying a `*.not_supported` code.
- **Offline bundle replay**: run `pixi run python -m tools.rf.evidence <attempt_dir>` (or
  `just react-native::formal-host-scan-verify <attempt_dir>`) to verify sealed bundle hashes and
  receipts offline without touching any device. Record candidate passes and unexecuted scope in
  `docs/testing/reports/YYYY-MM/YYYY-MM-DD-<topic>.md`.
