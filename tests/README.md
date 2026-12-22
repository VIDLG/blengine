# `tests/` — consumers, declarative scenes, peer profiles, and RF fixtures

[English](README.md) · [简体中文](README.zh-CN.md)

Five directories, four distinct responsibilities:

| Directory | Kind | Owns | Read by |
|---|---|---|---|
| [`consumers/`](consumers/README.md) | **host** | Self-contained downstream apps and suites consuming packages (`react-native-bleng`, `flutter-bleng`, `tauri-bleng`, `desktop`, `packaged`) | consumer & RF gates |
| [`rf-rust/`](rf-rust/) | **Layer 1 RF harness** | Direct Rust integration suite (`bleng-rf-rust`) exercising `bleng::Bleng` against `FakeBackend` (18 offline scenes) and macOS CoreBluetooth + nRF52840 DK-A/DK-B (21 live scenes) over single-protocol `nrfix gatt` | `just test::rf-rust`, `just test::rf-rust-apple` |
| [`scenes/`](scenes/README.md) | **data** — Central side | Language-neutral specs (`spec/{handoffs,receipts}.json`) and declarative Dashboard UI plans (`*.json`) | Tauri scene executor, desktop Playwright runner, mobile in-process drivers, plan guards |
| [`conformance/`](conformance/README.md) | **historical peer data** | Earlier profiles and build contracts | offline conformance tests and evidence checks |
| [`peripherals/`](peripherals/README.md) | **Layer 2 harness** | Multifunction Fault v2 profiles, pinned `nrfix` wheels, readiness & inventory tools, and hardware-free fixture regressions | Layer 2 Python RF orchestrators (`tools/rf/`, `tools/desktop/`) |

Production Android AAR and Apple XCFramework/SwiftPM packaging descriptors (`crates/bleng-ffi/{android,apple}/`) live outside `tests/`.

```mermaid
graph LR
    scenes["tests/scenes"]
    conformance["tests/conformance"]
    consumers["tests/consumers"]
    rfrust["tests/rf-rust"]
    peripherals["tests/peripherals"]
    consumers -->|"executes Central plans"| scenes
    rfrust -->|"loads frozen profiles"| peripherals
    peripherals -->|"checks earlier profiles"| conformance
    consumers -.->|"real RF over air"| peripherals
```

The maintained [firmware profiles and contracts](peripherals/nrf52840/firmware/) describe the services, characteristics and initial values on DK-A and DK-B. [Scene plans](scenes/README.md) describe the Central actions and assertions. The two are checked independently.
