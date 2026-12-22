# `tests/consumers/tauri-bleng` — Tauri 2 自动化测试工作台宿主

[English](README.md) · [简体中文](README.zh-CN.md)

面向 [`integrations/tauri-plugin-bleng`](../../../integrations/tauri-plugin-bleng/README.zh-CN.md) 的自包含下游消费者与**自动化工作台应用**（独立 Cargo Workspace，桌面二进制名 `bleng-desktop-window`，同时承载 iOS 与 Android 移动测试宿主）。它是 [`react-native-bleng/`](../react-native-bleng/README.zh-CN.md) 与 [`flutter-bleng/`](../flutter-bleng/README.zh-CN.md) 在 Tauri 技术栈上的对等验证宿主。

本工程严格仅消费包级产物——`crates/`、`integrations/` 与共享前端 [`frontends/dashboard`](../../../frontends/dashboard/README.zh-CN.md)——绝不依赖 `examples/`，并直接读取 [`tests/scenes/`](../../scenes/README.zh-CN.md) 与 `tools/rf/plans.py` 中的跨端声明式场景计划。供人工点击体验的最小示例独立存放在 [`examples/tauri-quickstart`](../../../examples/tauri-quickstart/README.zh-CN.md)。

| 路径 | 职责说明 |
|---|---|
| `Cargo.toml`、`src/` | 工作台应用 Crate（`bleng-tauri`，库 `bleng_tauri_lib`，桌面二进制 `bleng-desktop-window`） |
| `src/scene.rs` | 进程内场景执行器，直接驱动 WebView 首屏固定的 `data-testid` 机器面 |
| `tauri.conf.json`、`capabilities/`、`Info.plist`、`Entitlements.plist`、`icons/` | 应用壳配置（`dev.blengine.workbench`）、CSP 与 ACL 权限授予 |
| `gen/apple`、`gen/android` | 已加入 `.gitignore` 的生成移动工程壳（Android 插件模块由 `tauri-build` 自动织入，无需手写 Kotlin 补丁） |
| [`tests/scenes/`](../../scenes/README.zh-CN.md) | 与浏览器消费者 `tests/consumers/desktop` 共用的声明式 JSON 场景计划 |
| [`APP.md`](APP.md) | 移动端工程生成与运行细节说明 |

## 一套声明式计划模型，覆盖三种运行载体

| 运行载体 | 执行入口 | 装配后端 | 验证的契约边界 |
|---|---|---|---|
| **macOS 桌面窗口（离线模拟）** | `just tauri::scene <name>` / `just tauri::scenes` | `backends/in-memory`（`fake`） | 真实 Tauri 窗口、`@blengine/tauri-bleng` IPC 与全部 20 条确定性场景闭环 |
| **macOS 桌面窗口（真实蓝牙）** | `just tauri::scenes-radio` / `apple-native-basic-scenes` | `backends/apple`（纯 Rust CoreBluetooth） | Mac 内置蓝牙控制器 + 对接单轨 Rust `nrfix gatt` DK-A 的轻量 UI 冒烟（含 `.app` LaunchServices 打包权限门禁；完整 16 场景 macOS 射频归口至 `just test::rf-rust-apple`） |
| **Android 与 iOS 移动端** | 离线模拟门：`just tauri::{android,ios}-scenes`；真机射频：`just tauri::{android,ios}-managed-{scene,sequence}` | `fake`（模拟器/软件门）或 `backends/android` / `backends/apple`（真机 RF） | 移动壳命令通路（`fake`）以及与 RN、Flutter 完全对齐的 18 场景真机射频（`tools.rf`） |

所有计划只操作 Dashboard 首屏固定的 `data-testid` 节点（`phase`、`adapter-state`、`advertisement`、`characteristic`、`log-line` 等），零滚动、零坐标猜测；首步强制校验宿主平台属性（`host-platform = test` vs `apple`、`adapter-state = powered_on`），杜绝假后端运行结果冒充真机射频证据。

