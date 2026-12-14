# Changelog

English | [简体中文](CHANGELOG.zh-CN.md)

All notable changes to BLEngine are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning](https://semver.org/).

> During release packaging (`just package::release`), the matching section of this file and
> [`CHANGELOG.zh-CN.md`](CHANGELOG.zh-CN.md) are automatically assembled into GitHub Release notes
> (`dist/release/<version>/RELEASE.md`).

## [0.3.0] - 2026-12-15

### Added

- React Native and Flutter GATT sessions now expose `awaitInvalidated()`. Tauri adds
  `awaitGattInvalidated()`. You can detect a stale database without a notification subscription,
  retry a timed-out wait, and rediscover on a live link.
- Android 13 and later can read a characteristic while its subscription is stable. Read replies
  and notifications use separate value snapshots. Apple and Android 12 retain exclusive access.

### Changed

- **Desktop protocol 11 requires upgrading the daemon and client together.** Cancellation can
  target a `requestId`, notification values identify their `subscription`, and `gattInvalidated`
  names the affected connection and session. The handshake rejects older protocol versions.
- Upgrade the bindings and native binaries together. The GATT invalidation API adds native
  symbols. Contributors should rename `blehub.local.toml` to `blengine.local.toml` and migrate
  local overrides to `BLENG_` using the new template.

### Fixed

- Apple can recover from adapter loss by replacing the CoreBluetooth manager once it is safe.
  Retired callbacks and late notification values can no longer satisfy a new operation.
- Android now finishes pending notification cleanup before admitting more native I/O on that
  link. Unrelated links can continue to operate.
- Release checks now build the packaged SwiftPM tree and exercise the published package layout
  with isolated consumers.

## [0.2.1] - 2026-12-11

### Added

- **Flutter SwiftPM support (iOS & macOS)**: Added `ios/flutter_bleng/Package.swift` and
  `macos/flutter_bleng/Package.swift` (Flutter `>= 3.44.0`) with a mechanically generated
  `CBlengFfiAnchor` C symbol table so all 336 Dart FFI and lifecycle retention symbols survive
  static linking and Release `DEAD_CODE_STRIPPING = YES` without `-force_load` or SwiftPM
  `unsafeFlags`.
- **SwiftPM Apple packaging (`dist swiftpm`)**: Added `just package::flutter-spm-manifest` alongside
  `just package::rn-spm-manifest` to render release-ready `.binaryTarget(url:, checksum:)` manifests
  pointing at `BlengFfiNative-<version>.xcframework.zip`.

### Changed

- **React Native 0.89.0 + SwiftPM**: Upgraded `@blengine/react-native-bleng`, quickstart, and the
  formal iOS consumer host to React Native `0.89.0` (`@react-native/community-cli-plugin@0.89.0`,
  `@react-native-community/cli@21.1.2`) and migrated the formal iOS host to RN 0.89 SwiftPM
  autolinking (`BleHubBlengHost.xcodeproj` + `ReactNativeSPM`).
- **Unified Apple staging**: Namespaced static-library XCFramework headers under
  `Headers/BlengFfiNative/` to prevent Xcode `ProcessXCFramework` modulemap collisions with
  `ReactNativeHeaders.xcframework`, and staged `BlengFfiNative.xcframework` directly from
  `.work/staged/apple-bleng` for both React Native and Flutter.
- **Release pipeline**: Replaced `dist podspec` with `dist swiftpm` in `tools/packaging/dist.py`,
  `just/package/mod.just`, and `.github/workflows/release.yml`.

### Removed

- Retired CocoaPods across Flutter (`ios/flutter_bleng.podspec`, `macos/flutter_bleng.podspec`,
  `Podfile`, `Runner.xcworkspace`) and React Native host tooling (`Podfile`, `Podfile.lock`,
  `Gemfile`, `ios_pod_*.{py,rb}`, `BlengFfi.podspec`, `.work/staged/apple-bleng-react-native`).
  `integrations/react-native-bleng/BlengReactNative.podspec` is reduced to a 14-line discovery stub
  solely for `@react-native-community/cli-config-apple@21.x` autolinking discovery.

## [0.2.0] - 2026-12-10

### Added

- **Developer gate hooks (`lefthook`)**: Added `lefthook.yml` with parallel `pre-commit` checks
  (Rust/Python/Just formatting, Ruff lint, Mermaid validation, version sync, API parity, ABI freeze
  inventory) and `pre-push` checks (full lint + 6-file ABI snapshot verification).
- **Single-source version sync**: Derived build-script and Gradle publication versions dynamically
  from the root `VERSION` file (`android_aar.py`, `stage_apple.py`, `build.gradle.kts`, host
  `build.gradle`), guarded by `just package::version-check` in CI and Release workflows.

### Changed

- **Cross-platform API unification (RN / Tauri / Flutter)**:
  - **React Native**: Flattened `UbrnCentral` + `CentralFacade` into `CentralOwner`, converted
    zero-arg getters to readonly properties, moved public types into `src/types/`, unified `close()`
    on `Promise<void>` + `isClosed`, added `events()` `AsyncIterable` on all pull lanes, and aligned
    closed-owner refusals on `central.closed` / `bridge_failure`.
  - **Tauri**: Aligned `DEFAULT_TIMEOUT_MS` to `10_000` ms, renamed `adopt_platform` to
    `begin_adopt_platform`, unwrapped `CancelOutcome` on cancel helpers, aligned discriminated
    `BondProgress`, `Subscription.cancelEnable()`, `ScanLane.isScanning`, `events()`,
    `isBlengError`/`isBlengTimeout`, and default `beginSubscription` mode (`platformDefault`).
  - **Flutter**: Aligned `beginAdoptPlatform`, `Subscription.cancelEnable()`, sealed
    `BlengBondProgress`, `central.closed` / `bridge_failure`, and `10 s` default timeout.

### Fixed

- **Tauri connection teardown race**: Eliminated a `connection_end`/subscription race condition and
  stabilized the `submission_cap` CI test pacing.
- **Pre-push sccache race**: Serialized Rust lint and ABI snapshot jobs in `lefthook.yml` `pre-push`.

### Removed

- Removed legacy Nitro bridge artifacts (`BlengObject`, `FacadeObject`, `BlengCloseResult`,
  `src/pending.ts`, `src/create-central.ts`, `BLEHUB_NITRO_RUNTIME`) across code, tests, and docs.

## [0.1.1] - 2026-12-08

### Changed

- **Idiomatic 3-surface API polish**:
  - **Flutter (`flutter_bleng`)**: Unified errors on `BlengOperationException`, collapsed single-shot
    operations into generic `BlengOperation<T>`, adopted Dart 3 sealed event classes + `.events()`
    `Stream` views, `Duration` timeouts, `BlengScanOptions`/`BlengServiceData`, and removed
    redundant `BlengCentral.initialize()`.
  - **Tauri (`@blengine/tauri-bleng`)**: Switched errors to `BlengError` (`extends Error`), unified
    binary payloads on `Uint8Array`, returned `CompanionPresenceLane` from
    `beginCompanionPresence()`, and added `run(capability, { timeoutMs, signal })`.
  - **React Native (`@blengine/react-native-bleng`)**: Unified binary payloads on `Uint8Array`, made
    `beginScan()` options optional, made `watchAdapter`/`watchEnd` synchronous, and detached the
    underlying lane on `shareLane().close()`.
- **Structured version bumper**: Added `tools/packaging/bump_version.py` (`just package::bump-version`)
  and `just package::version-check` to structurally update manifests and lockfiles without touching
  third-party dependency versions.

### Fixed

- Restored third-party dependency versions in the RN host `package-lock.json` and added lockfile
  version parity assertions in `tools/tests/packaging/test_versions.py`.
- Fixed CI determinism on clean checkouts (empty dashboard asset table clippy warning, run-window
  mtime tie-break, macOS-only recipe test guard, and Tauri `MockRuntime` tests on macOS).

## [0.1.0] - 2026-12-07

### Added

- **Initial cross-platform release** over the 4-layer Rust BLE architecture (`L0 bleng-core` +
  `bleng-backend-kit`, `L1 backends/{apple,android,in-memory}`, `L2 bleng`, `L3 bleng-ffi` +
  `bleng-wire` + `bleng-server`):
  - **React Native (`@blengine/react-native-bleng`)**: Unified `ubrn` JSI bridge over `bleng-ffi` on
    iOS and Android.
  - **Flutter (`flutter_bleng`)**: Direct `dart:ffi` plugin (`VIDLG/uniffi-dart` + `hook/build.dart`)
    across Android, iOS, and macOS with thin lifecycle plugins.
  - **Tauri 2 (`tauri-plugin-bleng` + `@blengine/tauri-bleng`)**: Direct Rust integration for macOS,
    iOS, and Android.
  - **Desktop CLI / Daemon & Dashboard**: `bleng-desktop` CLI/daemon and shared React dashboard.
- **Automated CI, Release & Pages**: Multi-platform GitHub Actions CI, tagged GitHub Release
  packaging (`npm` tarballs, `flutter_bleng` pub archive, `dev.blengine:bleng` Android AAR Maven
  repo, `BlengFfi` Apple XCFramework, `SHA256SUMS`), and bilingual EN/zh-CN GitHub Pages site.
- **Bilingual documentation**: Paired English and Simplified Chinese READMEs, API references,
  architecture Mermaid diagrams, and testing runbooks across the repository.
