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
| `pixi run just tauri::ios-build release` | Builds the signed Tauri workbench iOS app using `APPLE_DEVELOPMENT_TEAM` or `[apple].development_team` from `blengine.local.toml` |
| `pixi run just rf::rust-apple` | Layer 1 direct Rust RF (21 live scenes) driving macOS CoreBluetooth against 1–2 Rust/Embassy `nrfix` nRF52840 DKs |
| `pixi run just desktop::apple-scan` / `apple-scenes` / `apple-native-basic-scenes` | Real Mac CoreBluetooth controller + thin browser consumer UI/WebSocket smoke against a Rust `nrfix gatt` DK-A peer |
| `pixi run just tauri::scenes-radio` / `apple-native-basic-scenes` | Real Mac CoreBluetooth controller + thin Tauri window UI smoke (+ LaunchServices bundle TCC gates `bundle-radio-*`) |
| `pixi run just rf::sequence rn ios …` | Batched 18-scene physical iPhone RF suite on React Native (`--surface rn --platform ios`) |
| `pixi run just rf::sequence flutter ios …` | Batched 18-scene physical iPhone RF suite on Flutter (`--surface flutter --platform ios`) |
| `pixi run just rf::sequence tauri ios …` | Batched 18-scene physical iPhone RF suite on Tauri (`--surface tauri --platform ios`) |

## iPhone single-session batching

```mermaid
flowchart LR
    S1["1. Freeze .app & Lease"] --> S2["2. Install & Nonce Bind"]
    S2 --> S3["3. Run N Scenes (nrfix gatt)"]
    S3 --> S4["4. tools.rf.evidence"]
```

A managed iOS sequence opens **one** `open_ios_session`: one frozen `.app` tree, one `devicectl`
install and launch, one `IosRadioLease` (`SCAN_OBSERVATION_SCOPE`), one screen-awake check, and one
native challenge-response nonce bind. Each scene runs against its own fresh single-protocol
`nrfix gatt` session (`NrfixGattController`) and writes its own sealed v2 `bundle.json`; `session.json`
records preflight/postflight `nrfix inspect` idle proofs and the single phone release, and
`python -m tools.rf.evidence` validates session and scene bundles together. Design details live in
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

## Historical iPhone disruption probes

Earlier standalone disruption probes (`probe_ios_restore` for background relaunch after `SIGABRT` and
`probe_ios_loss` for Settings Bluetooth-power/permission cycling) were retired alongside the legacy
pre-single-track `tools/rf/` runners. Their sealed candidate reports remain preserved read-only under
[`docs/testing/reports/`](reports/README.md).

Active physical-iPhone verification runs through the single-protocol `nrfix gatt` managed sequences
(`tools.rf sequence`) and dual-DK probes (`python -m tools.rf probe --probe pair|overlap`). Routine
RF runs never cycle device radio power, revoke OS permissions, or crash an app; any future
disruption experiment requires explicit human scope, a dedicated test iPhone, and fresh leases.
