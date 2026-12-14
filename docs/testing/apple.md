# Apple backend & iOS / macOS device validation

[English](apple.md) · [简体中文](apple.zh-CN.md)

## Architecture & scope

BLEngine ships **one** Apple BLE implementation: [`backends/apple`](../../backends/apple/README.md)
(`bleng-backend-apple`), a pure-Rust `bleng_core::BleBackend` written directly against CoreBluetooth
via `objc2` with zero Swift backend code and zero UniFFI backend handoff. It powers every Apple
surface:

- **macOS Desktop CLI & Daemon (`bleng-desktop`)**: linked behind `bleng/apple-backend` into
  `.work/cargo-target/apple`.
- **Tauri 2 (`tauri-plugin-bleng`)**: macOS (`bleng-desktop-window`, `.work/cargo-target/tauri-apple`)
  and iOS (`--features apple-backend`).
- **React Native iOS (`@blengine/react-native-bleng`)** & **Flutter iOS / macOS (`flutter_bleng`)**:
  assembled via `Central.nativeApple` inside the two-component `BlengFfi` native image
  (`bleng_core` + `bleng_ffi`). All three SwiftPM manifests reference the same static
  `BlengFfiNative.xcframework`. Flutter retains the symbols with a generated `CBlengFfiAnchor`
  on both platforms. The macOS slice targets macOS 12+ on arm64 and x86_64.

## Offline & physical-device gate map

### Hosted macOS and local software checks

[CI](../../.github/workflows/ci.yml) runs Apple backend tests, desktop link checks, Dashboard,
Tauri and offline stress checks on `macos-latest`. Both CI and the [release workflow](../../.github/workflows/release.yml)
use `pixi run -e apple-ci just` for `ffi::apple-bleng-package`, `package::apple`, `package::verify`
and `package::apple-smoke`. The smoke test builds the packed SwiftPM tree outside the checkout
for iOS Simulator and macOS with signing disabled. It provides no physical RF evidence.

The table also includes local checks for individual consumers.

| Command | What it proves |
|---|---|
| `pixi run cargo test -p bleng-backend-apple` | State machine, scan filters, GATT serialization, watchdog, and `restore.rs` unit tests |
| `pixi run just desktop::check-apple` | `bleng` and `bleng-desktop` compile cleanly with `apple-backend` |
| `pixi run just tauri::apple-window-gate` | Apple-linked Tauri workbench compiles into `.work/cargo-target/tauri-apple` with verified embedded UI |
| `pixi run just ffi::apple-bleng-package` | Two-component `BlengFfiNative.xcframework` stages cleanly with audited slices and UniFFI symbols |
| `pixi run just react-native::formal-host-ios-build` | Staged `BlengFfiNative.xcframework` compiles and links inside the RN 0.89+ SwiftPM iOS Simulator project (`Package.swift` + native tests) |
| `pixi run just flutter::consumer-macos-build` | Builds the debug app with dylib overrides unset and checks the linked FFI symbols against the generated anchor |
| `pixi run just flutter::macos-smoke` | Standalone test only. Explicitly loads `libbleng_ffi.dylib` to exercise `Central.nativeApple` start/close and retention outside the SwiftPM app |
| `pixi run just flutter::consumer-ios-sim-build` | Flutter iOS consumer links cleanly against staged `BlengFfi` on iOS Simulator |

### Local signing and physical-device gates

Use a private managed Mac for preflight, development signing and device tests. Use existing local
credentials for the designated test host. Keychain unlock and system consent require human action.
Run on the designated Mac or iPhone only with authorization and a fresh lease. Verify the candidate,
RF evidence and cleanup separately for each platform.