## 三类场景清单

1. **20 条 `fake` 内存模拟场景**（`tauri::scenes`、`tauri::ios-scenes`、`tauri::android-scenes` 及浏览器 `desktop::desktop-e2e` 共用）：
   `scan`、`scan-filter`、`cancel-connect`、`connect-failure`、`gatt`、`io`、`io-hex`、`notify`、`descriptor`、`link-facts`、`bonds`、`devices-query`、`devices-kinds`、`adopt`、`adopt-platform`、`auto-connect`、`disconnect`、`passive-disconnect`、`recovery`、`recovery-ten`。（插件全部 41 条命令——含仅 Android 支持的伴随设备在场——亦由 `just tauri::plugin-test` 在 `MockRuntime` 下全覆盖。）
2. **macOS CoreBluetooth `radio-*` 桌面轻量射频冒烟**：
   - 仅本机蓝牙控制器（`tauri::scenes-radio`）：`radio-ready`、`radio-scan`。
   - 对接单轨 Rust `nrfix gatt` DK-A 的轻量 UI 冒烟（`tauri::apple-native-basic-scenes`）：`radio-connect`、`radio-gatt`、`radio-io`、`radio-write-commit`。（完整的 16 场景 macOS 蓝牙协议/故障/订阅/看门狗/恢复/双板射频统一在 Layer 1 纯 Rust 套件 `just test::rf-rust-apple` 执行。）
3. **18 条移动端统一真机 RF 场景（`tools/rf/plans.py`）**：
   通过 `just tauri::{android,ios}-managed-{scene,sequence}`（以及交互配对专项 `just tauri::{android,ios}-manual-bonding`）在物理 Android 手机与签名 iPhone 上执行，产出与 React Native、Flutter 完全同构的封存证据包。

## 三级证据边界

1. **软件级证据（`fake` 后端 / `MockRuntime`）**：`tauri::gate`、`tauri::scenes`、`tauri::ios-scenes`、`tauri::android-scenes`，证明 IPC、ACL 权限与 UI 状态投影，**绝非射频证据**。
2. **桌面射频证据**：`tauri::scenes-radio`、`tauri::apple-native-basic-scenes`、`tauri::bundle-radio-*`（UI 与 TCC 冒烟）以及 `test::rf-rust-apple`（完整 16 场景 Rust BLE RF），覆盖 Mac 蓝牙控制器与物理 Rust/Embassy `nrfix` nRF52840 外设。
3. **移动真机射频证据**：`tauri::{android,ios}-managed-{scene,sequence}`，在亮屏解锁的 Android 真机或签名 iPhone 上与经鉴证的 Rust/Embassy `nrfix` nRF52840 外设完成端到端交互并核验封存证据包。

## 常用检查与运行命令

```sh
# 1. 全套零硬件离线 Tauri 门禁（UI 新鲜度 + 图标 + 13 项打包不变量 + 41 命令单测 + 场景控件对齐守卫）：
pixi run just tauri::gate

# 2. 单独执行场景计划与 Dashboard data-testid 静态对齐守卫：
pixi run python -m unittest tools.tests.tauri.test_scene_plans -q

# 3. 桌面窗口 fake-backend 自动化执行（回执输出至 .work/desktop-scenes/）：
pixi run just tauri::scene scan
pixi run just tauri::scenes

# 4. macOS CoreBluetooth 桌面真射频场景（须获会话授权；外设场景需独占 DK 租约）：
pixi run just tauri::scenes-radio
pixi run just tauri::radio-fixture a
pixi run just tauri::scene-radio radio-gatt
pixi run just peripheral::nrf52840-stop

# 5. Android 与 iPhone 真机 18 场景托管 RF 序列入口：
pixi run just tauri::android-managed-sequence --help
pixi run just tauri::ios-managed-sequence --help
```
