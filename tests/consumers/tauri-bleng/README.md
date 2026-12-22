# Tauri BLEngine consumer (the workbench)

[English](README.md) · [简体中文](README.zh-CN.md)

This directory is both the downstream consumer and the **automated workbench app** for
[`integrations/tauri-plugin-bleng`](../../../integrations/tauri-plugin-bleng/README.md):
one self-contained Tauri 2 crate serving macOS, iOS, and Android, driven by declarative scene plans
rather than manual clicks. It is the Tauri counterpart of
[`react-native-bleng/`](../react-native-bleng/README.md) and
[`flutter-bleng/`](../flutter-bleng/README.md).

It consumes **packages only** — `crates/`, `integrations/`, and the shared React/Astryx front end in
[`frontends/dashboard`](../../../frontends/dashboard/README.md) — never `examples/`, and it reads
lane-neutral scene plans from [`tests/scenes/`](../../scenes/README.md) and `tools/rf/plans.py`. The
minimal human-clickable demo lives separately in
[`examples/tauri-quickstart`](../../../examples/tauri-quickstart/README.md).

| Path | Role |
|---|---|
| `Cargo.toml`, `src/` | App crate (`bleng-tauri`, lib `bleng_tauri_lib`, desktop bin `bleng-desktop-window`) |
| `src/scene.rs` | In-process scene executor over the webview's pinned `data-testid` surface |
| `tauri.conf.json`, `capabilities/`, `Info.plist`, `Entitlements.plist`, `icons/` | App shell (`dev.blengine.workbench`) and ACL grants |
| `gen/apple`, `gen/android` | Git-ignored generated mobile shells (`tauri-plugin-bleng/android/` wired automatically by `tauri-build`) |
| [`tests/scenes/`](../../scenes/README.md) | Shared desktop/fake-lane JSON plans executed by this workbench and `tests/consumers/desktop` |
| [`APP.md`](APP.md) | Detailed mobile shell generation and runtime notes |

## One plan model across three carriers

| Carrier | Entry points | Backend | What it proves |
|---|---|---|---|
| **macOS window (fake)** | `just tauri::scene <name>` / `just tauri::scenes` | `backends/in-memory` (`fake`) | Real Tauri window, `@blengine/tauri-bleng` IPC, and all 20 deterministic scene plans |
| **macOS window (radio)** | `just tauri::scenes-radio` / `apple-native-basic-scenes` | `backends/apple` (pure-Rust CoreBluetooth) | Live Mac Bluetooth controller + thin UI RF smoke against a Rust `nrfix gatt` DK-A (+ LaunchServices `.app` bundle TCC gates; full 16-scene macOS BLE RF runs in `just test::rf-rust-apple`) |
| **Android & iOS mobile** | Software fake gate: `just tauri::{android,ios}-scenes`; Physical RF: `just tauri::{android,ios}-managed-{scene,sequence}` | `fake` (simulator/software gate) or `backends/android` & `backends/apple` (physical RF) | Simulator/APK command routing (`fake`) and unified 18-scene physical-phone RF (`tools.rf`) |

Every plan drives the dashboard's pinned `data-testid` surface (`phase`, `adapter-state`,
`advertisement`, `characteristic`, `log-line`, …) without scrolling or coordinate guessing. Carrier
assertions on step 1 (`host-platform = test` vs `apple`, `adapter-state = powered_on`) ensure a fake
backend run can never masquerade as a physical radio pass.

## Scene inventories

1. **20 deterministic fake-backend plans** (`tauri::scenes`, `tauri::ios-scenes`,
   `tauri::android-scenes`, and browser `desktop::desktop-e2e`):
   `scan`, `scan-filter`, `cancel-connect`, `connect-failure`, `gatt`, `io`, `io-hex`, `notify`,
   `descriptor`, `link-facts`, `bonds`, `devices-query`, `devices-kinds`, `adopt`, `adopt-platform`,
   `auto-connect`, `disconnect`, `passive-disconnect`, `recovery`, `recovery-ten`. (All 41 plugin
   commands, including Android-only companion presence, are also unit-tested under `MockRuntime` in
   `just tauri::plugin-test`.)
2. **macOS CoreBluetooth `radio-*` UI smoke plans**:
   - Controller-only (`tauri::scenes-radio`): `radio-ready`, `radio-scan`.
   - Thin single-peer UI smoke (`tauri::apple-native-basic-scenes` over Rust `nrfix gatt`):
     `radio-connect`, `radio-gatt`, `radio-io`, `radio-write-commit`. (Full 16-scene macOS BLE
     protocol/fault/subscription/watchdog/recovery/dual-peer RF runs directly in Layer 1 Rust via
     `just test::rf-rust-apple`.)
3. **18 unified mobile RF scenes (`tools/rf/plans.py`)**:
   Driven on physical Android phones and signed iPhones via
   `just tauri::{android,ios}-managed-{scene,sequence}` (plus `just tauri::{android,ios}-manual-bonding`),
   producing the exact same sealed offline-verifiable evidence bundles as React Native and Flutter.

## Evidence levels

1. **Software (`fake` backend / `MockRuntime`)**: `tauri::gate`, `tauri::scenes`, `tauri::ios-scenes`,
   `tauri::android-scenes`. Proves IPC, ACLs, and UI pins — **never RF**.
2. **macOS desktop radio**: `tauri::scenes-radio`, `tauri::apple-native-basic-scenes`,
   `tauri::bundle-radio-*` (UI/TCC smoke) and `test::rf-rust-apple` (full 16-scene Rust BLE RF)
   against the Mac's CoreBluetooth controller and physical Rust/Embassy `nrfix` nRF52840 fixtures.
3. **Mobile physical RF**: `tauri::{android,ios}-managed-{scene,sequence}` on an unlocked Android
   phone or signed physical iPhone paired with an attested Rust/Embassy `nrfix` nRF52840 fixture.

## Commands

```sh
# Full offline Tauri gate (UI freshness + icons + bundle invariants + 41-command plugin tests + plan guard):
pixi run just tauri::gate

# Fast offline plan <-> dashboard data-testid schema guard:
pixi run python -m unittest tools.tests.tauri.test_scene_plans -q

# Desktop fake-backend window automation (writes receipts under .work/desktop-scenes/):
pixi run just tauri::scene scan
pixi run just tauri::scenes

# macOS CoreBluetooth radio scenes (requires session authorization + leased DK for peer scenes):
pixi run just tauri::scenes-radio
pixi run just tauri::radio-fixture a
pixi run just tauri::scene-radio radio-gatt
pixi run just peripheral::nrf52840-stop

# Physical Android & iPhone 18-scene managed RF entry points:
pixi run just tauri::android-managed-sequence --help
pixi run just tauri::ios-managed-sequence --help
```
