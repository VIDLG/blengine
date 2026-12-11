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
  (`bleng_core` + `bleng_ffi`).

## Offline & physical-device gate map

### Offline gates (no radio, no phone lease, no code signing)

| Command | What it proves |
|---|---|
| `pixi run cargo test -p bleng-backend-apple` | State machine, scan filters, GATT serialization, watchdog, and `restore.rs` unit tests |
| `pixi run just desktop::check-apple` | `bleng` and `bleng-desktop` compile cleanly with `apple-backend` |
| `pixi run just tauri::apple-window-gate` | Apple-linked Tauri workbench compiles into `.work/cargo-target/tauri-apple` with verified embedded UI |
| `pixi run just ffi::apple-bleng-package` | Two-component `BlengFfiNative.xcframework` stages cleanly with audited slices and UniFFI symbols |
| `pixi run just react-native::formal-host-ios-build` | Staged `BlengFfiNative.xcframework` compiles and links inside the RN 0.89+ SwiftPM iOS Simulator project (`Package.swift` + native tests) |
| `pixi run just flutter::macos-smoke` | Live macOS `libbleng_ffi.dylib` load, `Central.nativeApple` start/close, and retain/retire registry |
| `pixi run just flutter::consumer-ios-sim-build` | Flutter iOS consumer links cleanly against staged `BlengFfi` on iOS Simulator |

### Physical-device & radio gates (explicit authorization & lease required)

| Command | What it proves |
|---|---|
| `pixi run just apple::ios-device-doctor` | Read-only preflight of Xcode, configured Team ID, Apple Development certificate, or prebuilt `.app` entitlements |
| `pixi run just react-native::formal-host-ios-device-build <udid>` | Builds signed RN iPhone candidate using local signing material |
| `pixi run just flutter::consumer-ios-device-build` | Builds signed Release Flutter `Runner.app` using `[apple].development_team` from `blehub.local.toml` |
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
  git-ignored `blehub.local.toml`.

## Background restoration contract

`backends/apple/src/restore.rs` passes the app's bundle identifier as
`CBCentralManagerOptionRestoreIdentifierKey` **only** when `Info.plist` declares `bluetooth-central`
under `UIBackgroundModes` (requesting restoration without that background mode causes CoreBluetooth
to abort). Both the Rust decision logic and every shipped iOS `Info.plist`
(`tools/tests/platform/ios/test_ios_restoration_contract.py`) are tested offline. Because iOS only
delivers `centralManager(_:willRestoreState:)` after an OS-initiated memory-pressure termination
(never after `devicectl` process kill), offline plist tests prove configuration correctness, not live
system relaunch restoration.