| Command | What it proves |
|---|---|
| `pixi run just apple::ios-device-doctor` | Read-only preflight of Xcode, configured Team ID, Apple Development certificate, or prebuilt `.app` entitlements |
| `pixi run just react-native::formal-host-ios-device-build <udid>` | Builds the signed RN iPhone candidate `BlengHost.app` using local signing material |
| `pixi run just flutter::consumer-ios-device-build` | Builds signed Release Flutter `Runner.app` using `[apple].development_team` from `blengine.local.toml` |
| `pixi run just desktop::apple-scan` / `apple-scenes` / `apple-faults` / `apple-two-peers` | Real Mac CoreBluetooth controller + browser consumer against 1–2 nRF52840 v2 BTP peers |
| `pixi run just tauri::scenes-radio` / `apple-radio-scenes` / `apple-radio-faults` / `apple-two-peers` | Real Mac CoreBluetooth controller + Tauri window (+ LaunchServices bundle TCC gates `bundle-radio-*`) |
| `pixi run just react-native::formal-host-ios-managed-sequence …` | Batched 18-scene physical iPhone RF suite on React Native (`--surface rn --platform ios`) |
| `pixi run just flutter::consumer-ios-managed-sequence …` | Batched 18-scene physical iPhone RF suite on Flutter (`--surface flutter --platform ios`) |
| `pixi run just tauri::ios-managed-sequence …` | Batched 18-scene physical iPhone RF suite on Tauri (`--surface tauri --platform ios`) |

## iPhone single-session batching

```mermaid
flowchart LR
    S1["1. Freeze .app & Lease"] --> S2["2. Install & Nonce Bind"]
    S2 --> S3["3. Run N Scenes (BTP)"]
    S3 --> S4["4. verify_ios_session"]
```

A managed iOS sequence opens **one** `open_ios_session`: one frozen `.app` tree, one `devicectl`
install and launch, one `IosRadioLease` (`SCAN_OBSERVATION_SCOPE`), one screen-awake check, and one
native challenge-response nonce bind. Each scene runs against its own fresh `DirectFixture` BTP
session and writes its own sealed bundle (`phone_status=borrowed`); `session.json` records the single
release and `verify_ios_session` validates session and scene bundles together. Design details live in
[`ios-scene-batching.md`](../research/react-native/ios-scene-batching.md).

## Signing preflight & keychain discipline

[`tools/platform/ios/preflight.py`](../../tools/platform/ios/preflight.py) inspects local signing
readiness without mutating keychain state, registering devices, or touching Apple accounts:

```sh
pixi run just apple::ios-device-doctor
pixi run just apple::ios-device-doctor prebuilt "$SIGNED_IOS_APP" "$IOS_UDID"
pixi run just apple::unlock-login-keychain   # human-only password entry when signing a new build
```

- `build-signing` mode correlates visible `codesigning` identities against public X.509 Team OU
  (`2.5.4.11`) rather than guessing from Common Name suffixes.
- `prebuilt` mode verifies `.app` content hash, code signature, and `application-identifier` /
  `get-task-allow` compatibility against an unexpired local provisioning profile (Apple TN2415).
- Never commit certificates, provisioning profiles, UDIDs, or Team IDs; store local overrides in
  git-ignored `blengine.local.toml`.

## Background restoration contract

`backends/apple/src/restore.rs` passes the app's bundle identifier as
`CBCentralManagerOptionRestoreIdentifierKey` **only** when `Info.plist` declares `bluetooth-central`
under `UIBackgroundModes` (requesting restoration without that background mode causes CoreBluetooth
to abort). Both the Rust decision logic and every shipped iOS `Info.plist`
(`tools/tests/platform/ios/test_ios_restoration_contract.py`) are tested offline. These checks cover
configuration only.

