# `examples/tauri-quickstart` — Tauri 2 最小快速开始示例

[English](README.md) · [简体中文](README.zh-CN.md)

基于 [`integrations/tauri-plugin-bleng`](../../integrations/tauri-plugin-bleng/README.zh-CN.md) 与 `@blengine/tauri-bleng` 的最小 Tauri 2 示例应用：一个桌面窗口、一个进程内 `Bleng` Owner，以及位于 `ui/` 下短小易读的独立前端（仅演示初始化、扫描、连接、断开与退出时资源归零）。完整 JS 接口手册见 [`API.zh.md`](../../integrations/tauri-plugin-bleng/API.zh.md)。

| 目录 | 职责区分 |
|---|---|
| `examples/tauri-quickstart`（本目录） | 面向接入者的最小用法示例（深色主题窗口，不含 `--scene` 参数，也不嵌入任何自动化测试计划） |
| `examples/tauri-quickstart/ui` | 示例自有前端（React 19 + Astryx/StyleX + React Compiler，直接引用 `@blengine/tauri-bleng`） |
| [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.zh-CN.md) | 自动化测试工作台（嵌入 `frontends/dashboard` 固定视口机器面，承载桌面与移动端自动化场景） |
| [`integrations/tauri-plugin-bleng`](../../integrations/tauri-plugin-bleng/README.zh-CN.md) | 两个应用共同消费的 Tauri 2 插件与前端包 |

## 构建与运行

```sh
# 1. 首次安装 ui/ 前端依赖并构建静态资源（生成内容指纹戳 ui-build.json）：
pixi run just tauri::quickstart-ui-deps
pixi run just tauri::quickstart-ui

# 2. 构建并启动桌面窗口（默认使用无硬件 fake 模拟后端）：
pixi run just tauri::quickstart-build
pixi run just tauri::quickstart-run

# 3. 链接真实 macOS CoreBluetooth 后端构建并启动（输出至独立目录 .work/cargo-target/quickstart-apple）：
pixi run just tauri::quickstart-apple-build
pixi run just tauri::quickstart-run apple
```

桌面二进制可通过 `--backend <fake|apple>` 或环境变量 `BLENG_DESKTOP_BACKEND` 选择已链接的后端。`apple` 的别名为 `macos`，`fake` 的别名为 `in-memory` 和 `in_memory`。未知后端名会触发退出码 `2`。

| 构建形态 | 默认装配后端 | 运行时覆盖方式 |
|---|---|---|
| 普通构建（无额外 feature） | `fake`（内存模拟后端，无射频） | `--backend apple`（需已编译进对应特性） |
| `--features apple-backend` | `apple`（纯 Rust CoreBluetooth，`backends/apple`） | `--backend fake` 或 `BLENG_DESKTOP_BACKEND=fake` |

## 移动端交叉编译与装配

`src/lib.rs` 同时声明了 `#[cfg_attr(mobile, tauri::mobile_entry_point)]`，使同一套代码支持桌面、iOS 与 Android：

| 目标平台 | 选择的后端 | 说明 |
|---|---|---|
| **Desktop (macOS)** | `--backend` / `BLENG_DESKTOP_BACKEND` | 单实例保护（`tauri-plugin-single-instance`），二次启动自动聚焦现有窗口 |
| **Android** | `init(BackendChoice::Android)` | 由插件内置的 Android 模块完成 `BlengSeam` 初始化并装配 `backends/android` |
| **iOS（开启 `apple-backend`）** | `backends/apple`（纯 Rust CoreBluetooth） | 真机签名运行 |
| **iOS（未开启 `apple-backend`）** | `backends/in-memory`（`fake`） | 供无蓝牙守护进程的 iOS 模拟器离线验证编译与启动 |

无需真机即可执行移动端库交叉编译检查：`pixi run just tauri::quickstart-mobile-check aarch64-apple-ios`（以及 `aarch64-linux-android`）。

## 日志订阅纪律（`tracing`）

底层所有库与插件仅发出 `tracing` 事件而不擅自安装全局订阅器；本应用作为顶层宿主进程按平台安装对应日志出口：

| 平台 | 日志输出目标 | 过滤控制 |
|---|---|---|
| **Desktop / iOS** | `stderr` | `RUST_LOG=debug` 或 `RUST_LOG=bleng=trace,tauri_plugin_bleng=trace` |
| **Android** | `logcat`（`tracing-android`） | 编译期/运行期 `tracing` 级别过滤 |

`eprintln!` 仅保留给 CLI 参数报错与带 `bleng: ` 前缀的退出资源归零回执（在 `RunEvent::Exit` 中显式调用 `tauri_plugin_bleng::shutdown` 输出）。

## 目录文件清单

| 路径 | 职责 |
|---|---|
| `src/lib.rs` | 跨平台共享入口：日志安装、后端选择、单实例插件与 `tauri_plugin_bleng` 注册、退出资源归零回调 |
| `src/main.rs` | 桌面端 CLI 入口（`clap` 解析 `--backend`、`--help`、`--version`） |
| `ui/` | 独立极简前端工程（React + Astryx + React Compiler，严格无内联样式以符合窗口 CSP） |
| `tauri.conf.json` / `capabilities/default.json` | 窗口配置、`frontendDist`（`ui/dist`）、CSP 及 `bleng:default` 权限授予 |
| `Info.plist` / `Entitlements.plist` | Apple 蓝牙权限用途文案与沙盒蓝牙权限声明（由 `just tauri::bundle-check` 离线核验） |
