# `tests/consumers/react-native-bleng` — Formal React Native consumer & RF host

[English](README.md) · [简体中文](README.zh-CN.md)

Self-contained downstream test workbench and physical-device RF host for
[`@blengine/react-native-bleng`](../../../integrations/react-native-bleng/README.md). It consumes
the formal package boundary and staged native binary channels (`BlengFfiNative.xcframework` on iOS,
`dev.blengine:bleng` AAR on Android) without touching internal Rust crates or retired probes.

## Architecture & four verification layers

```mermaid
flowchart LR
    subgraph Host["Python Host (tools.rf)"]
        DRV["In-Process Driver"]
        FIX["NrfixGattController (nrfix gatt)"]
    end

    subgraph App["Formal RN Host App"]
        IPC["File IPC & Nonce"]
        SCN["src/sceneRunner.ts"]
        UI["Pinned Surface UI"]
        PKG["react-native-bleng"]
    end

    DRV -->|"bleng-scene.json"| IPC
    IPC --> SCN
    SCN --> UI
    UI --> PKG
    FIX <-->|"BLE Radio"| PKG
```

| Layer | Entry point | What it verifies |
|---|---|---|
| **1. Software UI & state machine (Jest)** | `just react-native::formal-host-test` | Mocks `createBlengCentral()` only (`src/**/*.test.[jt]s?(x)`): non-ready adapter snapshots, independent scan/connection authorization, serialized lifecycle clicks, `Tests → Current run → Evidence` view isolation, bounded 32-item summary, one-shot scan receipts, and honest `closedWithError` handling. |
| **2. Offline compile & R8 / SwiftPM gates** | `formal-host-check`, `formal-host-android-minify`, `formal-host-ios-build` | TypeScript + Android autolinking, R8-minified release APK DEX inspection (`minified_seam` 30/30 `BlengSeam` JNI methods), offline RN 0.89+ SwiftPM autolinking sync (`setup-apple-spm.js update`), and unsigned iOS Simulator `build-for-testing`. |
| **3. Native bridge & engine reload gates** | `formal-host-android-engine-reload`, `formal-host-android-companion-presence`, `formal-host-ios-native-test`, `formal-host-ios-ui-test` | Real `ReactHost.reload()` / `RCTHost` owner retirement across engine teardown, Android `CompanionDeviceService` presence transitions, and Hermes JSI host-object installation. |
| **4. Managed 18-scene physical RF lanes** | `formal-host-{android,ios}-managed-{scene,sequence}` | Physical Android phone or signed iPhone against an attested **Rust/Embassy `nrfix` nRF52840** fixture, driven in-process via atomic file IPC with zero Appium/WebDriverAgent/XCTest UI server, producing sealed v2 offline-verifiable bundles (`bundle.json` / `session.json`). |

## Workbench UI & pinned machine surface

`App`, `CommandConsole`, `ProbeConsole` and `ManualScan` use the [shared React Strict DOM UI](../../../frontends/workbench-ui/README.md)
for session navigation, initialization snapshots, pinned status, command rows, outcomes and
observation history. The host still owns JSI, owner reset and retirement, command admission and
registration. A sample line never becomes a second Connect action. Safe areas, the keyboard-dismiss
title, non-grouping accessible containers, `TextInput` and bounded scroll viewports stay native.

Metro and Jest use the native RSD export. Use `await userEvent.press(button)` to exercise the
native press sequence, including disabled controls. Tests check native `testID`, selection,
compact labels and command order separately from the in-process registry.

- **One run owner above navigation (`Tests → Current run → Evidence`)**: switching tabs only changes
  presentation; it never starts an owner, submits a command, cancels a wait, or clears evidence.
  Pending lifecycle transitions cannot overlap, and a nonterminal close failure retains the owner for
  explicit retry while terminal cleanup failures display `closedWithError` rather than claiming
  resource-zero.
- **Bounded in-memory evidence**: `Evidence` retains up to 32 recent action records (with an explicit
  omitted count) plus the initialization snapshot across `close()`, and `Current run` retains at most
  8 characteristic capabilities and 16-byte payload prefixes so UI state never pins unbounded native
  resources.
- **Shared `testID` contract (`src/ids.ts` & `frontends/scene-contract/`)**: every machine-read element
  (`run-status`, `action-ledger`, `notify-latest`, and declared controls) is pinned on screen without
  scrolling (guarded offline by `tools/tests/rf/test_workbench_ids.py` and at runtime on Android so
  off-viewport `ScrollView` children can never hide a required fact).

## App identity binding & active hardware ownership

