# `flutter_bleng` — Flutter 跨平台 FFI 集成

[English](README.md) · [简体中文](README.zh-CN.md)

面向 BLEngine 正式包产品线的 Flutter FFI 插件，统一支持 **Android（API 31+）**、**iOS** 与 **macOS**。

- 面向业务接入方的 Dart API 参考手册：[`API.zh.md`](API.zh.md) · [English](API.md)
- 最小可运行示例：[`examples/flutter-bleng-quickstart`](../../examples/flutter-bleng-quickstart/README.zh-CN.md)
- 正式 18 场景真机射频工作台宿主：[`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.zh-CN.md)

## 核心架构与边界

```mermaid
flowchart TD
    subgraph Dart["Flutter Dart Isolate"]
        FAC["Dart 类型化门面"]
        GEN["uniffi-dart dart:ffi"]
        LC["极薄生命周期桥"]
    end

    subgraph Native["极薄平台生命周期插件"]
        KT["BlengFlutterPlugin.kt"]
        SW["BlengFlutterPlugin.swift"]
        HK["hook/build.dart"]
    end

    subgraph Image["唯一原生镜像: libbleng_ffi"]
        FFI["bleng_core + bleng_ffi"]
        RET["原生保留表 (JNI / C ABI)"]
        SEAM["BlengSeam / CoreBluetooth"]
    end

    FAC -->|"BLE 命令与 64 条批量拉取"| GEN
    FAC -->|"ensureReady / hold / retire"| LC
    GEN --> HK
    HK --> FFI
    LC --> KT
    LC --> SW
    KT --> RET
    KT --> SEAM
    SW --> RET
    RET --> FFI
    FFI --> SEAM
```

`flutter_bleng` 与 `@blengine/react-native-bleng` 共享**完全相同的 Rust 内核与单一跨语言原生镜像（`crates/bleng-ffi`）**，不在 Dart 或原生插件层维护第二套蓝牙状态机，也不通过 `MethodChannel` 转发任何蓝牙业务字节：

- **单一原生 FFI 镜像（`crates/bleng-ffi`）**：通过 UniFFI `0.32.2` 严格导出 `bleng_core`（纯值 DTO）与 `bleng_ffi`（`Central` 会话门面及各域能力句柄）。
- **`dart:ffi` 零通道直连**：所有 BLE 命令提交、GATT 特征/描述符读写以及批量流拉取（`nextObservations`，单次跨越最多拉取 64 条缓存广播或通知以抵御 UI Isolate 短暂繁忙）均在 Dart 内直接通过 `dart:ffi` 调用 `libbleng_ffi`，绑定代码由锁定的 [`VIDLG/uniffi-dart`](../../tools/uniffi-dart/README.zh-CN.md) 生成并检入 `lib/src/generated/`。
- **Dart Native Assets（`hook/build.dart`）** 将 `package:flutter_bleng/uniffi:bleng_ffi` 映射到进程内唯一的原生镜像。
  - **iOS 与 macOS** 使用 `LookupInProcess()`。SwiftPM 在两个平台静态链接同一个通用 `BlengFfiNative.xcframework`。插件注册时调用生成的 `CBlengFfiAnchor`，避免死代码裁剪移除 Dart 和生命周期入口。
  - **Android** 通过 `DynamicLoadingSystem` 加载 `dev.blengine:bleng` AAR 内的 `libbleng_ffi.so`。
- **极薄生命周期原生插件（`dev.blengine.flutter/lifecycle`）**：该通道仅承载 `ensureReady`、`hold` 与 `retire` 三个生命周期动作：
  - **Android（`BlengFlutterPlugin.kt`）**：加载 `libbleng_ffi.so`，执行每进程一次的 `BlengSeam.initialize(applicationContext)`，通过 `CentralLifetime.hold(ownerId)` 登记原生保留凭证，并在 Flutter Engine 卸载（`onDetachedFromEngine`）或发生重复 `hold` / 卸载竞态时在预算内安全执行 `retire` 回收。
  - **iOS 与 macOS（`BlengFlutterPlugin.swift`）**：将 `hold` / `retire` 转发至 C ABI `bleng_central_retain` / `bleng_central_retire`，保证热重启或引擎销毁不会遗留悬空蓝牙连接或扫描会话。
- **三端 API 与错误码机械对齐**：`tools/abi/parity.py`（`pixi run just binding::api-parity`）自动校验 `flutter_bleng` 的公开方法名与错误码投影和 React Native、Tauri 保持严格一致。

## 各平台原生产物依赖与本地准备

| 目标平台 | 消费的原生产物 | 本地仓库前置构建命令 |
|---|---|---|
| **Android** (minSdk 31) | 本地 Maven 仓库中的 `dev.blengine:bleng:0.5.1` AAR（`.work/staged/android-bleng-maven`） | `pixi run just ffi::android-bleng-build` |
| **iOS 与 macOS** | SwiftPM 二进制目标 `apple/BlengFfiNative.xcframework`，相对于各自的 `Package.swift` | `pixi run just ffi::apple-bleng-package && pixi run python -m tools.react_native.stage_apple` |

> Apple 侧（iOS / macOS）全面采用 **Swift Package Manager**（`ios/flutter_bleng/Package.swift` 与 `macos/flutter_bleng/Package.swift`，要求 Flutter `>= 3.44.0`），已彻底移除 CocoaPods。发布态可通过 `just package::flutter-spm-manifest` 渲染 `url:` + `checksum:` 清单。

### macOS 开发与测试

准备好静态产物后，运行 `pixi run just flutter::consumer-macos-build`。该命令根据生成的锚点逐架构检查 dyld 导出符号，发现额外打包的 BLEngine 框架或动态库时会报错。如果增量构建残留旧版 `bleng_ffi.framework`，请清理消费端构建产物后重新构建。自定义宿主导出列表必须允许 `dlsym` 解析全部锚定符号。

未链接 SwiftPM 插件的独立 Dart 测试和开发环境可运行 `pixi run just flutter::macos-bleng-build`，并将 `BLENG_MACOS_DYLIB`（或 `BLENG_FFI_LIBRARY_PATH`）显式设为链接 Apple 后端的动态库绝对路径。钩子不会搜索 `.work` 或随包附带的框架。SwiftPM 应用请保持这两个变量未设置，避免加载两个 Rust owner 注册表。由于 Flutter 会过滤钩子环境变量，`pixi run just flutter::macos-smoke` 会为 `flutter_tester` 指定路径，在测试进程内加载镜像。该冒烟测试使用真实 CoreBluetooth，离线单元测试无需动态库。

## 重新生成与校验 Dart 绑定

下游使用者无需运行代码生成器；`lib/src/generated/`（`bleng_core.dart`、`bleng_ffi.dart`、`uniffi_runtime.dart` 与 `SHA256SUMS`）已按确定性组件顺序（先 `bleng_core` 后 `bleng_ffi`）检入版本库。以下命令也会生成和检查两个 Apple 平台的锚点。仅离线检查锚点可运行 `pixi run python integrations/flutter-bleng/scripts/generate-ios-ffi-anchor.py --check`。

```sh
pixi run just flutter::uniffi-dart-build-port   # 首次维护者构建：拉取并编译锁定版 VIDLG/uniffi-dart
pixi run just flutter::generate                 # 在经评审的 ABI 变更后重新生成绑定
pixi run just flutter::generated-check          # 在临时目录全新生成并逐文件校验无任何漂移
```

## 日常门禁与真机验证命令

```sh
pixi run just flutter::gate                      # 绑定无漂移校验 + 三个工程静态分析 + 全部单元/组件测试
pixi run just flutter::macos-smoke               # macOS 真实 CoreBluetooth FFI 启动与 retain/retire 冒烟
pixi run just flutter::consumer-android-minify   # 构建 R8 混淆 Release APK 并校验 BlengSeam 30/30 JNI 方法保留
pixi run just flutter::consumer-ios-device-build # 从 blengine.local.toml 读取本地 Team ID 构建签名真机 Runner.app
```

Android（一加 PHB110 + nRF52840 `dk_a`，18/18 场景全过）与 iOS（iPhone 14 Plus + nRF52840 `dk_b`，18/18 场景 + `manual-bonding` 全过）的候选真机射频证据已归档于 [`docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md`](../../docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md)。
