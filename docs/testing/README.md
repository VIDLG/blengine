# BLEngine test execution guide

[English](README.md) · [简体中文](README.zh-CN.md)

This directory organizes the validation requirements of [`.plan/PLAN.md`](../../.plan/PLAN.md) into
maintained execution entry points across the 4-layer Rust stack, desktop/Tauri, Apple, Android,
React Native, and Flutter lanes.

- Architecture, public contracts, and phase exit gates are governed solely by
  [`.plan/PLAN.md`](../../.plan/PLAN.md); working guardrails live in [`AGENTS.md`](../../AGENTS.md).
- Retired or deferred lanes (Windows/Linux desktop backends, Android Kotlin / Apple Swift backends,
  QEMU/BLESS fixtures, and `react-native-internal`) are outside the active test graph.
- For test-layer ownership and evidence boundaries, start with
  [Testing Layer Responsibilities](../research/cross-cutting/testing-layer-responsibilities.md).
- Candidate run facts, failures, and sealed receipts live under [`reports/`](reports/README.md)
  (`YYYY-MM/`); build, simulator, and fake-backend passes never substitute for physical RF evidence.

## Just recipe namespaces

Run `pixi run just --list --list-submodules` for the complete list:

- **Root aggregates**: `pixi run just fmt`, `check`, `lint`, `verify`, `docs-check-mermaid`, `work-audit`, `work-report`, `work-clean`.
- **`just test::*`**: Rust workspace suites (`all`, `core`, `bleng-core`, `bleng`, `uniffi`, `conformance`), hardware-free Python tooling tests (`tools`), and nRF52840 host tests (`nrf52840`).
- **`just binding::*`**: 6-file reviewed API snapshots (`snapshot-check`), human freeze inventory (`freeze-inventory-check`), mechanical RN / Tauri / Flutter API parity (`api-parity`), and closed-loop verification (`closed-loop`, `closed-loop-offline`).
- **`just ffi::*`**: two-component (`bleng_core` + `bleng_ffi`) prebuilt Apple XCFramework and Android AAR staging plus symbol/ELF audits (`apple-bleng-package`, `android-bleng-build`, `android-bleng-audit`).
- **`just react-native::*`**: `ubrn-generated-check`, formal consumer typecheck/tests/minify, managed Android/iOS 18-scene RF sequences, and TypeDoc site verification.
- **`just flutter::*`**: `generated-check`, package/app static analysis and tests (`gate`), live macOS FFI smoke (`macos-smoke`), Android R8 minification audit (`consumer-android-minify`), signed iOS device build (`consumer-ios-device-build`), and managed Android/iOS 18-scene RF sequences.
- **`just tauri::*`**: Tauri plugin, workbench, quickstart, macOS radio scenes, and Android/iOS managed RF sequences (`gate`, `scenes`, `apple-*`, `android-*`, `ios-*`).
- **`just desktop::*`**: `bleng-desktop` CLI/daemon, shared `frontends/dashboard` build/freshness, and Playwright Chrome E2E (`desktop-e2e`).
- **`just android::*` / `just apple::*` / `just peripheral::*`**: host SDK/signing preflight, stale lease recovery, and standalone **nRF52840 Multifunction Fault v2 + BTP** fixture checks.
- **`just package::*`**: local deliverable assembly and verification under `dist/` (`all`, `maven`, `apple`, `verify`, `stale`, `smoke`, `gate`, `release`).

## Validation tiers

```mermaid
flowchart BT
    T1["L1: Core & Conformance"] -->|"cargo test"| T2["L2: Backend Unit Tests"]
    T2 -->|"host mapping"| T3["L3: FFI, R8 & Snapshots"]
    T3 -->|"api-parity"| T4["L4: Consumers & Fakes"]
    T4 -->|"leased hardware"| T5["L5: Physical RF Suites"]
```

| Change scope | Targeted / offline entry points | Never run implicitly |
|---|---|---|
| Core Rust / contract | `pixi run just test::core`, `test::conformance`, `binding::snapshot-check` | Unrelated hardware RF or destructive clean |
| Platform backends | `cargo test -p bleng-backend-apple` / `bleng-backend-android`, `just ffi::android-bleng-build` | Unleased phone sequences |
| React Native | `just react-native::ubrn-generated-check`, `formal-host-check`, `formal-host-test`, `binding::api-parity` | Unauthorized device install or RF |
| Flutter | `just flutter::gate`, `flutter::macos-smoke`, `binding::api-parity` | Unauthorized device install or RF |
| Desktop / Tauri | `just desktop::web-test`, `tauri::gate`, `desktop::desktop-e2e`, `binding::api-parity` | Live radio scenes without authorization |
| Repo-wide pre-commit gate | `pixi run just fmt`, `just lint`, `just verify`, `just test::tools`, `just docs-check-mermaid` | Physical RF, firmware flashing, code signing |
| Physical device & RF | Explicit leased runs per platform guide below (requires user authorization in current session) | Silent firmware flash, toggling DUT Bluetooth, killing foreign apps |

## Platform and topic guides

- [Apple backend and iOS device validation](apple.md) · [简体中文](apple.zh-CN.md)
- [Android backend and device validation](android.md) · [简体中文](android.zh-CN.md)
- [Desktop daemon and Tauri execution guide](desktop.md) · [简体中文](desktop.zh-CN.md)
- [Mobile in-process RF scene lanes (3×2)](mobile-scene-lanes.md) · [简体中文](mobile-scene-lanes.zh-CN.md)
- [Workspace `.work/` artifact retention policy](workspace-artifacts.md) · [简体中文](workspace-artifacts.zh-CN.md)
- [Testing reports ledger](reports/README.md) · [简体中文](reports/README.zh-CN.md)
