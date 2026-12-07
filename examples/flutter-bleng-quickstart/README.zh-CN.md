# `examples/flutter-bleng-quickstart` — Flutter 最小快速开始示例

[English](README.md) · [简体中文](README.zh-CN.md)

消费 [`flutter_bleng`](../../integrations/flutter-bleng/README.zh-CN.md) 的最小可运行 Flutter 示例应用，同时支持 **Android（API 31+）**、**iOS** 与 **macOS**（核心代码集中在单文件 `lib/main.dart`，仅作为演示示例，永不对外打包发布）。

- Dart API 参考手册：[`integrations/flutter-bleng/API.zh.md`](../../integrations/flutter-bleng/API.zh.md)
- 自动化 18 场景真机射频工作台宿主：[`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.zh-CN.md)

## 示例展示的核心用法

1. **清晰的会话生命周期（`createBlengCentral` → `close`）**：点击按钮按需创建并持有当前平台的 Rust `Central`，读取初始蓝牙适配器状态快照（`AdapterSnapshot`），并在用户点击关闭或页面 `dispose()` 时安全释放原生资源。
2. **两阶段有界扫描拉取**：调用 `central.beginScan(...)` → `waitUntilStarted(5000)` 确认系统扫描启动，使用 `scan.nextEvent(2000)` 按需拉取广播样本（将 `bleng.timeout` 视为正常安静窗口），最后通过 `scan.beginStop().stop?.wait(5000)` 显式停止无线电扫描。
3. **操作互斥与结构化错误处理**：通过 `_busy` 状态防止启动、扫描与关闭并发重入，并统一捕获 `BlengOperationException` 展示结构化 `domain/code`。

## 离线检查与运行前置条件

```sh
# 离线静态分析与 Widget 组件测试（无需真机或原生产物暂存）：
cd examples/flutter-bleng-quickstart
dart analyze --fatal-infos .
flutter test

# 或在仓库根目录一键运行双 Flutter 应用测试：
pixi run just flutter::apps-test
```

在目标系统上实际编译运行前，请先执行对应平台的原生产物暂存：
- **macOS**：`pixi run just flutter::macos-bleng-build`，随后在示例目录运行 `flutter run -d macos`
- **Android**：`pixi run just ffi::android-bleng-build`，随后运行 `flutter run -d <device>`
- **iOS**：`pixi run just ffi::apple-bleng-package && pixi run python -m tools.react_native.stage_apple`，随后使用 `flutter build ios --simulator --no-codesign` 验证模拟器构建或在 Xcode 中配置本地开发者签名后真机运行