[Apple TN3115](https://developer.apple.com/documentation/technotes/tn3115-bluetooth-state-restoration-app-relaunch-rules)
lists both app crashes and removal from memory as eligible for background relaunch. The app must
have a pending Core Bluetooth request and the corresponding Bluetooth event must occur. A crash
alone guarantees nothing. User force-quit and Bluetooth power changes in Settings have separate
rules. See TN3115, including note 5 on AccessorySetupKit for iOS/iPadOS 26. Neither `devicectl`
termination nor a manual launch proves that iOS delivered `centralManager(_:willRestoreState:)`.

## Opt-in probes on a physical iPhone

These standalone experiments sit outside managed sequences and release gates. Use only a dedicated
test iPhone and DK-A under fresh exclusive leases. **Never use a user device.** Obtain explicit
scope for RF activity, installation, fixture startup and the specific disruption below. Routine RF
approval does not cover cycling the phone’s radio, changing permissions or crashing an app. Only a
human may answer system consent prompts. Stop if blocked and never automate or bypass consent.

Use the signed test host for the selected surface, its verified tree hash and a new output directory
per attempt. For `--timeout`, the Tauri restoration probe accepts 0 < seconds ≤ 2400 (default 360). The RN Settings probe reserves time for the system switch, reactivation, acknowledgement and cleanup. It requires 730 < seconds ≤ 2400 (default 830), including at least 730 seconds remaining when scene IPC begins.
Keep the entire attempt, including `plan.json`, `result.json`, `manifest.json`, session evidence and
`a-close.json`. Record the primary failure and any Settings, app, fixture or lease cleanup failures
in the attempt. Review `cleanup_errors` and verify cleanup before claiming success. Leave unknown
processes alone.

### Tauri • pending connection and system relaunch

```sh
pixi run python -m tools.rf.probe_ios_restore --surface tauri --platform ios --probe restore \
  --device "$IOS_UDID" --app "$SIGNED_IOS_APP" --app-tree-sha256 "$APP_TREE_SHA256" \
  --dk-a-identity "$DK_A_IDENTITY" --output "$NEW_OUTPUT" \
  --authorize-install --authorize-fixture-start --authorize-owned-crash
```

Authorize **one** `SIGABRT` attempt against the freshly verified, leased Tauri test process only.
The probe withdraws DK-A advertising, verifies a pending connection, backgrounds the host and
rechecks ownership before signaling. Require proof that the original process disappeared before
advertising resumed. Let iOS relaunch the host without manual intervention.

Require matching `boot` and `callback` receipts for this run from the same live replacement process,
with a new PID and boot identity. The boot record starts at zero retained peers and the backend’s
`willRestoreState` callback must report exactly one. A boot alone cannot establish restoration or
authorize terminating the replacement. Verify the single DK-A peer disconnect, passive fixture close,
owned app cleanup and lease release. The callback alone does not prove application-level adoption.

### React Native • same-owner loss and recovery

```sh
pixi run python -m tools.rf.probe_ios_loss --surface rn --platform ios --probe "$LOSS_PROBE" \
  --device "$IOS_UDID" --app "$SIGNED_IOS_APP" --app-tree-sha256 "$APP_TREE_SHA256" \
  --dk-a-identity "$DK_A_IDENTITY" --output "$NEW_OUTPUT" --xctestrun "$XCTESTRUN" \
  --authorize-install --authorize-fixture-start --authorize-settings-cycle
```

Choose one explicitly authorized Settings cycle per attempt. `radio` changes **device-wide**
Bluetooth power. `permission` changes only the RN test host’s existing Bluetooth grant. Supply an
existing `.xctestrun` for the signed Settings UI test runner. Start only with the selected switch
unambiguously **on**. Abort on an off or uncertain baseline. Require `hold-verify.json` confirming
a live DK-A link before the cycle and `settings.json` showing a successful runner exit and
`initial-on` → `observed-off` → `restored-on`. If restoration cannot be verified, record the failure
and flag the switch for human review.

Apply the [recovery evidence rules](../architecture/README.md). Keep the same `Central` and verify a new `ConnectionId` on explicit reconnect. A native manager change needs separate evidence. Record any subsequent cold start after process death separately as fresh-process.

Require the original process before reactivation and a matching four-step `receipt.json`
(`open` → `hold-verify` → `recover` → `close`). Verify the same read-only value on DK-A before and
after, `unrequested` termination of the old link, `poweredOff` or `unavailable` followed by
`poweredOn` with scan and connection authorized, a fresh connection and zero resources on close.
Confirmed process death requires `absence.json` and the process inventory. Record it as a failed
attempt even if Settings returned to on.
