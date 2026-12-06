# RN iOS moved to ubrn (2026-12-03)

Candidate facts from moving `@blengine/react-native-bleng` off the Nitro/Swift iOS bridge and onto the
same ubrn (uniffi-bindgen-react-native) JSI path Android already used. This report records what was
verified on this tree and what remains a device fact.

## Shape

- One bridge shape on both platforms: `Supervisor.nativeApple(config)` /
  `Supervisor.nativeAndroid(config)` build the platform owner inside the Rust image, and a small
  platform module installs the generated JSI host objects and forwards owner retention.
- iOS is `integrations/react-native-bleng/ios/NativeBlengBridge.{h,mm}`: an ObjC++ TurboModule whose
  method map exposes `install` / `hold` / `retire`, and whose destructor is the engine-teardown
  signal. It calls the image's `bleng_supervisor_retain` / `bleng_supervisor_retire` C surface
  (`crates/bleng-uniffi/src/apple_lifetime.rs`) over the shared lifetime registry.
- Android keeps the JNI install (`android/src/main/cpp/bleng_bridge.cpp`) plus
  `NativeBlengBridgeModule`; the Kotlin module is unchanged in behaviour.
- `src/next/central.ts` chooses the constructor by `Platform.OS`; `src/create-central.ts` is the only
  factory (the iOS Nitro sibling is deleted).

## Deleted with the Swift bridge

- `integrations/react-native-bleng/ios/*.swift`, `BlengEngineLifecycle.{h,mm}` and every
  `HybridBleng*` implementation. The four platform-session/owner files the Apple HIL probe still
  needs moved into `tests/hil/apple/bleng-ios/Sources/`; no shipped adapter assembles the Swift
  Apple backend.
- `specs/*.nitro.ts` renamed to plain `.ts` (they were only TypeScript types), `nitrogen/`,
  `nitro.json`, the `nitrogen` / `react-native-nitro-modules` dependencies and the
  `generate:nitro` script.
- `ios/PlatformContract/` and its XcodeGen/compile step in `tools/react_native/bleng_ios_consumer.py`.
- The iOS device multi-link XCTest target, its harnesses and its tooling (`bleng_ios_multi_link.py`,
  `run_bleng_ios_multi_link.py`, the recipe and test). The shared multi-link contract module and the
  Android fault helper remain.
- The Nitro-era native suite (`BlengEngineRuntimeHarness`, `BlengHostReloadHarness`,
  `BlengHostReload.js`, the 48-test Swift file) and the `BleHubBlengHostDeviceTests` target.

## Replacement native contract (iOS simulator)

`tests/consumers/react-native-bleng/ios/BleHubBlengHostNativeTests/` now holds a three-test bundle:

1. `testGeneratedHostObjectsInstallIntoAHermesRuntime` — `BlengBridgeHarness` creates a real Hermes
   runtime and calls the three generated `registerModule` functions; `NativeBlehub`, `NativeBleng`
   and `NativeBlengSupervisor` exist as objects and `nativeApple` is exported.
2. `testRetentionSurfaceRefusesWhatItCannotOwn` — `bleng_supervisor_retain(0)` answers negative and
   `bleng_supervisor_retire` on an unowned token answers `not held`.
3. `testNativeAppleOwnerStartsAndShutsDown` — `Supervisor.nativeApple` starts, returns the context it
   was given, and `shutdown()` reaches zero resource counts on the simulator.

The simulator has no radio: this is bridge/lifetime evidence, not BLE, RF or reload evidence.

## Commands and results

Run on 2026-12-03 against this tree (macOS, iPhone 17 Pro simulator `633606C2-…`, iOS 26.5):

```sh
pixi run just react-native formal-host-ios-build          # refreshed Pods; succeeded
pixi run just react-native formal-host-ios-native-test 633606C2-89B2-4707-9CF7-2FEF326D7100
# xcresult: passedTests=3, failedTests=0
cd integrations/react-native-bleng && npx tsc --noEmit    # passed
cd tests/consumers/react-native-bleng && npx tsc --noEmit # passed
cd tests/consumers/react-native-bleng && npm test         # 22 suites, 237 tests passed
pixi run just react-native formal-host-android-build debug   # debug + androidTest APKs
pixi run just react-native formal-host-android-minify        # minified release; seam 25/25
pixi run python -m pytest tools/tests -q                  # 1137 passed, 21 skipped
pixi run ruff check tools                                 # passed
```

`binding snapshot-check` / `binding bleng-snapshot-check` were green after the earlier
`native_apple` addition to `api-snapshots/supervisor-rust.txt`; the freeze inventory was
regenerated in the same change.

## SwiftPM dual manifest (follow-up, 2026-12-03)

React Native 0.88 still labels SwiftPM experimental, but 0.89 targets it as the default and the
leading community libraries already dual-publish (Reanimated, Screens, SVG, Gesture Handler ship a
hand-authored `Package.swift` next to their podspec). The RN package now does the same:

- `integrations/react-native-bleng/Package.swift` builds the same `ios/NativeBlengBridge.mm` +
  generated `cpp/` wrappers for RN's SPM autolinking, with `cxxLanguageStandard: .cxx20`,
  `CoreBluetooth`, and the `ReactHeaders` / `ReactNativeHeaders` / `ReactNativeDependenciesHeaders` /
  `ReactAppHeaders` products.
- The image is a `BleHubUniFfiNative` binary target. Staging links the one XCFramework copy to
  `apple/BleHubUniFfiNative.xcframework` (git-ignored; not in npm's `files`).
- `package.json` declares `swiftpmConfig.name = "BlengReactNative"`.
- `formal-host-ios-build` now also runs `spm-manifest-check` (`swift package dump-package`).

Evidence: `npx react-native spm scaffold` recognized the package as self-managed
(`Self-managed: BlengReactNative … using its own Package.swift`), and `swift package resolve` on the
generated autolinking package succeeded. A full `swift build` was attempted and stopped before this
target on React Native's own artifact layout (`Multiple commands produce … module.modulemap` from
`ReactNativeHeaders.xcframework`), which is an upstream SPM artifact issue, not this manifest.

Remaining for a published SPM line: rewrite the binary target to `url:` + `checksum:` at release
(the bytes stay out of npm), and run a full SPM host build (RN 0.89 / a throwaway app). The
maintained host still builds through CocoaPods, and the same native contract re-passed 3/3 after
this change.

## Not verified

- iOS RF, the 22-scene iPhone sequence, and background/reload restoration across a real relaunch.
  Those need the signed phone and the existing scene lane.
- The P0 Apple owner's behaviour on a device through the RN image (the same Rust backend is
  device-verified through the Tauri plugin).
- Any claim that removing Nitro changes Android runtime behaviour: the debug and minified release
  builds pass and the minified seam check is 25/25, but the Android managed sequence has not been
  re-run in this round; its install/lifetime path was previously verified on the phone.
