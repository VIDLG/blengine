# `integrations/` — 跨平台框架适配器层

[English](README.md) · [简体中文](README.zh-CN.md)

框架适配器的唯一职责是把 `crates/` 暴露为目标前端/跨端框架最自然的类型化编程接口（JSI 对象、`dart:ffi` 封装、Tauri 命令与生命周期钩子），**自身绝不实现第二套 BLE 状态机、重试策略或私有协议**。

| 适配器目录 | 支持平台 | 包名与技术路径 |
|---|---|---|
| [`react-native-bleng/`](react-native-bleng/README.zh-CN.md) | iOS + Android | `@blengine/react-native-bleng` — 基于 `ubrn` JSI 直连 `bleng-ffi` 原生镜像（API 手册：[`API.zh.md`](react-native-bleng/API.zh.md) · [English](react-native-bleng/API.md)） |
| [`flutter-bleng/`](flutter-bleng/README.zh-CN.md) | Android + iOS + macOS | `flutter_bleng` — 基于 `uniffi-dart` `dart:ffi` 直连同一份 `bleng-ffi` 原生镜像（API 手册：[`API.zh.md`](flutter-bleng/API.zh.md) · [English](flutter-bleng/API.md)） |
| [`tauri-plugin-bleng/`](tauri-plugin-bleng/README.zh-CN.md) | macOS + iOS + Android | `tauri-plugin-bleng` + `@blengine/tauri-bleng` — 在 Rust 进程内直接装配并调用 `crates/bleng`（API 手册：[`API.zh.md`](tauri-plugin-bleng/API.zh.md) · [English](tauri-plugin-bleng/API.md)） |

## 依赖方向与边界

```mermaid
flowchart TD
    subgraph Adapters["integrations/ (三大跨端适配器)"]
        RN["react-native-bleng"]
        FL["flutter-bleng"]
        TR["tauri-plugin-bleng"]
    end

    subgraph Foreign["唯一跨语言 FFI 镜像"]
        FFI["crates/bleng-ffi"]
    end

    subgraph RustCore["纯 Rust 引擎与规范契约"]
        ENG["crates/bleng"]
        CORE["crates/bleng-core"]
    end

    RN -->|"ubrn JSI"| FFI
    FL -->|"uniffi-dart dart:ffi"| FFI
    FFI --> ENG
    FFI --> CORE
    TR -->|"同进程 Rust 直调"| ENG
    TR --> CORE
```

- **删除任何示例都不影响适配器编译**：所有公共逻辑沉淀在 `crates/` 中，`examples/` 与 `tests/consumers/` 单向消费适配器。
- **跨语言宿主共享唯一 FFI 镜像**：React Native 与 Flutter 均绑定到 `crates/bleng-ffi`（严格导出 `bleng_core` + `bleng_ffi`），共用同一套 Android `dev.blengine:bleng` AAR 与 Apple `BlengFfiNative.xcframework`；而 Tauri 插件本身是 Rust 代码，直接调用 `crates/bleng`，无需经过 UniFFI 或守护进程协议帧。

## 选型指南

- **React Native 移动应用（iOS / Android）** → 选用 [`@blengine/react-native-bleng`](react-native-bleng/README.zh-CN.md)。
- **Flutter 跨端应用（Android / iOS / macOS）** → 选用 [`flutter_bleng`](flutter-bleng/README.zh-CN.md)。
- **Tauri 2 桌面或移动应用（macOS / iOS / Android）** → 选用 [`tauri-plugin-bleng`](tauri-plugin-bleng/README.zh-CN.md) + `@blengine/tauri-bleng`。
- **命令行脚本、编辑器插件或本地浏览器调试台** → 使用 [`bleng-desktop`](../apps/bleng-cli/README.zh-CN.md)。`serve` 运行使用 `bleng-wire` 的守护进程，`mcp` 通过 MCP stdio 提供限定授权范围的工具。

## 三端机械对齐的四大核心设计

`tools/abi/parity.py`（`pixi run just binding::api-parity`）在每次门禁中自动核对 React Native、Flutter 与 Tauri 三端表面的一致性：

1. **统一动词与心智模型**：三端均采用 `initialize`、`beginScan`、`beginConnect` + `wait` + `cancel`、`beginDiscoverGatt`、`beginSubscription`、`close` 等一致动词，跨技术栈迁移零概念割裂。
2. **两阶段提交与终结分离**：`begin*` 只代表命令通过准入并拿到操作句柄或流游标；真正的蓝牙完成回执必须通过 `wait` / `waitUntilStarted` / `waitUntilEnabled` 获取。
3. **同源错误码分类树**：所有错误统一由 `crates/bleng/src/failure.rs` 投影为 `{ domain, code, message }`（及可选原生平台附加信息）。业务分支只判断稳定的 `code`（如 `bleng.timeout`、`bleng.cancelled`），`message` 仅用于界面展示。
4. **按调用隔离的有界拉取游标（Pull Cursor）**：扫描广播、特征通知、适配器状态、伴随设备在场与配对进度均返回独立的拉取游标（`nextEvent`），底层队列满时显式返回 `overflowed` 终结，绝不因全局无界事件推送导致静默丢包或内存暴涨。
