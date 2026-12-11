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
- **Dart Native Assets（`hook/build.dart`）自动符号解析**：
  - **iOS**：映射为 `LookupInProcess()`（由 SwiftPM `ios/flutter_bleng/Package.swift` 将 `BlengFfiNative.xcframework` 静态链接进主进程可执行文件，并通过 `CBlengFfiAnchor` 保证全部 336 个 FFI 符号在 Release 死代码裁剪下完整保留）；
  - **Android**：映射为 `DynamicLoadingBundled()`（加载 `dev.blengine:bleng` AAR 内打包的 `libbleng_ffi.so`）；
  - **macOS**：自动打包 `.work/cargo-target/apple/{release,debug}/libbleng_ffi.dylib`（优先 Release，亦可通过 `BLENG_MACOS_DYLIB` 指定）为 `CodeAsset`，静态链接场景平滑回退至 `DynamicLoadingProcess()`。
- **极薄生命周期原生插件（`dev.blengine.flutter/lifecycle`）**：该通道仅承载 `ensureReady`、`hold` 与 `retire` 三个生命周期动作：
  - **Android（`BlengFlutterPlugin.kt`）**：加载 `libbleng_ffi.so`，执行每进程一次的 `BlengSeam.initialize(applicationContext)`，通过 `CentralLifetime.hold(ownerId)` 登记原生保留凭证，并在 Flutter Engine 卸载（`onDetachedFromEngine`）或发生重复 `hold` / 卸载竞态时在预算内安全执行 `retire` 回收。
  - **iOS 与 macOS（`BlengFlutterPlugin.swift`）**：将 `hold` / `retire` 转发至 C ABI `bleng_central_retain` / `bleng_central_retire`，保证热重启或引擎销毁不会遗留悬空蓝牙连接或扫描会话。
- **三端 API 与错误码机械对齐**：`tools/abi/parity.py`（`pixi run just binding::api-parity`）自动校验 `flutter_bleng` 的公开方法名与错误码投影和 React Native、Tauri 保持严格一致。

## 各平台原生产物依赖与本地准备

| 目标平台 | 消费的原生产物 | 本地仓库前置构建命令 |
|---|---|---|
| **Android** (minSdk 31) | 本地 Maven 仓库中的 `dev.blengine:bleng:0.2.0` AAR（`.work/staged/android-bleng-maven`） | `pixi run just ffi::android-bleng-build` |
| **iOS** | SwiftPM `BlengFfiNative.xcframework` 二进制目标（`ios/flutter_bleng/Package.swift` + `.work/staged/apple-bleng`） | `pixi run just ffi::apple-bleng-package && pixi run python -m tools.react_native.stage_apple` |
| **macOS** | 链接 Apple CoreBluetooth 后端的 `libbleng_ffi.dylib`（`.work/cargo-target/apple/`） | `pixi run just flutter::macos-bleng-build` |

> Apple 侧（iOS / macOS）全面采用 **Swift Package Manager**（`ios/flutter_bleng/Package.swift` 与 `macos/flutter_bleng/Package.swift`，要求 Flutter `>= 3.44.0`），已彻底移除 CocoaPods。发布态可通过 `just package::flutter-spm-manifest` 渲染 `url:` + `checksum:` 清单。

## 重新生成与校验 Dart 绑定

下游使用者无需运行代码生成器；`lib/src/generated/`（`bleng_core.dart`、`bleng_ffi.dart`、`uniffi_runtime.dart` 与 `SHA256SUMS`）已按确定性组件顺序（先 `bleng_core` 后 `bleng_ffi`）检入版本库：

```sh
pixi run just flutter::uniffi-dart-build-port   # 首次维护者构建：拉取并编译锁定版 VIDLG/uniffi-dart
pixi run just flutter::generate                 # 在经评审的 ABI 变更后重新生成绑定
pixi run just flutter::generated-check          # 在临时目录全新生成并逐文件校验无任何漂移
```

## 日常门禁与真机验证命令

```sh
pixi run just flutter::gate                      # 绑定无漂移校验 + 三个工程静态分析 + 全部单元/组件测试
pixi run just flutter::macos-smoke               # macOS 真实 CoreBluetooth FFI 启动与 retain/retire 冒烟
pixi run just flutter::consumer-android-minify   # 构建 R8 混淆 Release APK 并校验 BlengSeam 28/28 JNI 方法保留
pixi run just flutter::consumer-ios-device-build # 从 blehub.local.toml 读取本地 Team ID 构建签名真机 Runner.app
```

Android（一加 PHB110 + nRF52840 `dk_a`，18/18 场景全过）与 iOS（iPhone 14 Plus + nRF52840 `dk_b`，18/18 场景 + `manual-bonding` 全过）的候选真机射频证据已归档于 [`docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md`](../../docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md)。
