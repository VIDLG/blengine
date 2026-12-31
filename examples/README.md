# `examples/` — runnable samples

[English](README.md) · [简体中文](README.zh-CN.md)

Runnable usage samples demonstrating how downstream apps integrate BLEngine's packages and CLI/daemon
without test-harness or RF-fixture scaffolding. None of the apps in `examples/` is packaged, signed
for store distribution, or published (`AGENTS.md` / `PLAN.md` §1.6).

| Directory | Surface | Platforms | Role |
|---|---|---|---|
| [`deepseek-harness/`](deepseek-harness/README.md) | DeepSeek Harness | MCP over stdio | Launch `bleng-desktop mcp` with a DSH profile patch. |
| [`zed/`](zed/README.md) | Zed Agent | MCP over stdio | Configure a context server and a profile with scoped tools. |
| [`rust-client/`](rust-client/README.md) | `bleng-client` | Unix | Query an existing daemon over its socket without opening a second BLE owner. |
| [`tauri-quickstart/`](tauri-quickstart/README.md) | `@blengine/tauri-bleng` + `tauri-plugin-bleng` | macOS + iOS + Android | Minimal single-window Tauri 2 app with its own standalone `ui/` |
| [`react-native-bleng-quickstart/`](react-native-bleng-quickstart/README.md) | `@blengine/react-native-bleng` | iOS + Android | Minimal React Native screen (React Compiler clean: scan → connect → discover → read → subscribe → disconnect → close) |
| [`flutter-bleng-quickstart/`](flutter-bleng-quickstart/README.md) | `flutter_bleng` | Android + iOS + macOS | Minimal Flutter app exercising `createBlengCentral()` over `dart:ffi` |

## Ownership boundary

- [The desktop application](../apps/bleng-cli/README.md) ships as one `bleng-desktop` binary. These examples consume the executable or libraries; they do not implement another CLI, daemon or MCP server. `serve --stdio` speaks `bleng-wire`, not MCP.
- Adapters (`integrations/*`) and frontends (`frontends/*`) **never** depend on `examples/`.
- Automated test hosts and 18-scene RF workbenches live under [`../tests/consumers/`](../tests/consumers/README.md), never in `examples/`, and the two tiers never depend on each other (`tools/tests/test_layering.py`).
