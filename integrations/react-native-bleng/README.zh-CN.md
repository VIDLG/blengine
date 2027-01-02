# `@blengine/react-native` — React Native JSI 集成包

[English](README.md) · [简体中文](README.zh-CN.md)

BLEngine 正式包产品线的 React Native 低功耗蓝牙（BLE Central）集成包，基于统一的 `ubrn`（`uniffi-bindgen-react-native`）JSI 桥接层同时支持 **iOS** 与 **Android（API 31+）**。

- 面向接入者的 TypeScript API 手册：[`API.zh.md`](API.zh.md) · [English](API.md)
- 最小可运行示例应用：[`examples/react-native-bleng-quickstart`](../../examples/react-native-bleng-quickstart/README.zh-CN.md)
- 正式消费者工作台与 18 场景真机射频宿主：[`tests/consumers/react-native-bleng`](../../tests/consumers/react-native-bleng/README.zh-CN.md)

## 整体架构

```mermaid
flowchart TD
    subgraph JS["Hermes JS 运行时"]
        FAC["BlengCentral 门面"]
        AWT["BlengOperation & run()"]
        GEN["ubrn JSI 宿主对象"]
    end

    subgraph Bridge["极薄平台挂载与保留层"]
        IOS["NativeBlengBridge.mm"]
        AND["NativeBlengBridgeModule"]
    end

    subgraph Image["单一预编译 Rust 原生镜像"]
        XCF["BlengFfiNative.xcframework"]
        AAR["dev.blengine:bleng AAR"]
        RET["多槽位保留注册表"]
    end

    AWT --> FAC
    FAC --> GEN
    GEN --> IOS
    GEN --> AND
    IOS --> XCF
    AND --> AAR
    IOS -->|"hold / retire"| RET
    AND -->|"hold / retire"| RET
```

`@blengine/react-native` 与 `flutter_bleng` 共享完全相同的纯 Rust 核心与两组件跨语言 FFI 原生镜像（`crates/bleng-ffi`：`bleng_core` + `bleng_ffi`），无任何手写 C++ 蓝牙状态机，也无 JSON 桥接序列化开销：

- **JSI 原生宿主对象直连（`src/generated/` 与 `cpp/generated/`）**：由仓库锁定的 [`VIDLG/uniffi-bindgen-react-native`](../../tools/ubrn/README.zh-CN.md) 生成，在首次调用 `initialize()` 时按需挂载进当前 Hermes 运行时。任何原始 UniFFI 指针、数值型 `ConnectionId` 或内部命令 ID 均不会暴露给 JS。
- **极薄原生挂载与引擎销毁回收层**：
  - **iOS（`ios/NativeBlengBridge.mm`）**：Objective-C++ TurboModule，负责向 Hermes 注册两个生成模块并将 `hold`/`retire` 直接转发给镜像 C 接口（`bleng_central_retain` / `bleng_central_retire`）；其析构函数在 RN 宿主销毁时自动触发当前会话退役。
  - **Android（`android/.../NativeBlengBridgeModule.kt` + `cpp/bleng_bridge.cpp`）**：标准单层 Android Library 模块（支持 RN CLI 直接 Autolinking），加载 `libbleng_ffi.so`、单进程一次性调用 `BlengSeam.initialize(applicationContext)`、通过 `CallInvokerHolder` 安装 JSI 对象，并在 `invalidate()` 时执行会话退役。
- **SwiftPM（React Native >= 0.89）**：以 `Package.swift` + `swiftpmConfig`（基于 `BlengFfiNative` 二进制目标的 SwiftPM 自动链接）作为唯一 iOS 集成路径；CocoaPods 交付已退役（`BlengReactNative.podspec` 仅保留 14 行用于 `@react-native-community/cli-config-apple` 21.x 自动链接发现占位，待上游 CLI 直接识别 `Package.swift` 后移除）。
- **多端 API 与错误码机械对齐**：由 `tools/abi/parity.py`（`pixi run just binding::api-parity`）机械校验本包与 `@blengine/tauri`、`flutter_bleng` 的公开能力集合及 `BlengFailureInfo`（`domain`、`code`、`message`）错误码投影一致。

## 各平台原生交付物与本地准备

| 平台 | 消费的预编译原生产物 | 本地构建与准备命令 |
|---|---|---|
| **Android** (minSdk 31) | 本地 Maven `dev.blengine:bleng:0.8.0` AAR（`.work/staged/android-bleng-maven`） | `pixi run just ffi::android-bleng-build` |
| **iOS**（SwiftPM） | `BlengFfiNative.xcframework` 二进制目标（`.work/staged/apple-bleng`） | `pixi run just ffi::apple-bleng-package && pixi run python -m tools.react_native.stage_apple` |

Apple 端将纯 Rust CoreBluetooth 后端 `backends/apple`（`objc2`）直接静态编译进 `libbleng_ffi.a`，由 `Central.nativeApple` 进程内装配；Android 端将 `backends/android` 与 `BlengSeam.java` 统一打包在单一 `dev.blengine:bleng` AAR 中，由 `Central.nativeAndroid` 装配。

## Owner 生命周期与引擎重载隔离

```mermaid
sequenceDiagram
    participant E1 as 旧 JS 运行时 (Engine 1)
    participant Reg as 多槽位保留注册表
    participant E2 as 重载后 JS 运行时 (Engine 2)

    E1->>Reg: initialize() -> hold(owner_id = 1) -> token_1
    Note over E1,E2: RN 完整重载 / ReactHost.reload()
    E1->>Reg: invalidate() / 析构 -> retire(token_1)
    Reg->>Reg: 10 秒预算内排空并关闭 Central 1
    E2->>Reg: initialize() -> hold(owner_id = 2) -> token_2
    E1-->>Reg: 迟到的重复销毁回调(token_1)
    Reg-->>E1: 安全忽略 (token_1 已退役，绝不误关 owner 2)
```

