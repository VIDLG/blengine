# `tests/consumers/flutter-bleng` — 正式 Flutter 真机射频工作台宿主

[English](README.md) · [简体中文](README.zh-CN.md)

面向 [`integrations/flutter-bleng`](../../../integrations/flutter-bleng/README.zh-CN.md)（`flutter_bleng`）的自包含下游验证工作台，覆盖 **Android（API 31+）**、**iOS** 与 **macOS** 三端。

## 架构与契约对齐

```mermaid
flowchart LR
    IPC["bleng-scene.json IPC"] --> Bridge["SceneBridge"]
    Bridge --> Runner["SceneRunner"]
    Runner --> Reg["SceneHarnessRegistry"]
    Reg --> UI["置顶机器表面 UI"]
    UI --> Ctrl["WorkbenchController"]
    Ctrl -->|"dart:ffi"| Pkg["flutter_bleng"]
    Pkg --> Native["libbleng_ffi"]
```

- **纯公开包消费边界**：`pubspec.yaml` 仅依赖公开包 `flutter_bleng`，零 `examples/` 或内部 Rust crate 依赖。
- **跨框架一致的置顶机器表面（`lib/scene/` 与 `lib/workbench/`）**：
  - `ids.dart`（`WorkbenchIds`）由 `tools/tests/rf/test_workbench_ids.py` 自动与 `frontends/scene-contract/ids.ts` 逐项核对；
  - `run_status.dart` 与 `action_ledger.dart` 输出与 React Native / Tauri 完全同构的 42 字段 `run-status` 投影与有界 `action-ledger`；
  - `workbench_controller.dart` 管理会话启停、有界扫描拉取防重入、跨轮次状态重置、断链控制回收与全套 GATT / 描述符 / 设备清点 / 配对操作。
- **原子文件 IPC 进程内场景驱动（`scene_runner.dart` 与 `scene_bridge.dart`）**：
  - Android 侧通过 `MainActivity.kt` 提供 `applicationInfo.dataDir` 沙盒路径并剔除 `armeabi-v7a`/`x86` 干扰 ABI；
  - iOS 侧声明 `UIBackgroundModes: [bluetooth-central]` 并集成 `FormalNativeProcessIdentity.swift` 原生进程随机数挑战握手；
  - 完整支持 `wait`、`waitAny`、`still`、`tap`、`tapWhen`、`tapUntil`（含单调计数器 `advance`）、`read`、`setText`、`handoff`、`activate` 与 `background` 操作，所有回执与协调标记均通过 `.tmp -> rename` 原子落盘。

## 离线检查、构建与混淆审计命令

```sh
# 静态分析（--fatal-infos）+ 控制器与场景执行器单元测试：
pixi run just flutter::apps-test

# 构建 R8 混淆压缩 Release APK（arm64-v8a + x86_64）并校验 BlengSeam 30/30 个 JNI 静态入口完好保留：
pixi run just flutter::consumer-android-minify

# 为两个 Apple 平台准备同一份静态 SwiftPM 二进制
pixi run just ffi::apple-bleng-package
pixi run python -m tools.react_native.stage_apple

# 构建 macOS 调试应用并核验 FFI 符号，然后构建 iOS 模拟器应用
pixi run just flutter::consumer-macos-build
pixi run just flutter::consumer-ios-sim-build

# 构建物理 iPhone 签名的 Release Runner.app（自动从本地忽略的 blengine.local.toml 读取 Apple Team ID，工程内零硬编码）：
pixi run just flutter::consumer-ios-device-build
```

从动态链接迁移时，旧构建可能留下 `bleng_ffi.framework`。如果导出检查发现第二份镜像，请移走生成的 `build/macos/` 目录后重新构建。打包 Flutter 和 Apple 产物后，可运行 `pixi run just flutter::macos-archive-smoke` 在仓库外验证归档。

## 真机托管 18 场景 RF 序列与手动配对检查

真机运行需在当前会话获明确授权，并独占测试手机与 nRF52840 Multifunction Fault v2 开发板租约：

```sh
pixi run just flutter::consumer-android-managed-scene scan --help
pixi run just flutter::consumer-android-managed-sequence --help
pixi run just flutter::consumer-ios-managed-scene scan --help
pixi run just flutter::consumer-ios-managed-sequence --help
pixi run just flutter::consumer-android-manual-bonding --help
pixi run just flutter::consumer-ios-manual-bonding --help
```

Android（一加 PHB110 + `dk_a`）与 iOS（iPhone 14 Plus + `dk_b`）全部 18 个托管场景及 `manual-bonding` 实测通过记录详见 [`docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md`](../../../docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md)。
