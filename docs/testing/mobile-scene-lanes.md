# Mobile in-process RF scene lanes (React Native, Flutter, Tauri × Android, iOS)

[English](mobile-scene-lanes.md) · [简体中文](mobile-scene-lanes.zh-CN.md)

This guide explains how the unified **3×2 mobile verification lanes** (`rn`, `flutter`, `tauri` ×
`android`, `ios`) work, what each tier proves, and the exact order to execute them when physical
phones and an **nRF52840 Rust/Embassy (`nrfix`)** peripheral are attached.

## 1. Execution order at a glance

```mermaid
flowchart LR
    S1["1. Offline & R8 Gates"] --> S2["2. Phone & DK Preflight"]
    S2 --> S3["3. Single scan Smoke"]
    S3 --> S4["4. Gate Tier (17 Scenes)"]
    S4 --> S5["5. 10-Cycle Recovery"]
    S5 --> S6["6. Offline Verify (just rf::verify)"]
```

## 2. Three surfaces over one `tools.rf` 18-scene kernel

All three mobile frameworks share the declarative 18-scene catalog in `tools/rf/plans.py`, the
42-field `run-status` + `action-ledger` vocabulary in
[`frontends/scene-contract/`](../../frontends/scene-contract/README.md), and atomic file IPC
(`bleng-scene.json` / `bleng-scene-receipt-<run_id>.json`). None of them use Appium, WebDriverAgent, or an
external UI-automation server.

