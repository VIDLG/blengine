# `bleng-backend-apple` — 纯 Rust CoreBluetooth 后端

[English](README.md) · [简体中文](README.zh-CN.md)

`backends/apple` 是 BLEngine 在所有 Apple 平台（macOS 与 iOS）上**唯一**的 [`bleng_core::BleBackend`](../../crates/bleng-core/README.zh-CN.md) 实现。桌面 CLI/守护进程、Tauri macOS/iOS、React Native iOS 以及 Flutter iOS/macOS 全部共享这一个纯 Rust 后端（基于 `objc2`、`objc2-foundation`、`objc2-core-bluetooth` 与 `dispatch2` 直连系统框架，无任何 Swift 业务后端或二次转发层）。

> 在非 Apple 目标平台上编译时，本 crate 自动退化为空包，不影响跨平台工作区检查。

## 模块划分

| 模块 | 职责说明 |
| --- | --- |
| `native` | Objective-C 强引用句柄与专用串行 Dispatch Queue 封装（受严格互斥锁纪律保护的 `Send`/`Sync` 包装） |
| `lease` | 单进程单 CoreBluetooth 控制器租约（基于 `bleng_backend_kit::lease::ProcessLease`） |
| `mapper` | CoreBluetooth 原生类型到规范契约类型的双向映射（UUID、广播字段、特征属性、错误分类） |
| `model` | 设备身份索引、连接生命周期、单连接 `OperationLane`、`WatchdogSlot` 与 `ScanTracker` 状态 |
| `shared` | `Shared<State>` 锁外事件投递包装、看门狗超时处理与广播过滤匹配 |
| `connection` | 蓝牙适配器状态迁移、连接/断开状态机以及 `didModifyServices:` 服务变更失效处理 |
| `discovery` | 分步式 CoreBluetooth GATT 服务/特征/描述符全量发现状态机 |
| `gatt` | 单连接串行化 GATT 读写驱动、无响应写容量门控（`canSendWriteWithoutResponse`）与排队取消 |
| `delegate` | Objective-C `CBCentralManagerDelegate` 与 `CBPeripheralDelegate` 回调桥（含边界 `catch_unwind` 防崩溃保护） |
| `restore` | iOS 后台蓝牙状态恢复策略：仅当宿主 `Info.plist` 的 `UIBackgroundModes` 声明 `bluetooth-central` 时才请求系统恢复标识符 |
| `backend` | `BleBackend` trait 实现、原生资源计数对账与 `dispose` 关停 |

## 线程、串行 I/O 与看门狗纪律

```mermaid
sequenceDiagram
    participant Caller as 任意调用线程
    participant Lock as Shared 状态互斥锁
    participant CB as CoreBluetooth 串行队列 (objc2)
    participant Timer as WatchdogSlot 定时线程
    participant Sink as 引擎事件回流 (Ingress)

    Caller->>Lock: 加锁 + OperationLane 入队
    Lock->>CB: 发送 ObjC 消息 + 启动 30s 看门狗
    Lock-->>Caller: 释放锁
    CB->>Lock: Delegate 回调 (catch_unwind 保护)
    Lock->>Timer: 立即撤防看门狗 + 收集 BleEvent
    Lock-->>CB: 释放锁
    CB->>Sink: 在锁外安全投递 BleEvent
```

1. **单一互斥锁与锁外投递**：CoreBluetooth 回调运行在私有串行队列，上层命令可来自任意线程，超时看门狗运行在定时器线程——三者共享同一把状态锁。所有对 CoreBluetooth 对象的调用均在持锁期间发出，产生的 `BleEvent` 先在锁内收集、释放锁后再投递给引擎，彻底避免同步重入死锁。任何 Delegate 回调内的意外 panic 都会在跨越 Objective-C C-ABI 前被捕获并转化为结构化 `BackendError`。
2. **单连接串行化与孤儿栅栏（Orphan Fence）**：每条连接拥有独立的 `OperationLane` 与默认 30 秒 `WatchdogSlot`。当发生 `didModifyServices:` 服务刷新时，正在系统底层飞行中的读写会被标记为带栅栏的孤儿操作，其迟到回调会被安全吸收而不会污染下一轮新会话的请求。
3. **能力边界诚实汇报**：完整支持广播扫描与过滤、连接/断开、全量 GATT 发现、特征读写（含无响应写流控）、通知/指示订阅、描述符读写（直接写 `0x2902` 按 CoreBluetooth 规范显式拒绝）、RSSI、MTU 查询、已连接设备清点、按平台 UUID 认领（`adopt_platform`）及 iOS 状态恢复；Apple 系统不开放的开关蓝牙电源、主动请求 MTU、连接优先级、手动配对（Bonding）、GATT 缓存强制刷新与伴随设备关联均如实返回类型化 `NotSupported`。

## 本机蓝牙控制器与硬件外设集成测试

以下 `#[ignore]` 测试直接驱动 Mac 真实蓝牙控制器（以及 nRF52840 测试外设），需人工显式运行，不包含在离线 `just verify` 中：

```sh
pixi run cargo test -p bleng-backend-apple --test rf_scan -- --ignored --nocapture
pixi run cargo test -p bleng-backend-apple --test rf_gatt -- --ignored --nocapture
pixi run cargo test -p bleng-backend-apple --test rf_timeout -- --ignored --nocapture
```
