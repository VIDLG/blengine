# `tests/` — consumers, declarative scenes, peer profiles, and RF fixtures

[English](README.md) · [简体中文](README.zh-CN.md)

Four directories, three distinct responsibilities:

| Directory | Kind | Owns | Read by |
|---|---|---|---|
| [`consumers/`](consumers/README.md) | **host** | Self-contained downstream apps and suites consuming packages (`react-native-bleng`, `flutter-bleng`, `tauri-bleng`, `desktop`, `packaged`) | consumer & RF gates |
| [`scenes/`](scenes/README.md) | **data** — Central side | Language-neutral specs (`spec/{handoffs,receipts}.json`) and declarative Dashboard UI plans (`*.json`) | Tauri scene executor, desktop Playwright runner, mobile in-process drivers, plan guards |
| [`conformance/`](conformance/README.md) | **data** — Peripheral side | GATT fixture profiles (`profile_id`, services, characteristics) and firmware build contracts (`fixture-contracts/`) | `peripherals/`, `tools/rf/`, desktop/mobile RF recipes |
| [`peripherals/`](peripherals/README.md) | **harness** | Standalone nRF52840 Multifunction Fault v2 firmware, BTP/AutoPTS host control, and hardware-free fixture regressions | RF scene host actions and firmware build checks |

Production Android AAR and Apple XCFramework/SwiftPM packaging descriptors (`crates/bleng-ffi/{android,apple}/`) live outside `tests/`.

```mermaid
graph LR
    scenes["tests/scenes"]
    conformance["tests/conformance"]
    consumers["tests/consumers"]
    peripherals["tests/peripherals"]
    consumers -->|"executes Central plans"| scenes
    peripherals -->|"implements Peer GATT"| conformance
    consumers -.->|"real RF over air"| peripherals
```

## Why `scenes/` and `conformance/` stay separate

`scenes/` and `conformance/` describe **opposite ends of the same BLE link**:

- **`scenes/`** states what the Central (App or desktop window) does and asserts it solely through pinned UI controls and `run-status` / `action-ledger` projections. A scene plan never hardcodes a raw GATT database layout.
- **`conformance/`** states what the Peripheral exposes: services, characteristics, properties, initial values, and the build receipt a flashed firmware image must satisfy. A fixture profile never names a UI control.

Keeping them separate ensures "Did the App behave according to contract?" and "Did the peer expose the expected GATT database?" are independently verifiable without entangling peer topology into UI click paths.
