# `examples/` — 最小可运行示例

[English](README.md) · [简体中文](README.zh-CN.md)

本目录存放面向接入开发者的最小可运行示例，用于直观展示业务应用如何调用 BLEngine 各跨端包或本地守护进程，刻意剔除了自动化场景执行器、测试桩与硬件外设控制等测试脚手架。本目录下的所有工程均**仅作示例演示，永不打包对外发布**（见 `PLAN.md` §1.6）。

| 示例目录 | 所用集成表面 | 目标平台 | 演示内容 |
|---|---|---|---|
| [`deepseek-harness/`](deepseek-harness/README.zh-CN.md) | DeepSeek Harness | MCP stdio | 用 DSH 配置补丁启动 `bleng-desktop mcp`。 |
| [`zed/`](zed/README.zh-CN.md) | Zed Agent | MCP stdio | 配置上下文服务器与限定工具范围的 Agent 配置。 |
| [`rust-client/`](rust-client/README.zh-CN.md) | `bleng-client` | Unix | 通过 Socket 查询已有守护进程，不另开 BLE owner。 |
| [`tauri-quickstart/`](tauri-quickstart/README.zh-CN.md) | `@blengine/tauri-bleng` + `tauri-plugin-bleng` | macOS + iOS + Android | 最小单窗口 Tauri 2 应用，自带精简独立前端 `ui/`（扫描、连接、断开与退出资源归零检查） |
| [`react-native-bleng-quickstart/`](react-native-bleng-quickstart/README.zh-CN.md) | `@blengine/react-native-bleng` | iOS + Android | 符合 React Compiler 规范的最小 React Native 示例页（扫描 → 连接 → 发现 GATT → 读取 → 订阅 → 断开 → 关闭） |
| [`flutter-bleng-quickstart/`](flutter-bleng-quickstart/README.zh-CN.md) | `flutter_bleng` | Android + iOS + macOS | 最小 Flutter 应用，演示通过 `createBlengCentral()` 直接走 `dart:ffi` 完成初始化、有界扫描拉取、停止与会话关闭 |

## 分层与边界约束

- [桌面应用](../apps/bleng-cli/README.zh-CN.md)只发布一个 `bleng-desktop` 二进制。示例使用该程序或库，不另行实现 CLI、守护进程或 MCP 服务。`serve --stdio` 使用 `bleng-wire`，不是 MCP。
- 任何发布包层（`crates/`、`backends/`、`integrations/`、`frontends/`）**绝不允许**反向依赖 `examples/`。
- 完整的自动化验证宿主与 18 场景真机射频工作台位于 [`../tests/consumers/`](../tests/consumers/README.zh-CN.md)，`examples/` 与 `tests/consumers/` 之间严禁互相依赖（由 `tools/tests/test_layering.py` 强制守卫）。
