# Changelog

English | [简体中文](CHANGELOG.zh-CN.md)

All notable changes to BLEngine are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning](https://semver.org/).

> During release packaging (`just package::release`), the matching section of this file and
> [`CHANGELOG.zh-CN.md`](CHANGELOG.zh-CN.md) are automatically assembled into GitHub Release notes
> (`dist/release/<version>/RELEASE.md`).

## [0.4.0] - 2026-12-21

### Changed

- **Streamlined five-archive GitHub Release layout**: Releases now export five archives
  (`react-native-bleng-<version>.tgz`, `tauri-bleng-<version>.tgz`, `flutter_bleng-<version>.tar.gz`,
  `bleng-android-maven-<version>.tar.gz`, and `BlengFfiNative-<version>.xcframework.zip`) plus
  `SHA256SUMS` and `release.json`. The npm filenames drop the `blengine-` prefix; package IDs are
  unchanged.
- **Self-contained Tauri guest**: `@blengine/tauri-bleng` now bundles its own generated types
  (`guest-js/core-types.ts`). Remove any separate `@blengine/bleng-core` tarball or package manager
  override and pair with `tauri-plugin-bleng` from the matching tag or checkout.
- **Lean shared mobile binaries**: React Native and Flutter share the Apple XCFramework ZIP and the
  lean `dev.blengine:bleng` Android AAR. The AAR no longer pulls in JNA or Kotlin coroutines; the
  full SwiftPM project and generated Kotlin bindings remain internal test inputs only.
- **Rust/Embassy native RF fixture cutover**: Production RF commands (`tools.rf`, ABI freeze
  closed-loop device steps, and public macOS desktop/Tauri RF lanes) now route explicitly to the
  pinned Rust/Embassy `nrfix` native fixture (`--fixture-backend native`), with legacy `zephyr-v2`
  restricted to explicit `--reference-only` historical replay.
- **Pinned native wheel admission**: `tools/fixture_runtime.py` verifies SHA-256-pinned `nrfix`
  wheels including per-platform `cp312-abi3` native wheels with host OS/architecture and macOS
  Mach-O CPU checks. Mobile fault replay requires the matching fixture runtime, firmware ticket,
  terminal status, and App receipt; use historical inventory mode for older records.

### Fixed

- Aligned native RF runner `connected` event validation (`expect_connected`) across stream, mobile,
  dual-DK, Service Changed, and PyO3 runners with the `nrfix gatt` `binding_sha256` event schema.
- Hardened native desktop peer-loss, indication, custom ATT reject code, and recovery coordination
  with explicit snapshot chaining and verified idle cleanup.

## [0.3.0] - 2026-12-15

### Upgrade notes

- **Upgrade the bindings and native binaries together.** GATT invalidation adds native symbols.
  React Native and Flutter release archives now pin the Apple XCFramework URL and checksum.
  The XCFramework adds macOS 12+ support (arm64 and x86_64). Flutter macOS links it statically,
  just like iOS. If an incremental build still bundles `bleng_ffi.framework` or `libbleng_ffi.dylib`,
  clean the app build and rebuild.
- **Upgrade the desktop daemon and client together.** Protocol 11 rejects older peers. Pass the
  same `requestId` to `connect` and `cancel` to target a specific connection attempt. Notification
  values now carry `subscription`. On `gattInvalidated`, discard the services and attributes for
  the matching `connection` and `session`. The link may still be live.
- **Drain scan results promptly.** The native scan queue now holds 64 advertisements, down from
  256. The 256 KiB byte limit still applies. Overflow ends observation. If the native scan is
  still running, stop it explicitly before starting another.

### Added

- React Native and Flutter add `session.awaitInvalidated()`. Tauri adds
  `awaitGattInvalidated(connection, session)`. Both detect a stale GATT database without a
  notification subscription. Retry a timed-out wait on the same session. After invalidation,
  rediscover services on a live link and explicitly resubscribe. Custom Tauri ACLs need
  `bleng:allow-gatt-invalidated` for this call. The default and read-only sets include it.
- Android 13+ supports reads on a characteristic with a stable subscription. Apple and Android
  API 31–32 require exclusive access. During notification enable or disable, all platforms reject
  reads on that characteristic and allow writes to queue.

### Changed

- Android `reportDelayMs` now accepts the full unsigned 32-bit range. The previous cap was 5,000 ms.
  Tauri starts the scan timer when the engine confirms startup. Delaying `waitUntilStarted()`
  no longer extends a timed scan.
- React Native and Tauri validate numeric scan options before native calls. React Native also
  checks MTU values before conversion. Flutter rejects fractional-millisecond timeouts with
  `invalid_timeout`.

### Fixed

- Apple can replace the CoreBluetooth manager after adapter loss when safe. Reacquire the peer,
  reconnect and resubscribe explicitly. If the OS retains the old manager, a new owner may be needed.
- After disabling notifications on Apple, reads on the same native characteristic stay blocked
  to prevent late values from satisfying a read. If rediscovery reuses that object, reconnect
  and discover again.
- Android handles observed loss of scan and connect permissions separately while Bluetooth is on.
  Notification cleanup blocks further native I/O only on the affected link.
- Overlapping pulls on the same scan or notification cursor report `delivery.pull_busy` without
  detaching the first reader. Flutter pauses new pulls and idle retries when a stream is paused.

### For contributors

- Rename `blehub.local.toml` to `blengine.local.toml`, migrate overrides to `BLENG_` and set a
  profile for each DK. RF tests now use the pinned `nrftest` direct BTP runtime. AutoPTS and
  `socat` are no longer required.
- The new maintainer guide traces a GATT read through the engine. Shared facade tests cover all
  three integrations. Release checks build the packed SwiftPM tree and exercise the final npm
  archives in isolated consumers.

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