| Surface (`--surface`) | Consumer host directory | Managed RF entry points | In-process runner |
|---|---|---|---|
| **React Native** (`rn`) | [`tests/consumers/react-native-bleng`](../../tests/consumers/react-native-bleng/README.md) | `just rf::{scene,sequence} rn {android,ios}` | `src/sceneRunner.ts` + `SceneBridgeModule.kt` / iOS `Documents/` |
| **Flutter** (`flutter`) | [`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.md) | `just rf::{scene,sequence} flutter {android,ios}` | `lib/scene/scene_runner.dart` + atomic file IPC |
| **Tauri 2** (`tauri`) | [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.md) | `just rf::{scene,sequence} tauri {android,ios}` (+ fake-backend software gate `just tauri::{android,ios}-scenes`) | Tauri WebView + `tauri-plugin-bleng` + atomic file IPC |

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
- Managed mobile RF uses `publish`, `hold-arm`, `hold-verify`, `hold-release`, `hold-reject`, `drop`,
  `withdraw` and `resume` for fixture work. The platform host handles `background` and `activate`.
  Commands wait for the matching `.ack` (legacy `<action>-applied`). A compound `background` with
  `publish` and `activate` gets one ACK after dwell, publication, settling and activation.
- Unknown or retired handoff names are rejected by RN and Flutter before writing a request.

## 3. Prerequisites before touching hardware

- **Authorization**: physical-device and RF runs require explicit user authorization in the current
  session. Never flash firmware, reset a DK, toggle DUT Bluetooth, kill a foreign `adb` daemon, or
  close an unknown app implicitly.
- **Android phone**:
  - Single target device authorized over USB (`adb devices`), **screen unlocked and awake**, and the
    host app **stopped** beforehand. If a process is already running, stop the attempt and verify ownership.
  - Candidate APK built with fresh native artifacts (`just ffi::android-bleng-build`, plus rebuilt
    `frontends/dashboard` when testing Tauri).
  - The runner requires `--authorize-bluetooth-permissions`, `--app-id`, and `--activity` on all
    Android surfaces (`rn`, `flutter`, `tauri`). Use `--use-root` only with explicit scope for
    test-host permissions and scene IPC.
  - Single scenes, probes and batches install the host APK with ordinary `adb shell pm install -r`.
    If Android blocks installation or requests approval, leave the prompt for the operator. Never
    retry as root or dismiss system prompts. Scene and batch verification requires the install
    receipt to record `use_root=false`, `test_only=false` and `grant=false`, even when the request
    authorizes root for permissions and IPC.
- **iPhone**:
  - Screen unlocked and awake (`ios-device-doctor` read-only preflight passes).
  - Signed physical-device `.app` built using local Xcode signing material (`blengine.local.toml`
    `[apple].development_team`; keychain unlock remains a human step).
- **nRF52840 Rust/Embassy (`nrfix`) fixture (`dk_a` / `dk_b`)**:
  - Mapped in local `blengine.local.toml` with matching pinned manifest and frozen profile
    under `tests/peripherals/nrf52840/firmware/profiles/`.
  - `--output` must name a **non-existent** directory for every run (`-a`, `-b`, …); the runner
    refuses to overwrite prior evidence.

### Check the host and run identity

Each serial watcher records the latest accepted scene run ID in `bleng-scene-claim.txt` before execution. On restart it skips a matching abandoned plan or a run with an existing receipt. Use a new run ID for every attempt. The claim only records admission. A pass requires a verified receipt and cleanup.

Machine settings belong in the git-ignored `blengine.local.toml`. The template name is `blengine.local.example.toml`. The signing override is `BLENG_APPLE_DEVELOPMENT_TEAM`. Use the [session profile](../../tests/peripherals/nrf52840/README.md) for advertised names and readback data. The image contract describes the installed binary. RN and Flutter dual probes and the RN iOS system probe receive the selected peer names, read UUID and expected bytes in their `open` step. Rebuild those test hosts before using the new plan. RF harnesses never hardcode UUIDs, advertised names or handles; derive them from the session profile.

The iOS driver launches the host with `--bleng-test-run-id <uuid>` and verifies the native challenge response under `Documents/bleng-test-identity/<uuid>/`. Batched scenes share one launch identity. Verify each receipt against its own scene run ID. The RN project under `tests/consumers/react-native-bleng/ios/` uses the `BlengHost` scheme and builds `BlengHost.app` for devices. `BLENG_TEST_NAV` and `BLENG_TEST_CLOSE` are diagnostic logs. They cannot substitute for receipts.

For RF coordination diagnostics, Apple backend tests read the coordination directory from `BLENG_RF_COORDINATION`. Multi-peer settings use `BLENG_RF_MULTI_LINK`, `BLENG_RF_MULTI_PEERS` and `BLENG_RF_MULTI_FAULT`. Cancellation control notifications use the `dev.blengine.rf.control.` prefix. Let the corresponding driver generate fresh coordination data for each run.

## 4. Step-by-step execution commands

### Select the managed fixture

`scene` and `sequence` require an explicit `--fixture-backend native` and the Rust DK inputs (`zephyr-v2` and `--reference-only` are retired). There is intentionally no default backend. For a Rust DK A, use the [native inputs](../../tests/peripherals/README.md#managed-scenes-with-the-rust-cli). A failed check ends the run without switching protocols.

The native session owns one App installation, launch and phone lease. Each scene has its own ID and DK owner. Preflight `nrfix inspect` runs once before opening the session and postflight `nrfix inspect` runs once after closing it; each scene seals `<scene>/bundle.json` from its verified closing `WireInspection`. After phone release and complete self-verification, success seals `session.json` and prints `managed_native=passed`. For daily feedback use `--tier quick` (three scenes); it is deliberately not a gate. Use `--tier gate` before merge and `--tier full` for complete acceptance. The [speed report](reports/2026-12/2026-12-20-managed-speed.md) records the measured six-host quick/full timings and the separate historical failures.

### Step 1 — Run hardware-free gates & R8 seam audits first

Catch pure software, binding, or ProGuard/R8 regressions offline before taking a hardware lease:

```sh
pixi run just test::tools                            # scene catalog, fixture protocol, runner guards
pixi run just binding::api-parity                    # RN / Tauri / Flutter API & failure parity
pixi run just react-native::formal-host-android-minify # RN R8 release APK: 33/33 BlengSeam JNI methods
pixi run just flutter::gate                          # Flutter bindings + analyze + unit & widget tests
pixi run just flutter::consumer-android-minify       # Flutter R8 release APK: 33/33 BlengSeam JNI methods
pixi run just tauri::gate                            # Tauri plugin, workbench, quickstart & plan guards
```

### Step 2 — Android physical RF (`--platform android`)

Android enforces a **5 scans per 30 seconds** per-app OS throttle. Back-to-back manual single-scene
invocations that start scanning within 30 s will silently receive zero advertisements on the 6th
scan; `just rf::sequence` automatically spaces scan-heavy scenes to stay clear of the OS throttle.
Note that `just rf::{scene,sequence}` injects `--fixture-backend native` automatically, while direct
`python -m tools.rf {scene,sequence}` invocations require it explicitly.

```sh
# 1. Daily quick tier (io + disconnect + write-reject; repeat for each surface)
pixi run just rf::sequence flutter android \
  --tier quick \
  --output .work/flutter-android-managed/$(date +%F)-quick-a <admission flags>

# 2. Single-scene smoke (`scan`) — pick surface: rn | flutter | tauri
pixi run python -m tools.rf scene --surface flutter --platform android \
  --fixture-backend native --scene scan \
  --output .work/flutter-android-managed/$(date +%F)-scan \
  <device / candidate / fixture / --authorize-* flags; see --help>

# 3. Unattended 17-scene gate tier (`--tier gate`, excludes `recovery-ten`)
pixi run just rf::sequence rn android \
  --tier gate \
  --output .work/android-native-sequence/$(date +%F)-rn-a <admission flags>

pixi run just rf::sequence flutter android \
  --tier gate \
  --output .work/flutter-android-managed/$(date +%F)-gate-a <admission flags>

pixi run just rf::sequence tauri android \
  --tier gate \
  --output .work/tauri-android-managed/$(date +%F)-gate-a <admission flags>

# 4. 10-cycle passive-disconnect endurance (`--only recovery-ten`, or `--tier full` for all 18)
pixi run python -m tools.rf sequence --surface flutter --platform android \
  --fixture-backend native --only recovery-ten \
  --output .work/flutter-android-managed/$(date +%F)-rec10 <admission flags>
```

### Step 3 — iOS physical RF with single-session batching (`--platform ios`)

On iOS, the production `just rf::sequence` opens **one batched App session** (`open_ios_session`): it freezes,
installs, and launches the signed `.app` once, acquires one `IosRadioLease`
(`SCAN_OBSERVATION_SCOPE`), verifies the native challenge-response nonce once, and runs all selected
scenes sequentially while `NrfixGattController` (`nrfix gatt`) owns one fresh DK session per scene and
seals `<scene>/bundle.json`. At teardown, postflight `nrfix inspect` and the single phone release are
sealed into `session.json`. See §5 for offline verification on both platforms.

```sh
# Run the 17-scene gate tier or full 18-scene suite in one batched iPhone session:
pixi run just rf::sequence rn ios \
  --tier full \
  --output .work/ios-native-sequence/$(date +%F)-rn-a <admission flags>

pixi run just rf::sequence flutter ios \
  --tier full \
  --output .work/flutter-ios-managed/$(date +%F)-full-a <admission flags>

pixi run just rf::sequence tauri ios \
  --tier full \
  --output .work/tauri-ios-managed/$(date +%F)-full-a <admission flags>

# Re-run specific scenes in canonical dependency order:
pixi run just rf::sequence flutter ios \
  --only inventory-adopt,cancel-connect,recovery \
  --output .work/flutter-ios-managed/$(date +%F)-subset-a <admission flags>
```

If an iOS sequence is interrupted (`Ctrl-C`) while a link is still active, iOS `bluetooth-central`
may keep the BLE link alive in the background and the next fixture start will fail closed with
`fixture startup refuses an unowned connected peer`. Terminate only the owned test app
(`just react-native::formal-host-ios-release-app`), archive the interrupted observation lease
(`python -m tools.platform.ios.radio_lease archive-observation … --authorize-archive`), and verify
`peer_present=false` on the DK before starting a fresh run.

## 5. Verdict & interpretation rules

- A **scene pass** requires the declared app states, matching single-protocol `nrfix gatt` closing
  `WireInspection` (`mode == 0`, `active_connections == 0`, `active_fault_rules == 0`), and
  `cleanup_errors=[]`. `managed_native` prints `managed_native=passed` after sealing and
  self-verifying `session.json`.
- **Pinned surface must fit without scrolling**: `action-ledger` is the bottom anchor of the pinned
  viewport; if a UI change pushes it off screen, the Android driver fails immediately with
  `PlanError: the pinned surface overflows the screen`. Fix the layout density rather than adding
  scroll gestures.
- **Timeouts are never valid capability answers**: platform-optional operations (`auto-connect`,
  `request-mtu`, `phy-query`, `phy-request`, `connection-priority`, `gatt-cache-refresh`, `bond`)
  must settle explicitly to `done` or `unsupported` carrying a `*.not_supported` code.

Record the candidate digest, phone, firmware, scene results and unexecuted scope in
`docs/testing/reports/YYYY-MM/YYYY-MM-DD-<topic>.md`.

### Offline replay

Run `pixi run python -m tools.rf.evidence <scene_or_session_dir>` (or
`just rf::verify <dir>`) to perform fail-closed offline verification of
either a single scene bundle (`bundle.json`) or a batched sequence (`session.json` + every child
`bundle.json`). Verification checks:

- `tools.fixture_runtime.rf_runtime()` admission of the pinned pure-Rust PyO3 `nrfix` wheel;
- for each scene, SHA-256-pinned `driver/record.json`, App receipts and `fixture.json`, matching
  run identity, the canonical observation trace and a clean closing inspection;
- for a session, distinct child `run_id`s, the selected order, phone release and matching
  `image_sha256` and `profile_sha256` across preflight, child closes and postflight;
- for fault scenes, the single-link and operation evidence below. A scene bundle alone cannot
  prove the session's preflight, postflight or phone release.

### Fault evidence

For all four fault scenes, offline verification rebuilds the expected plan from the digest-matched frozen profile. It checks the complete App step sequence, re-derives each phase and its observations from the raw receipt using the live checks, and compares them to the sealed records. Matching hashes and a topology snapshot alone are not evidence of a refusal, recovery or delivered value.

**One connection per fault scene.** Only `cancellation`, `write-reject`, `ccc-enable-reject`
and `ccc-disable-reject` run `nrfix gatt --persistent false`. With the default persistent `nrfix` session,
the DK resumes advertising on disconnect and can reuse `conn_id` within the same `generation`.
The pair identifies a slot in a lease, not a unique connection. With persistence off the DK
returns to idle on disconnect. The [controller](../../tests/peripherals/nrf52840/nrfix_controller.py)
also rejects a second `peer-connected`, even with identical IDs. Other scenes, including
`recovery` and `recovery-ten`, retain automatic advertising. `fixture.json` records the host
option `persistent: false` as a JSON boolean, not a field reported by the radio.

The [live check](../../tools/rf/peer_hold.py) and [offline verifier](../../tools/rf/evidence.py)
use the same rules for `driver/record.json` → `peer_hold`:

- Match the redacted `connected` event, `held` and `terminal` by `conn_id`, lease `generation`
  and nondecreasing `timestamp_us`. Match `seq` on the held and completed events and host hold
  actions. Require both `arm-fault` and `resolve-fault` ACKs. ACKs identify the command, not the
  radio outcome; the resolve ACK and terminal can arrive in either order.
- Check the actual `fault-held.operation` and resolve its role through this run's inspection
  `handles`. A CCC write targets the CCCD, not the characteristic value. Check `value_len`:
  zero for a read, the declared write length for a write, two bytes for CCC. `requested_hex`
  is intent only (`value_capture: "length-only"`); the `nrfix-gatt-v1` event does not report the held bytes.
- Require `fault-completed` with matching `decision`, numeric `outcome` and `att_code`.
  `cancellation` commits the first read (`commit`, `1`, `0`) while the App cancels the queued
  read. The refusal scenes require `reject`, `2`, `14`. A timeout cannot prove rejection.

The [scene observations](../../tools/rf/observations/) check the App's phase receipts and
`action-ledger` separately. For `write-reject`, the first pending write must fail with the
peer's ATT status and leave the value unchanged. The retry must succeed and read back correctly.

Replay checks `session_id` and matches `completed_handoffs` against the ordered `host_actions`
in `fixture.json`. It compares the frozen `fault_target` with the App's topology and, for a
write, its input. `advertising_event` and `closing_inspection` must agree on `generation` and
`database_epoch`. In a batch containing faults, the handle table must match across preflight,
fault scene closes and postflight. Each scene opens one DK lease, advancing the generation by
one (skip zero on wrap); `inspect` does not advance it.

Keep failed attempts and older candidate evidence unchanged. Missing witnesses fail current
verification; never backfill them or reuse the output directory.

## 6. Standalone mobile RF probes

Use `python -m tools.rf probe` for a single targeted experiment. `scene` and `sequence` select
from the 18-scene catalog. Probes run separately and do not count toward `smoke`, `gate` or `full`.

| `--probe` | Supported hosts | What a pass shows |
|---|---|---|
| `pair` | RN, Flutter and Tauri on Android and iOS | Two distinct links open. After reading A and disconnecting it, the app can still read B on the original link. No OS bonding is involved. |
| `overlap` | Same six combinations | The fixture holds a read on B while A completes a read. Releasing the hold lets the original B read finish without a retry. B survives the disconnect of A. |
| `permission` | Tauri on Android only | With a connected read held on A, revoking `BLUETOOTH_CONNECT` causes Android to terminate the bound test process. |

Single-scene runs over a Rust DK now run directly through `python -m tools.rf scene --fixture-backend native --scene <name> …` (covering all 18 catalog scenes, including `recovery` and `recovery-ten`).

For [two Rust DKs](../../tests/peripherals/README.md), configure both `dk_a` and `dk_b` in `blengine.local.toml` and pass `--native-cli <cli> <sha256>` plus both frozen manifests (`--manifest-a <path> <sha256>` and `--manifest-b <path> <sha256>`).

For `pair` and `overlap`, RN and Flutter use `dualProbe` phases in per-run harness plans (`dual-link-survival` for `pair`,
`dual-att-progress` for `overlap`). `tools/rf/probe_native.py` builds the plan and checks the exact
sequence and receipt against the run ID. Tauri uses Dashboard steps from `tools/rf/probe_tauri.py`.
`tools/scenes/plan_schema.py` checks ordinary scene plans. Dynamic probe validation stays separate,
so `dualProbe` remains unavailable to ordinary scenes, including Tauri harness plans.

### Running a probe

Follow §3 and replace the quoted placeholders with the authorized device, candidate, and pinned
`nrfix` CLI / manifest inputs (DK ports and J-Link serials resolve from `blengine.local.toml` or
`--config`). Use a fresh output directory each time. Dual-link probes (`pair`, `overlap`) require
distinct DKs on separately leased ports (`--manifest-a` and `--manifest-b`). Every Android probe
requires `--app-id`, `--activity`, and `--authorize-bluetooth-permissions --use-root` for test-host
permissions and scene IPC. Every iOS probe requires `--team` and `--identity`. `permission` uses DK A alone.

```sh
pixi run python -m tools.rf probe --surface rn --platform ios --probe pair \
  --device "<udid>" --app "<host.app>" --app-tree-sha256 "<tree-hash>" \
  --team "<team-id>" --identity "<Apple Development: ...>" \
  --native-cli "<nrfix>" "<cli-sha256>" \
  --manifest-a "<manifest-a.json>" "<manifest-a-sha256>" \
  --manifest-b "<manifest-b.json>" "<manifest-b-sha256>" \
  --authorize-install --authorize-fixture-start --output .work/probes/rn-ios-pair-a

pixi run python -m tools.rf probe --surface flutter --platform android --probe overlap \
  --device "<serial>" --apk "<host.apk>" --apk-sha256 "<apk-hash>" \
  --app-id "<app-id>" --activity "<activity>" \
  --native-cli "<nrfix>" "<cli-sha256>" \
  --manifest-a "<manifest-a.json>" "<manifest-a-sha256>" \
  --manifest-b "<manifest-b.json>" "<manifest-b-sha256>" \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/flutter-android-overlap-a

pixi run python -m tools.rf probe --surface tauri --platform android --probe permission \
  --device "<serial>" --apk "<host.apk>" --apk-sha256 "<apk-hash>" \
  --app-id "<app-id>" --activity "<activity>" \
  --native-cli "<nrfix>" "<cli-sha256>" \
  --manifest-a "<manifest-a.json>" "<manifest-a-sha256>" \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/tauri-android-permission-a
```

### Reading probe evidence

Keep `plan.json`, `receipt.json`, and `probe-result.json` (which records clean `WireInspection`
closes for DK-A and DK-B) together. Probes stay separate from the 18-scene `smoke` / `gate` /
`full` sequences. All probes retain `host_gate_status=pending`. The scene replay command in §5 does
not certify probes.

- For `pair` and `overlap`, `receipt.json` must match the run, scene, driver and ordered steps,
  identify distinct links and the surviving B, confirm the frozen profile's read-only value and
  prove zero remaining resources at shutdown. `overlap` also requires fixture records for
  `hold-arm`, `hold-verify` and `hold-release` on the same B ticket.
- For `permission`, check the held read on A, `system-start.json` and `permission.json` for the
  exact process, denied CONNECT and OS exit reason 8 (`PERMISSION CHANGE`). The runner stops IPC
  before acknowledging the hold, then restores permissions during cleanup. A normal IPC receipt,
  timeout, forced stop or replacement process cannot establish this exit. Process death alone
  does not prove zero resources.
