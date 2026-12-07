# `bleng-backend-android` — 纯 Rust Android 蓝牙后端

[English](README.md) · [简体中文](README.zh-CN.md)

`backends/android` 是 BLEngine 在 Android 平台（**minSdk 31 / Android 12+**）上唯一的 `bleng_core::BleBackend` 实现。由于 Android 仅通过 Java Framework 类（`BluetoothManager`、`BluetoothLeScanner`、`BluetoothGatt` 等）开放 BLE 能力，本 crate 采用**极薄静态 Java 接缝（`BlengSeam.java`）+ 全量纯 Rust 蓝牙状态机**架构，供 React Native、Flutter（均消费 `dev.blengine:bleng` AAR）与 Tauri Android 插件共同复用。

## 模块与职责映射

| 路径 | 核心职责 |
|---|---|
| `src/backend.rs` | `BleBackend` 派发入口、单进程控制器租约（`ProcessLease`）、资源计数对账与锁外 JNI 动作编排 |
| `src/link.rs` | 单连接生命周期（`Connecting` / `Connected` / `Disconnecting`）、GATT 拓扑提交、`onServiceChanged` 失效与连接回调 |
| `src/topology.rs` | 已发现的 GATT 服务/特征/描述符寻址树 |
| `src/io.rs` | 单连接串行队列 `OperationLane`、锁外 `NativeAction` / `IoDispatch` 规划、ATT 状态回调与排队取消 |
| `src/scan.rs` | 扫描启动/停止状态同步、`onScanFailed` 错误上报，以及 **30 秒内最多 5 次启动**的主动限流保护（避免触发 Android 系统静默吞广播惩罚） |
| `src/bond.rs` | 配对请求追踪与 `ACTION_BOND_STATE_CHANGED` 广播终结分类 |
| `src/companion.rs` | 系统 CompanionDeviceManager 设备在场事件向共享身份索引的投递 |
| `src/jni_bridge.rs` | JVM / `Context` 注册表、锁外 JNI 执行循环、配对广播接收器生命周期对账与全部 `extern "system"` 入口的 panic 隔离保护 |
| `src/mapper.rs` | 纯值字节解码及 ATT 与 HCI/GATT 状态码精细分类（支持在 macOS 宿主机上无 JVM 直接跑单元测试） |
| `java/.../BlengSeam.java` | 线程安全的纯机械 Java 静态方法接缝（覆盖 API 33+ 新重载签名与特征查找缓存，R8 混淆下由 `consumer-rules.pro` 保护全部 28 个静态入口） |
| `java/.../CompanionDeviceService.java` | 系统级伴随设备在场通知服务（兼容 API 31–32、API 33+ `AssociationInfo` 与 API 36 在场事件） |

## 锁纪律与防 Binder 死锁设计

```mermaid
sequenceDiagram
    participant Caller as 命令线程 / Binder 回调线程
    participant Lock as Shared 状态互斥锁
    participant Sink as 引擎事件回流 (Ingress)
    participant JNI as BlengSeam.java (静态 JNI)

    Caller->>Lock: 加锁 + 纯 Rust 状态机跃迁
    Lock-->>Caller: 释放锁并返回 BleEvents + NativeActions
    Note over Lock,JNI: 持锁期间零 JNI 调用，彻底根除 Binder 重入死锁
    Caller->>Sink: 在锁外投递 BleEvents
    Caller->>JNI: 在锁外执行 NativeActions
```

命令与 Java 回调共享同一把 `Shared<State>` 互斥锁，但**持锁期间绝不发起任何 JNI 调用**：状态机在锁内仅计算状态跃迁并生成待发出的 `Vec<BleEvent>` 与 `Vec<NativeAction>`，释放状态锁后再推送事件并调用 JNI。这一设计彻底消除了 Android Binder 同步回调重入导致的死锁风险，同时让整套 Rust 状态机无需启动 Android 模拟器即可在开发机上完成白盒单元测试。

## 宿主初始化协议

1. 进程启动阶段调用一次 `BlengSeam.initialize(applicationContext)`（在 React Native 中由 `NativeBlengBridgeModule` 完成，在 Flutter 中由 `BlengFlutterPlugin` 完成，在 Tauri 中由 `BlengPlugin` 完成，无需 `ndk-context`）。
2. Rust 侧构造 `AndroidBackend::new()`——若未初始化 Context 则立即报错拒绝，若同进程试图创建第二个实例则由 `ProcessLease` 显式拦截。

## 日常检查命令

```sh
pixi run cargo test -p bleng-backend-android
pixi run cargo clippy -p bleng-backend-android --all-targets -- -D warnings
pixi run -e android cargo check -p bleng-backend-android --target aarch64-linux-android
```
