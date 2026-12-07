# BLEngine 测试执行指南

[English](README.md) · [简体中文](README.zh-CN.md)

本目录把 [`.plan/PLAN.md`](../../.plan/PLAN.md) 中的验证要求组织为当前维护的执行入口，覆盖 4 层 Rust 架构、桌面/Tauri、Apple、Android、React Native 与 Flutter 各条测试链路。

- 架构、公共契约与阶段准出条件的唯一权威源为 [`.plan/PLAN.md`](../../.plan/PLAN.md)，日常工程护栏见 [`AGENTS.md`](../../AGENTS.md)。
- 历史 Windows/Linux 桌面后端、Android Kotlin / Apple Swift 后端、QEMU/BLESS 与 `react-native-internal` 等已退役或延后链路不再属于当前测试图。
- 单次候选运行事实、失败边界与封存回执统一归档在 [`reports/`](reports/README.zh-CN.md)（按 `YYYY-MM/` 分月存放）；构建、模拟器或 `in-memory` 假后端通过绝不等同于真实 RF 通过。

## Just 命令命名空间

运行 `pixi run just --list --list-submodules` 可查看完整列表，核心入口如下：

- **根级聚合**：`pixi run just fmt`、`check`、`lint`、`verify`、`docs-check-mermaid`、`work-audit`、`work-report` / `work-clean`。
- **`just test::*`**：Rust 工作区测试（`all`、`core`、`bleng-core`、`bleng`、`uniffi`、`conformance`）、零硬件 Python 工具链测试（`tools`）、nRF52840 宿主协议测试（`nrf52840`）。
- **`just binding::*`**：核对 6 份已审 API 快照（`snapshot-check`）、人可读冻结清单（`freeze-inventory-check`）、RN / Tauri / Flutter 三端 API 与错误码机械对齐（`api-parity`）以及冻结闭环检查（`closed-loop`、`closed-loop-offline`）。
- **`just ffi::*`**：两组件（`bleng_core` + `bleng_ffi`）Apple XCFramework 与 Android AAR 构建及 ELF/符号审计（`apple-bleng-package`、`android-bleng-build`、`android-bleng-audit`）。
- **`just react-native::*`**：`ubrn-generated-check`、正式消费者类型与组件测试、R8 混淆验证、Android/iOS 托管 18 场景 RF 序列与 TypeDoc 站点检查。
- **`just flutter::*`**：`generated-check`、离线全套门禁（`gate`：绑定新鲜度 + 三个工程 `dart analyze --fatal-infos` + 单测/组件测试）、macOS 真实 FFI 冒烟（`macos-smoke`）、Android R8 混淆 DEX 接缝审计（`consumer-android-minify`）、iOS 真机自动签名构建（`consumer-ios-device-build`）及 Android/iOS 托管 18 场景 RF 序列。
- **`just tauri::*`**：Tauri 插件与 workbench/quickstart 门禁（`gate`、`scenes`、`apple-*`、`android-*`、`ios-*`）。
- **`just desktop::*`**：桌面 CLI/守护进程（`examples/desktop/cli`）、共享 `frontends/dashboard` 构建校验与 Playwright 真实 Chrome E2E（`desktop-e2e`）。
- **`just android::*` / `just apple::*` / `just peripheral::*`**：SDK/签名预检、陈旧租约回收与独立 **nRF52840 Multifunction Fault v2 + BTP** 外设体检。
- **`just package::*`**：本地 `dist/` 交付包构建、新鲜度与下游安装冒烟（`all`、`maven`、`apple`、`verify`、`stale`、`smoke`、`gate`、`release`）。

## 日常、功能与候选验证分档

```mermaid
flowchart BT
    T1["第 1 层: 契约与一致性"] -->|"cargo test"| T2["第 2 层: 后端状态机单测"]
    T2 -->|"无硬件映射"| T3["第 3 层: FFI、R8 与快照"]
    T3 -->|"三端 API 对齐"| T4["第 4 层: 隔离宿主与模拟"]
    T4 -->|"独占物理租约"| T5["第 5 层: 真机 18 场景 RF"]
```

| 变更范围 | 推荐离线执行入口 | 绝不隐式追加的操作 |
|---|---|---|
| 核心 Rust / 契约改动 | `pixi run just test::core`、`test::conformance`、`binding::snapshot-check` | 无关平台真机 RF、清空全局缓存 |
| 平台后端改动 | `cargo test -p bleng-backend-apple` / `bleng-backend-android`、`just ffi::android-bleng-build` | 未授权真机序列 |
| React Native 改动 | `just react-native::ubrn-generated-check`、`formal-host-check`、`formal-host-test`、`binding::api-parity` | 未授权真机安装或 RF |
| Flutter 改动 | `just flutter::gate`、`flutter::macos-smoke`、`binding::api-parity` | 未授权真机安装或 RF |
| 桌面 / Tauri 改动 | `just desktop::web-test`、`tauri::gate`、`desktop::desktop-e2e`、`binding::api-parity` | 真实空中射频场景 |
| 提交前综合离线门禁 | `pixi run just fmt`、`just lint`、`just verify`、`just test::tools`、`just docs-check-mermaid` | 物理设备/RF/刷机/签名 |
| 平台真机 / RF 验证 | 按下方平台指南显式运行（须在当前会话获用户明确授权，并独占手机与 DK 租约） | 隐式刷机、切换手机蓝牙、关闭未知 App |

## 平台与专题执行指南

- [Apple 后端与 iOS 真机验证](apple.zh-CN.md) · [English](apple.md)
- [Android 后端与真机验证](android.zh-CN.md) · [English](android.md)
- [Desktop 守护进程与 Tauri 执行指南](desktop.zh-CN.md) · [English](desktop.md)
- [移动端 3×2 进程内射频场景链路](mobile-scene-lanes.zh-CN.md) · [English](mobile-scene-lanes.md)
- [`.work/` 本地构建产物保留与清理策略](workspace-artifacts.zh-CN.md) · [English](workspace-artifacts.md)
- [候选测试报告账本说明](reports/README.zh-CN.md) · [English](reports/README.md)
