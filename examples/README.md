# `examples/` — runnable samples

[English](README.md) · [简体中文](README.zh-CN.md)

Runnable usage samples demonstrating how downstream apps integrate BLEngine's packages and CLI/daemon
without test-harness or RF-fixture scaffolding. None of the apps in `examples/` is packaged, signed
for store distribution, or published (`AGENTS.md` / `PLAN.md` §1.6).

| Directory | Surface | Platforms | Role |
|---|---|---|---|
| [`desktop/`](desktop/README.md) | `bleng-desktop` CLI + `serve` daemon | macOS-first | One-shot CLI commands, multi-client local daemon (UDS / stdio / loopback HTTP+WS), and `launchd` login-item helper |
| [`tauri-quickstart/`](tauri-quickstart/README.md) | `@blengine/tauri-bleng` + `tauri-plugin-bleng` | macOS + iOS + Android | Minimal single-window Tauri 2 app with its own standalone `ui/` |
| [`react-native-bleng-quickstart/`](react-native-bleng-quickstart/README.md) | `@blengine/react-native-bleng` | iOS + Android | Minimal React Native screen (React Compiler clean: scan → connect → discover → read → subscribe → disconnect → close) |
| [`flutter-bleng-quickstart/`](flutter-bleng-quickstart/README.md) | `flutter_bleng` | Android + iOS + macOS | Minimal Flutter app exercising `createBlengCentral()` over `dart:ffi` |

## Ownership boundary

- Samples consume `crates/`, `integrations/`, and (for `desktop`) `frontends/dashboard`.
- Adapters (`integrations/*`) and frontends (`frontends/*`) **never** depend on `examples/`.
- Automated test hosts and 18-scene RF workbenches live under [`../tests/consumers/`](../tests/consumers/README.md), never in `examples/`, and the two tiers never depend on each other (`tools/tests/test_layering.py`).
