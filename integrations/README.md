# `integrations/` — framework adapters

[English](README.md) · [简体中文](README.zh-CN.md)

An adapter makes `crates/` usable from an application framework. It owns the framework's idioms
(commands, lifecycle hooks, language bindings, idiomatic error/stream wrappers) and **no BLE state
machine and no second protocol**.

| Adapter | Platforms | Package / Surface |
|---|---|---|
| [`react-native-bleng/`](react-native-bleng/README.md) | iOS + Android | `@blengine/react-native-bleng` — typed JS/TS surface over `bleng-ffi` via `ubrn` JSI ([`API.md`](react-native-bleng/API.md) · [`API.zh.md`](react-native-bleng/API.zh.md)) |
| [`flutter-bleng/`](flutter-bleng/README.md) | Android + iOS + macOS | `flutter_bleng` — typed Dart surface over `bleng-ffi` via `uniffi-dart` `dart:ffi` ([`API.md`](flutter-bleng/API.md) · [`API.zh.md`](flutter-bleng/API.zh.md)) |
| [`tauri-plugin-bleng/`](tauri-plugin-bleng/README.md) | macOS + iOS + Android | `tauri-plugin-bleng` + `@blengine/tauri-bleng` — typed Tauri 2 commands directly over `crates/bleng` ([`API.md`](tauri-plugin-bleng/API.md) · [`API.zh.md`](tauri-plugin-bleng/API.zh.md)) |

## Dependency direction

```mermaid
flowchart TD
    subgraph Adapters["integrations/ (Framework Adapters)"]
        RN["react-native-bleng"]
        FL["flutter-bleng"]
        TR["tauri-plugin-bleng"]
    end

    subgraph Foreign["Foreign FFI Image"]
        FFI["crates/bleng-ffi"]
    end

    subgraph RustCore["Rust Engine & Contract"]
        ENG["crates/bleng"]
        CORE["crates/bleng-core"]
    end

    RN -->|"ubrn JSI"| FFI
    FL -->|"uniffi-dart dart:ffi"| FFI
    FFI --> ENG
    FFI --> CORE
    TR -->|"in-process Rust"| ENG
    TR --> CORE
```

An adapter must survive the deletion of any sample: if two consumers share code, that code belongs
in `crates/`. `tauri-plugin-bleng` calls `crates/bleng` directly in Rust; `react-native-bleng` and
`flutter-bleng` both bind to the single unified `crates/bleng-ffi` native image (`bleng_core` +
`bleng_ffi`). They share the `BlengFfiNative.xcframework` on Apple and the `dev.blengine:bleng`
AAR on Android.

## Which surface to choose

- **React Native app (iOS / Android)** → [`@blengine/react-native-bleng`](react-native-bleng/README.md).
- **Flutter app (Android / iOS / macOS)** → [`flutter_bleng`](flutter-bleng/README.md).
- **Tauri 2 app (macOS / iOS / Android)** → [`tauri-plugin-bleng`](tauri-plugin-bleng/README.md) + `@blengine/tauri-bleng`.
- **CLI tool, editor plugin, or browser host** → use [`bleng-desktop`](../apps/bleng-cli/README.md). `serve` runs the `bleng-wire` daemon; `mcp` exposes scoped tools over MCP stdio.

## Shared design invariants across all three adapters

Every adapter is mechanically checked by `tools/abi/parity.py` (`pixi run just binding::api-parity`):

- **Unified verbs**: `initialize`, `beginScan`, `beginConnect` + `wait` + `cancel`, `beginDiscoverGatt`, `beginSubscription`, `close`, etc., teaching one mental model across JS/TS and Dart.
- **Submission ≠ completion**: `begin*` returns an accepted operation handle or stream cursor; awaiting `wait` / `waitUntilStarted` / `waitUntilEnabled` yields the actual BLE terminal.
- **Stable failure taxonomy**: every failure projects from `crates/bleng/src/failure.rs` with `{ domain, code, message }` (plus optional platform details). Callers branch on `code`, never on `message`.
- **Bounded per-call pull cursors**: streams (`scan`, `subscription`, `adapter`, `companionPresence`, `bond`) expose `nextEvent(timeoutMs)` over bounded fail-closed queues rather than unbounded global push emitters.
