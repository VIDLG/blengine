# `tests/consumers/flutter-bleng` — Formal Flutter RF consumer workbench

[English](README.md) · [简体中文](README.zh-CN.md)

Self-contained downstream Flutter test host consuming [`integrations/flutter-bleng`](../../../integrations/flutter-bleng/README.md)
(`flutter_bleng`) across **Android (API 31+)**, **iOS**, and **macOS**.

## Architecture and boundaries

```mermaid
flowchart LR
    IPC["bleng-scene.json IPC"] --> Bridge["SceneBridge"]
    Bridge --> Runner["SceneRunner"]
    Runner --> Reg["SceneHarnessRegistry"]
    Reg --> UI["Pinned Workbench UI"]
    UI --> Ctrl["WorkbenchController"]
    Ctrl -->|"dart:ffi"| Pkg["flutter_bleng"]
    Pkg --> Native["libbleng_ffi"]
```

- **Package-only boundary**: depends strictly on `flutter_bleng` (`pubspec.yaml`), with zero
  dependency on `examples/` or Rust crates.
- **Pinned machine surface (`lib/scene/` & `lib/workbench/`)**: implements `WorkbenchIds` (`ids.dart`,
  mechanically checked against `frontends/scene-contract/ids.ts` by
  `tools/tests/rf/test_workbench_ids.py`), the 38-key `run-status` projection (`run_status.dart`),
  the bounded `action-ledger` (`action_ledger.dart`), and `WorkbenchController`
  (`workbench_controller.dart`).
- **Atomic file-IPC scene runner (`lib/scene/scene_runner.dart` & `scene_bridge.dart`)**: watches the
  app's scene IPC directory (Android `applicationInfo.dataDir/files/bleng-scenes` via `MainActivity.kt`,
  iOS `Documents/` + `FormalNativeProcessIdentity.swift` challenge-response handshake), executes all
  declarative harness operations (`wait`, `waitAny`, `still`, `tap`, `tapWhen`, `tapUntil` with
  monotonic `advance`, `read`, `setText`, `handoff`, `activate`, `background`), and writes atomic
  `.tmp -> rename` receipts matching `tests/scenes/spec/receipts.json`.

## Offline, build, and minification gates

```sh
# Static analysis + controller & scene-runner unit/widget tests:
pixi run just flutter::apps-test

# Build R8-minified Release APK (arm64-v8a + x86_64) and verify 28/28 BlengSeam JNI methods:
pixi run just flutter::consumer-android-minify

# Stage the shared static SwiftPM image for both Apple platforms.
pixi run just ffi::apple-bleng-package
pixi run python -m tools.react_native.stage_apple

# Build the macOS debug app, check its exported FFI symbols, then build for iOS Simulator.
pixi run just flutter::consumer-macos-build
pixi run just flutter::consumer-ios-sim-build

# Build signed physical-iPhone Release Runner.app (reads Team ID from git-ignored blengine.local.toml):
pixi run just flutter::consumer-ios-device-build
```

When migrating a local build from dynamic linking, an old `bleng_ffi.framework` may remain in the macOS app. If the export audit detects a second image, move the generated `build/macos/` directory aside and rebuild. To check packed artifacts outside the checkout, run `pixi run just flutter::macos-archive-smoke` after packing Flutter and Apple.

## Real-device managed RF scenes (18 scenes + manual bonding)

Requires explicit user authorization in the current session plus exclusive phone and nRF52840
Multifunction Fault v2 (`dk_a` / `dk_b`) leases:

```sh
pixi run just flutter::consumer-android-managed-scene scan --help
pixi run just flutter::consumer-android-managed-sequence --help
pixi run just flutter::consumer-ios-managed-scene scan --help
pixi run just flutter::consumer-ios-managed-sequence --help
pixi run just flutter::consumer-android-manual-bonding --help
pixi run just flutter::consumer-ios-manual-bonding --help
```

Candidate 18/18 Android & iOS RF verification results are archived in
[`docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md`](../../../docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md).
