# `examples/flutter-bleng-quickstart` — Flutter quickstart app

[English](README.md) · [简体中文](README.zh-CN.md)

Minimal runnable Flutter sample consuming [`flutter_bleng`](../../integrations/flutter-bleng/README.md)
across **Android (API 31+)**, **iOS**, and **macOS** (`lib/main.dart`).

- Dart API reference: [`integrations/flutter-bleng/API.md`](../../integrations/flutter-bleng/API.md)
- Automated 18-scene RF consumer workbench: [`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.md)

## What this sample demonstrates

1. **One owner lifecycle (`createBlengCentral` → `close`)**: creates and holds the platform Rust
   `Central` on demand, displays the initial `AdapterSnapshot`, and drains native resources both on
   explicit **Close** and on widget `dispose()`.
2. **Two-phase scan cursor**: calls `central.beginScan(...)` → `waitUntilStarted(5000)`, pulls up to
   5 advertisements via `scan.nextEvent(2000)` (treating `bleng.timeout` as a normal quiet window),
   and stops cleanly via `scan.beginStop().stop?.wait(5000)`.
3. **Pending-action guard**: serializes user taps with `_busy` so start/scan/close operations never
   overlap, and branches strictly on `BlengOperationException.failure.code`.

## Prerequisites and checks

```sh
# Offline static analysis and widget test (no hardware or native staging required):
cd examples/flutter-bleng-quickstart
dart analyze --fatal-infos .
flutter test

# Or run via the repo-level Flutter gate:
pixi run just flutter::apps-test
```

To build and launch on a real platform target, stage the corresponding native binary first:
- **macOS**: `pixi run just flutter::macos-bleng-build`, then `flutter run -d macos`
- **Android**: `pixi run just ffi::android-bleng-build`, then `flutter run -d <device>`
- **iOS**: `pixi run just ffi::apple-bleng-package && pixi run python -m tools.react_native.stage_apple`, then open `ios/Runner.xcworkspace` (configure your local development team) or run `flutter build ios --simulator --no-codesign`