- **Fast Refresh 与完整 JS 重载区分**：`BlengProvider` 与 `getBlengCentral()` 在同一 JS 运行时内维持单例，因此 React Fast Refresh 期间已建立的蓝牙连接与通知订阅保持不断；挂载或卸载 `BlengProvider` 绝不会隐式启动或关闭蓝牙，显式释放统一调用 `closeBlengCentral()` 或 `central.close()`。完整 JS 重载会创建新运行时并由原生层自动退役旧 Owner。
- **Token 隔离的多槽位保留表**：进程级 Rust 保留注册表按单调递增 `owner_id` 追踪每个存活 `Central`。引擎销毁触发 `retire(token_1)` 时在 10 秒预算内精确排空旧实例；旧引擎迟到的重复销毁回调无法误关新引擎创建的 `owner_id = 2`。
- **时间点初始化快照与诚实关闭语义**：
  - `central.initialize()` 直接返回初始 `BlengAdapterSnapshot`（失败抛出 `BlengOperationError`）。`snapshot` 仅反映初始化瞬间的 `state`、相互独立的 `scanAuthorization` / `connectionAuthorization` 与可选 `name`；后续蓝牙开关或权限变化统一通过 `central.beginAdapterObservation()` 拉取。
  - `central.close()` 返回 `Promise<void>`，清理失败时以 `BlengOperationError` 拒绝，同时可通过 `central.isClosed` 区分逻辑关闭是否已完成，避免繁忙拒绝或清理超时伪装成原生资源归零。

## 核心能力与观察流模型摘要

完整类型签名、代码示例与常见任务范式请查阅 [`API.zh.md`](API.zh.md)，核心契约如下：

| 能力面 | 契约保证 |
|---|---|
| **两阶段操作（`begin*` → `BlengOperation<T>`）** | `begin*` 同步校验参数并分配命令预约（被拒抛出 `BlengOperationError`）；`.wait(timeoutMs?)` 单次消费终态结果 `T`；`.cancel()` 返回独立 `BlengCancelOutcome` 取消回执，绝不隐式回滚原生状态。 |
| **轻量 `AbortSignal` 辅助（`run`）** | `run(op, { timeoutMs?, signal? })` 仅将 `AbortSignal` 绑定到 `op.cancel()` 并等待 `op.wait(timeoutMs)`，**不新增任何第二套执行模型**；丢弃 Promise 不会取消底层在途蓝牙操作。 |
| **有界扫描游标（`BlengScan`）** | 基于 `nextEvent(timeoutMs)` 单挂起拉取，底层维护 64 条 / 256 KiB 有界队列；消费过慢触发溢出时以 `reason: 'overflowed'` 显式终结该流，不隐式停扫或关闭会话。 |
| **能力句柄树（无裸 ID 暴露）** | `BlengPeripheral` → `BlengConnection` → `BlengGattSession` → `BlengGattService` → `BlengGattCharacteristic` / `BlengGattDescriptor` 在 Rust 内绑定精确的会话与拓扑代次；重新执行 `beginDiscoverGatt()` 后，旧拓扑句柄会被准入层以 `bleng.not_ready.gatt_not_ready` 安全拒绝。 |
| **有界通知订阅流（`BlengSubscription`）** | 提交启用请求前挂载观察通道。`waitUntilEnabled` 返回实际协商的 `BlengNotificationMode \| undefined`。原生队列最多容纳 512 条或 128 KiB，`nextEvent` 每次从原生层最多拉取 64 项。 |

## 绑定重生成与离线门禁命令

生成好的 `ubrn` 绑定（`src/generated/`、`cpp/generated/` 与 `SHA256SUMS`）已随仓库检入并由 CI 逐字节校验，下游接入者无需安装 Rust 或 `ubrn`。

```sh
# 维护者绑定生成器构建、重生成与零漂移校验：
pixi run just react-native::ubrn-build-port            # 首次拉取并构建锁定的 VIDLG/ubrn 工具
pixi run just react-native::ubrn-generate              # 经评审的 ABI 变更后重生成 TS 与 C++ JSI 胶水
pixi run just react-native::ubrn-generated-check       # 校验检入的生成文件与最新元数据零漂移

# 离线类型、示例、文档站点、R8 混淆与模拟器编译门禁：
pixi run just react-native::formal-host-check          # TS 类型检查 + RN Android Autolinking 校验
pixi run just react-native::formal-host-test           # Jest 组件与状态机测试套件
pixi run just react-native::quickstart-typecheck       # 针对包源码对 quickstart 示例执行类型检查
pixi run just react-native::quickstart-compile         # 校验 quickstart 的 Babel + React Compiler 编译变换
pixi run just react-native::api-site-check             # 零警告校验 TypeDoc 公开 API 文档图
pixi run just react-native::formal-host-android-minify # 构建 R8 混淆 Release APK 并审计 33/33 个 BlengSeam JNI 方法
pixi run just react-native::formal-host-ios-build      # 准备 BlengFfi + 校验 Package.swift + iOS 模拟器构建
```

物理 Android 手机与签名 iPhone 上的 18 场景真机射频序列（`just rf::sequence rn {android,ios}`）请参见 [`tests/consumers/react-native-bleng/README.zh-CN.md`](../../tests/consumers/react-native-bleng/README.zh-CN.md) 与 [`docs/testing/mobile-scene-lanes.zh-CN.md`](../../docs/testing/mobile-scene-lanes.zh-CN.md)。
