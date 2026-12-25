# `bleng-ffi` — L3 统一跨语言 Stable UniFFI 原生镜像

[English](README.md) · [简体中文](README.zh-CN.md)

全仓**唯一**的跨语言 FFI 原生镜像 crate，严格只导出两个 UniFFI 组件：
- `bleng_core`：纯值共享 DTO 与 `OperationFailure`；
- `bleng_ffi`：`Central` 会话门面、`CentralFfiError` 以及绑定到特定 Owner 的全部能力视图（`Central*` / `Foreign*`）。

React Native 的 `ubrn` JSI 桥、Flutter 的 `uniffi-dart` `dart:ffi` 绑定，以及预编译的 Apple `BlengFfiNative` XCFramework、macOS `libbleng_ffi.dylib` 和 Android `dev.blengine:bleng` AAR 全部由这一个 crate 产出。

```mermaid
flowchart TD
    subgraph Rust["Rust 核心与平台后端"]
        CORE["bleng-core (纯值 DTO)"]
        ENG["bleng (异步引擎)"]
        APL["backends/apple"]
        AND["backends/android"]
    end

    subgraph Image["唯一跨语言镜像: crates/bleng-ffi"]
        UC["UniFFI: bleng_core"]
        UF["UniFFI: bleng_ffi"]
        RET["原生保留 (JNI 与 C ABI)"]
    end

    subgraph Targets["原生产物与生成绑定"]
        XCF["BlengFfiNative.xcframework"]
        AAR["dev.blengine:bleng AAR"]
        DYL["libbleng_ffi.dylib"]
        UBRN["RN ubrn JSI 绑定"]
        DART["Flutter uniffi-dart"]
        SNAP["6 份 api-snapshots"]
    end

    CORE --> UC
    ENG --> UF
    APL -.->|"Apple 目标链接"| UF
    AND -.->|"Android 目标链接"| UF

    UC --> XCF
    UF --> XCF
    RET --> XCF
    UC --> AAR
    UF --> AAR
    RET --> AAR
    UF --> DYL
    RET --> DYL

    UF --> UBRN
    UF --> DART
    UF --> SNAP
```

## 设计初衷

- **保持 L0 纯洁**：`bleng-core` 不携带任何运行时对象指针，只有纯值结构体跨过 UniFFI 边界；
- **单一外部语义真源**：所有跨语言宿主看到的门面类名、方法签名与错误变体全部收口在一处；
- **多端生成绑定同源校验**：Kotlin/Swift 导出面由 `api-snapshots/` 下的 6 份快照严格锁死，React Native（`just react-native::ubrn-generated-check`）与 Flutter（`just flutter::generated-check`）的检入绑定也直接对本镜像做无漂移校验。

## 目录结构与阅读顺序

1. `src/lib.rs`：声明 `bleng_core::uniffi_reexport_scaffolding!()` 与 `uniffi::setup_scaffolding!()` 两个组件，全 crate 启用 `#![deny(unsafe_code)]`（仅在 `retention/{abi,android}.rs` 的 5 个 FFI/JNI 入口做函数级豁免）。
2. `src/central.rs`、`src/central/{state,rollback,retire}.rs`、`src/failure.rs`：`Central` 平台构造器（`native_android`、`native_apple`）、生命周期状态机（`start`、`shutdown`、`shutdown_receipt`）及统一等待/取消辅助函数。
3. `src/views/{adapter,companion,scan,connection,link,gatt,notification}.rs`：按业务域拆分的跨语言能力对象，直接委托给 `bleng::Bleng` 与有界观察流（并支持批量拉取 `next_event_batch` 以消除高频广播时的跨语言往返开销）。
4. `src/retention/{registry,abi,android}.rs`：进程级多槽位 Owner 保留注册表，在宿主引擎热重载或销毁时凭单调 `token` 在 10 秒预算内安全执行阻塞退休（统一导出 C ABI `bleng_central_retain` / `bleng_central_retire` / `bleng_central_finalize_owner`，Android 额外导出 `CentralLifetime` JNI）。
5. `src/uniffi_bindgen.rs`：供绑定生成工具调用的 `bindgen` 二进制入口。
6. 下游消费方：[`integrations/react-native-bleng/`](../../integrations/react-native-bleng/README.zh-CN.md) 与 [`integrations/flutter-bleng/`](../../integrations/flutter-bleng/README.zh-CN.md)。

## Android Java 生命周期接缝

`java/dev/blengine/bleng/rust/CentralLifetime.java` 声明了 Android 侧的 `hold` / `retire` 原生入口，JNI 符号由 `src/retention/android.rs` 导出。`dev.blengine:bleng` AAR 包含 `CentralLifetime`、`BlengSeam`、`CompanionDeviceService`、伴生设备清单声明和 JNI 保留规则，每个 ABI（`arm64-v8a`、`x86_64`）只带一份 `libbleng_ffi.so`。

`just ffi::android-bleng-build` 生成的 Kotlin 源码供 ELF 审计和 React Native 宿主的 `androidTest` 使用。只有仪器测试使用这些绑定和 JNA，并复用应用内的原生镜像。Maven 发布物没有运行时依赖。`just binding::snapshot-check` 独立生成并校验 Kotlin ABI 快照。

## 契约与快照状态

属于 **ABI 冻结保护层**，对应 `api-snapshots/bleng-core-{rust,kotlin,swift}.txt` 与 `api-snapshots/bleng-{rust,kotlin,swift}.txt`。此处任何公开 UniFFI 符号的增删改均视为公共 API 变更，必须经过评审与报告记录。
