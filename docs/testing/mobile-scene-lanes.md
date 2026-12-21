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
(`bleng-scene.json` / `bleng-scene-receipt-<run_id>.json`). None of them use Appium, WebDriverAgent, or an
external UI-automation server.

| Surface (`--surface`) | Consumer host directory | Managed RF entry points | In-process runner |
|---|---|---|---|
| **React Native** (`rn`) | [`tests/consumers/react-native-bleng`](../../tests/consumers/react-native-bleng/README.md) | `just react-native::formal-host-{android,ios}-managed-{scene,sequence}` | `src/sceneRunner.ts` + `SceneBridgeModule.kt` / iOS `Documents/` |
| **Flutter** (`flutter`) | [`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.md) | `just flutter::consumer-{android,ios}-managed-{scene,sequence}` | `lib/scene/scene_runner.dart` + atomic file IPC |
| **Tauri 2** (`tauri`) | [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.md) | `just tauri::{android,ios}-managed-{scene,sequence}` (+ fake-backend software gate `just tauri::{android,ios}-scenes`) | Tauri WebView + `tauri-plugin-bleng` + atomic file IPC |

Keep the three evidence boundaries distinct:

1. **Software / simulator (`in-memory` fake backend)**: proves command routing, schema serialization,
   and pinned UI state transitions — **never RF**.
2. **Physical RF (`tools.rf`)** uses a real phone and an attested nRF52840 peripheral. Choose the
   fixture matching the installed image. Each backend preserves its own sealed evidence format.
3. **ABI freeze / release**: governed solely by reviewed `api-snapshots/`, `just binding::closed-loop`,
   and `.plan/PLAN.md` phase exits; a green RF run records candidate facts under `docs/testing/reports/`
   and never freezes an ABI on its own.

### Handoff actions and ownership

[`handoffs.json`](../../tests/scenes/spec/handoffs.json) declares the wire names and ACK flags.
`tools/tests/scenes/test_handoff_vocabulary.py` checks the exact RN and Flutter subset against it.

- `subscription-enabled`, `subscription-disabled` and `connected` announce state. RN and Flutter
  write `handoff/NNN-<action>.req` (legacy `handoff/<action>`) and continue immediately. The file
  remains readable through the receipt until the next plan clears the directory. The mobile host
  neither dispatches nor acknowledges these gates. A passing step proves only that the app wrote it.
  The desktop `radio-indication`, `radio-ccc-disable-reject` and `radio-recovery` plans use these gates.
- Managed mobile RF uses `publish`, `hold-arm`, `hold-verify`, `hold-release`, `hold-reject`, `drop`,
  `withdraw` and `resume` for fixture work. The platform host handles `background` and `activate`.
  Commands wait for the matching `.ack` (legacy `<action>-applied`). A compound `background` with
  `publish` and `activate` gets one ACK after dwell, publication, settling and activation.
- `peer-withdraw` and `peer-return` require the direct fixture's ACK. RN and Flutter reject them
  and unknown names before writing a request. The mobile host never acknowledges them.

## 3. Prerequisites before touching hardware

- **Authorization**: physical-device and RF runs require explicit user authorization in the current
  session. Never flash firmware, reset a DK, toggle DUT Bluetooth, kill a foreign `adb` daemon, or
  close an unknown app implicitly.
- **Android phone**:
  - Single target device authorized over USB (`adb devices`), **screen unlocked and awake**, and the
    host app **stopped** beforehand. If a process is already running, stop the attempt and verify ownership.
  - Candidate APK built with fresh native artifacts (`just ffi::android-bleng-build`, plus rebuilt
    `frontends/dashboard` when testing Tauri).
  - The runner requires `--authorize-bluetooth-permissions`. RN also requires `--app-id` and
    `--activity`. Use `--use-root` only with explicit scope for test-host permissions and scene IPC.
  - Single scenes, probes and batches install the host APK with ordinary `adb shell pm install -r`.
    If Android blocks installation or requests approval, leave the prompt for the operator. Never
    retry as root or dismiss system prompts. Scene and batch verification requires the install
    receipt to record `use_root=false`, `test_only=false` and `grant=false`, even when the request
    authorizes root for permissions and IPC.
- **iPhone**:
  - Screen unlocked and awake (`ios-device-doctor` read-only preflight passes).
  - Signed physical-device `.app` built using local Xcode signing material (`blengine.local.toml`
    `[apple].development_team`; keychain unlock remains a human step).
- **nRF52840 Multifunction Fault v2 + BTP fixture (`dk_a` / `dk_b`)**:
  - Mapped in local `blengine.local.toml` with matching reviewed v2 contract and profile
    under `tests/peripherals/nrf52840/firmware/{contracts,profiles}/`.
  - `--output` must name a **non-existent** directory for every run (`-a`, `-b`, …); the runner
    refuses to overwrite prior evidence.

### Check the host and run identity

Each serial watcher records the latest accepted scene run ID in `bleng-scene-claim.txt` before execution. On restart it skips a matching abandoned plan or a run with an existing receipt. Use a new run ID for every attempt. The claim only records admission. A pass requires a verified receipt and cleanup.

Machine settings belong in the git-ignored `blengine.local.toml`. The template name is `blengine.local.example.toml`. The signing override is `BLENG_APPLE_DEVELOPMENT_TEAM`. Use the [session profile](../../tests/peripherals/nrf52840/README.md) for advertised names and readback data. The image contract describes the installed binary. RN and Flutter dual probes and the RN iOS system probe receive the selected peer names, read UUID and expected bytes in their `open` step. Rebuild those test hosts before using the new plan.

The iOS driver launches the host with `--bleng-test-run-id <uuid>` and verifies the native challenge response under `Documents/bleng-test-identity/<uuid>/`. Batched scenes share one launch identity. Verify each receipt against its own scene run ID. The RN project under `tests/consumers/react-native-bleng/ios/` uses the `BlengHost` scheme and builds `BlengHost.app` for devices. `BLENG_TEST_NAV` and `BLENG_TEST_CLOSE` are diagnostic logs. They cannot substitute for receipts.

For RF coordination diagnostics, Apple backend tests read the coordination directory from `BLENG_RF_COORDINATION`. Multi-peer settings use `BLENG_RF_MULTI_LINK`, `BLENG_RF_MULTI_PEERS` and `BLENG_RF_MULTI_FAULT`. Cancellation control notifications use the `dev.blengine.rf.control.` prefix. Let the corresponding driver generate fresh coordination data for each run.

## 4. Step-by-step execution commands

### Select the managed fixture

`scene` and `sequence` require an explicit `--fixture-backend`; all production, quick, gate and full examples below use `native` and the Rust DK inputs. There is intentionally no default, so a new run cannot silently select the legacy backend. `zephyr-v2` remains available only for an explicitly labeled reference/history replay with `--reference-only`, outside release and ABI closed-loop gates. For a Rust DK A, use the [native inputs](../../tests/peripherals/README.md#managed-scenes-with-the-rust-cli) instead of the Zephyr contract and port arguments. Both backends use the same scene catalog and `--tier` / `--only` ordering. A failed check ends the run without switching protocols.

The native session owns one App installation, launch and phone lease. Each scene has its own ID and DK owner. A read-only UART → SWD → UART check brackets every scene. The next scene starts from the verified closing snapshot. After phone release and complete replay, success publishes `index.json` and prints its SHA-256. Keep any `failed.json` and private sibling directory. For daily feedback use `--tier quick` (three scenes); it is deliberately not a gate. Use `--tier gate` before merge and `--tier full` for complete acceptance. The [speed report](reports/2026-12/2026-12-20-managed-speed.md) records the measured six-host quick/full timings and the separate historical failures.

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
# 1. Daily quick tier (io + disconnect + write-reject; repeat for each surface)
pixi run just flutter::consumer-android-managed-sequence \
  --fixture-backend native --tier quick \
  --output .work/flutter-android-managed/$(date +%F)-quick-a <admission flags>

# 2. Single-scene smoke (`scan`) — pick surface: rn | flutter | tauri
pixi run python -m tools.rf scene --surface flutter --platform android \
  --fixture-backend native --scene scan \
  --output .work/flutter-android-managed/$(date +%F)-scan \
  <device / candidate / fixture / --authorize-* flags; see --help>

# 3. Unattended 17-scene gate tier (`--tier gate`, excludes `recovery-ten` & OS-popup bonding)
pixi run just react-native::formal-host-android-managed-sequence \
  --fixture-backend native --tier gate \
  --output .work/android-native-sequence/$(date +%F)-rn-a <admission flags>

pixi run just flutter::consumer-android-managed-sequence \
  --fixture-backend native --tier gate \
  --output .work/flutter-android-managed/$(date +%F)-gate-a <admission flags>

pixi run just tauri::android-managed-sequence \
  --fixture-backend native --tier gate \
  --output .work/tauri-android-managed/$(date +%F)-gate-a <admission flags>

# 4. 10-cycle passive-disconnect endurance (`--only recovery-ten`, or `--tier full` for all 18)
pixi run python -m tools.rf sequence --surface flutter --platform android \
  --fixture-backend native --only recovery-ten \
  --output .work/flutter-android-managed/$(date +%F)-rec10 <admission flags>
```

### Step 3 — iOS physical RF with single-session batching (`--platform ios`)

On iOS, the production `managed-sequence` opens **one batched App session** (`open_ios_session`): it freezes,
installs, and launches the signed `.app` once, acquires one `IosRadioLease`
(`SCAN_OBSERVATION_SCOPE`), verifies the native challenge-response nonce once, and runs all selected
scenes sequentially while the Rust native fixture owner provides the managed DK session and each scene
gets its own sealed bundle (`phone_status=borrowed`). The legacy `zephyr-v2` runner remains a separate
reference/history path and is not part of this production sequence. At teardown, `session.json` records
the single phone release. See §5 for batch verification on both platforms.

```sh
# Run the 17-scene gate tier or full 18-scene suite in one batched iPhone session:
pixi run just react-native::formal-host-ios-managed-sequence \
  --fixture-backend native --tier full \
  --output .work/ios-native-sequence/$(date +%F)-rn-a <admission flags>

pixi run just flutter::consumer-ios-managed-sequence \
  --fixture-backend native --tier full \
  --output .work/flutter-ios-managed/$(date +%F)-full-a <admission flags>

pixi run just tauri::ios-managed-sequence \
  --fixture-backend native --tier full \
  --output .work/tauri-ios-managed/$(date +%F)-full-a <admission flags>

# Re-run specific scenes in canonical dependency order:
pixi run just flutter::consumer-ios-managed-sequence \
  --fixture-backend native --only inventory-adopt,cancel-connect,recovery \
  --output .work/flutter-ios-managed/$(date +%F)-subset-a <admission flags>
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

- A **scene pass** requires the declared app states, matching peer evidence and `cleanup_errors=[]`.
  With Zephyr v2 both runners print `scene_sequence=passed` before final session verification. For a batch, also
  check for `session=released` and exit code zero.
- **Pinned surface must fit without scrolling**: `action-ledger` is the bottom anchor of the pinned
  viewport; if a UI change pushes it off screen, the Android driver fails immediately with
  `PlanError: the pinned surface overflows the screen`. Fix the layout density rather than adding
  scroll gestures.
- **Timeouts are never valid capability answers**: platform-optional operations (`auto-connect`,
  `request-mtu`, `connection-priority`, `gatt-cache-refresh`, `bond`) must settle explicitly to
  `done` or `unsupported` carrying a `*.not_supported` code.

Record the candidate digest, phone, firmware, scene results and unexecuted scope in
`docs/testing/reports/YYYY-MM/YYYY-MM-DD-<topic>.md`.

### Offline replay

Use `python -m tools.rf.verify_native_mobile ROOT --managed` with the [pinned native replay inputs](../../tests/peripherals/README.md#managed-scenes-with-the-rust-cli) for a Rust session. The following `tools.rf.evidence` commands cover the Zephyr v2 bundles.

Run `pixi run python -m tools.rf.evidence <attempt_dir>` to verify **one sealed scene**.
For a borrowed Android or iOS scene, append `--session-root <output>/session/<session_id>`.
Standalone scenes also support `just react-native::formal-host-scan-verify <attempt_dir>`.
`manifest.json` must match the pinned `nrfix` version and wheel SHA-256. A sealed failure can
also yield `integrity_status=passed`. Check `status` separately. Replay leaves the host gate unchanged.

- For **manual Python replay**, start a fresh process. Enter
  [`tools.fixture_runtime.rf_runtime()`](../../tests/peripherals/README.md) before importing SDK
  consumers and stay inside it through `verify_scan_bundle()` or session verification.
  Checking files after import cannot verify the code already in memory.
- For a **whole batch**, pass the session directory and every successful child bundle to
  `verify_android_session()` or `verify_ios_session()`. Each verifier checks the shared release
  and replays every supplied bundle under one deadline. Each child must have a distinct `run_id`,
  borrow the same session and match its device, app and candidate digest. `result.json` alone
  cannot prove a child passed.
- For **historical records** with a missing or different wheel identity, `read_historical_scan_bundle()`
  checks the sealed inventory and hashes without requiring the current SDK. The recorded result
  remains `historical_inventory_only` and certifies neither current policy nor a borrowed session.

### Fault evidence

For `cancellation`, `write-reject`, `ccc-enable-reject` and `ccc-disable-reject`, check
`peer_hold` and `completed_handoffs` in `driver/record.json`. [Replay](../../tools/rf/fault_evidence.py)
checks the original ARM ticket, held request, decision and terminal firmware STATUS against the
frozen session and passive close. The target, bytes and boot must agree. Ordered handoffs, phase
receipts and the app's `action-ledger` must identify the affected operation. In `cancellation`,
the peer completes the held read (`COMMIT`) and the app cancels the queued second read.
In `write-reject`, the first pending write wait must report the ATT rejection and the retry
must succeed. A timeout or partial record cannot prove rejection.

## 6. Standalone mobile RF probes

Use `python -m tools.rf probe` for a single targeted experiment. `scene` and `sequence` select
from the 18-scene catalog. Probes run separately and do not count toward `smoke`, `gate` or `full`.

| `--probe` | Supported hosts | What a pass shows |
|---|---|---|
| `pair` | RN, Flutter and Tauri on Android and iOS | Two distinct links open. After reading A and disconnecting it, the app can still read B on the original link. No OS bonding is involved. |
| `overlap` | Same six combinations | The fixture holds a read on B while A completes a read. Releasing the hold lets the original B read finish without a retry. B survives the disconnect of A. |
| `permission` | Tauri on Android only | With a connected read held on A, revoking `BLUETOOTH_CONNECT` causes Android to terminate the bound test process. |
| `native` | RN, Flutter and Tauri on Android and iOS | DK A runs a pinned Rust fixture. Select one scene from the list below with `--scene`. |

Candidates 17 and 19 support the following groups.

- GATT operations and lifecycle — `io`, `descriptor-io`, `link-facts`, `disconnect`, `background`.
- Delivery and ATT decisions — `notification`, `indication`, `cancellation`, `write-reject`, `ccc-enable-reject`, `ccc-disable-reject`.
- Advertising and connection management — `scan`, `connect-failure`, `cancel-connect`, `auto-connect`, `inventory-adopt`.

Candidate 19 also supports `recovery` and `recovery-ten` with an `end-link` capable CLI. The App keeps the same owner for three or ten cycles. Each cycle ends after a successful read and an explicit fixture-side disconnect. See the [recovery report](reports/2026-12/2026-12-19-native-mobile-recovery.md).

For a [cross-stack comparison](../../tests/peripherals/README.md#compare-a-native-matrix-with-zephyr), pair the native v6 matrix with six managed Zephyr sequences using the same App builds, phones and DK A. The [candidate 22 report](reports/2026-12/2026-12-19-native-mobile-parity.md) shows why passing `link-facts` on each stack still requires comparing the actual write limits.

For [two Rust DKs](../../tests/peripherals/README.md#two-native-dks), pass both sets of frozen inputs. The [candidate 23 report](reports/2026-12/2026-12-20-native-mobile-dual-rust.md) covers two independent CLI processes, including a repeat after each host exited in turn.

For Rust DK A with Zephyr DK B, follow the [mixed dual-link probe guide](../../tests/peripherals/README.md#mixed-dual-link-probes). `native-pair` and `native-overlap` reuse the following App plans. Their [12-probe matrix](reports/2026-12/2026-12-19-native-mobile-dual.md) is separate from the single-board matrix.

For `pair` and `overlap`, RN and Flutter use `dualProbe` phases in per-run harness plans (`dual-link-survival` for `pair`,
`dual-att-progress` for `overlap`). `tools/rf/probe_native.py` builds the plan and checks the exact
sequence and receipt against the run ID. Tauri uses Dashboard steps from `tools/rf/probe_tauri.py`.
`tools/scenes/plan_schema.py` checks ordinary scene plans. Dynamic probe validation stays separate,
so `dualProbe` remains unavailable to ordinary scenes, including Tauri harness plans.

### Running a probe

Follow §3 and replace the quoted placeholders with the authorized device, candidate and canonical
USB identities from the `dk_a` / `dk_b` mappings. Use a fresh output directory each time. Both
dual-link probes require distinct DKs on separately leased ports and forbid `--authorize-revoke-connect`.
Every Android probe requires `--authorize-bluetooth-permissions --use-root` for test-host permissions
and scene IPC. Only `permission` requires explicit revocation authority. Both `permission` and `native` use DK A alone. For `native`, follow the [Rust CLI and image admission steps](../../tests/peripherals/README.md#mobile-probes-with-the-rust-cli).

```sh
pixi run python -m tools.rf probe --surface rn --platform ios --probe pair \
  --device "<udid>" --app "<host.app>" --app-tree-sha256 "<tree-hash>" \
  --dk-a-identity "<identity-a>" --dk-b-identity "<identity-b>" \
  --authorize-install --authorize-fixture-start --output .work/probes/rn-ios-pair-a

pixi run python -m tools.rf probe --surface flutter --platform android --probe overlap \
  --device "<serial>" --apk "<host.apk>" --apk-sha256 "<apk-hash>" \
  --dk-a-identity "<identity-a>" --dk-b-identity "<identity-b>" \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/flutter-android-overlap-a

pixi run python -m tools.rf probe --surface tauri --platform android --probe permission \
  --device "<serial>" --apk "<host.apk>" --apk-sha256 "<apk-hash>" \
  --dk-a-identity "<identity-a>" --authorize-revoke-connect \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/tauri-android-permission-a
```

### Reading probe evidence

Keep `plan.json`, `result.json`, `manifest.json` and the session and fixture records together.
Failures are sealed too. For `scope=mobile-rf-probe`, check `status=passed` and `cleanup_errors=[]` in `result.json`.
For `native`, verify `scope=nrfix-native-mobile-probe-v1` using `tools.rf.verify_native_mobile` with the matching Python boot reference and both SWD checks. See the [six-host baseline](reports/2026-12/2026-12-18-native-mobile.md), [36-probe matrix](reports/2026-12/2026-12-19-native-mobile-rejections.md) and [96-probe replay](reports/2026-12/2026-12-19-native-mobile-reconnect.md).
All probes retain `host_gate_status=pending`. The scene replay command in §5 does not certify probes.

- For `pair` and `overlap`, `receipt.json` must match the run, scene, driver and ordered steps,
  identify distinct links and the surviving B, confirm the frozen profile's read-only value and
  prove zero remaining resources at shutdown. `overlap` also requires fixture records for
  `hold-arm`, `hold-verify` and `hold-release` on the same B ticket.
- For `permission`, check the held read on A, `system-start.json` and `permission.json` for the
  exact process, denied CONNECT and OS exit reason 8 (`PERMISSION CHANGE`). The runner stops IPC
  before acknowledging the hold, then restores permissions during cleanup. A normal IPC receipt,
  timeout, forced stop or replacement process cannot establish this exit. Process death alone
  does not prove zero resources.