Managed RF runners (`tools/rf/android_session.py` and `tools/rf/ios_runner.py`) compose an exclusive
phone lease, an active single-protocol `NrfixGattController` (`nrfix gatt`), and a fail-closed
native candidate binding (`*CandidateOwner.bind_native()`):

| Platform | How the runner proves it is talking to the exact reviewed candidate |
|---|---|
| **Android** | Verifies unique package UID, `--user 0`, and the installed single `base.apk` SHA-256 against `--apk-sha256` on every check (procfs denial, split APKs, or digest mismatch fail closed; running foreign PIDs are refused rather than adopted). |
| **iOS** | Binds managed `devicectl` install/launch receipts (`--app-tree-sha256`), CoreDevice PID/executable, and a native-only challenge-response nonce (`--bleng-test-run-id <UUID>` over `Documents/bleng-test-identity/<runId>/` + namespaced Darwin notifications, isolated from JS and preserved across RN reloads). Batched sequences open one `IosRadioLease` (`SCAN_OBSERVATION_SCOPE`) and verify session + scene bundles together via `verify_ios_session`. |

## Managed 18-scene RF catalog

Driven via `pixi run just react-native::formal-host-{android,ios}-managed-{scene,sequence}` (shared
across React Native, Flutter, and Tauri via `tools/rf/plans.py`):

| Scene | What it proves |
|---|---|
| `scan` | Bounded manual scan start, single advertisement pull, and explicit stop receipt |
| `notification` / `indication` | Negotiated subscription mode receipt and host-emitted payload delivery |
| `background` | Link and active subscription survive an OS background/foreground window |
| `io` | Characteristic read → write (with & without response) → read-back verification → RSSI |
| `link-facts` | MTU query/request, connection priority, and GATT cache refresh (or honest platform `not_supported`) |
| `disconnect` | Operator-initiated disconnect (`requested` attribution), subscription retirement, and control withdrawal |
| `descriptor-io` | Peer CCCD read/write lifecycle across subscription states (`off → on → cleared → written back`) |
| `inventory-adopt` | `connected`/`bonded`/`companion` inventories, `adoptPeripheral` + `adoptPlatform`, disconnect, and scan-free reconnect |
| `connect-failure` | Unanswerable connect settles as a typed failure rather than hanging until timeout |
| `cancel-connect` | Cancelling a standing connect while peer is absent leaves zero ghost link when advertising resumes |
| `auto-connect` | Standing auto-connect links only after the withdrawn peer returns (or honest platform `not_supported`) |
| `cancellation` | Queued read cancelled while peer holds the active read via `nrfix` fault hook, followed by clean recovery |
| `write-reject` | Firmware rejects an exact write (`ATT 0x0E`), peer value stays unchanged, subsequent write succeeds |
| `ccc-enable-reject` | Refused CCCD enable fails subscription cleanly; retry subscribes and delivers payloads |
| `ccc-disable-reject` | Refused CCCD disable leaves subscription active and delivering; retry disables cleanly |
| `recovery` / `recovery-ten` | 3 / 10 consecutive cycles on one owner: scan → link → GATT → read → peer-initiated `unrequested` drop + re-advertise |

Interactive OS pairing (`CreateBond` / `RemoveBond` on Android; `not_supported` refusal check on iOS)
is run separately via `formal-host-{android,ios}-manual-bonding` so unattended tiers never block on
system pairing dialogs.

## Commands

```sh
# 1. Explicit npm dependency setup (first checkout or lockfile update):
pixi run just react-native::formal-host-install

# 2. Offline software, R8 minification, and Simulator compile checks:
pixi run just react-native::formal-host-check
pixi run just react-native::formal-host-test
pixi run just react-native::formal-host-android-build          # debug APK + androidTest APK
pixi run just react-native::formal-host-android-build release  # bundled-JS release candidate APK
pixi run just react-native::formal-host-android-minify         # R8 release APK + 30/30 JNI seam audit
pixi run just react-native::formal-host-ios-build              # use `true` to allow SwiftPM cache downloads

# 3. Simulator / device native contract & reload gates (explicit target ID required):
pixi run just react-native::formal-host-ios-native-test <SIMULATOR_UDID>
pixi run just react-native::formal-host-ios-ui-test <SIMULATOR_UDID>
pixi run just react-native::formal-host-android-companion-presence <ADB_SERIAL>
pixi run just react-native::formal-host-android-engine-reload <ADB_SERIAL>

# 4. Physical-device 18-scene RF & offline bundle verification:
pixi run just rf::sequence rn android --help
pixi run just rf::sequence rn ios --help
pixi run just rf::verify <ATTEMPT_DIR>
```
