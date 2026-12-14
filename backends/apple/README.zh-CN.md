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
2. **单连接串行化与孤儿栅栏（Orphan Fence）**：每条连接拥有独立的 `OperationLane` 与默认 30 秒 `WatchdogSlot`。当发生 `didModifyServices:` 服务刷新时，正在系统底层飞行中的读写会被标记为带栅栏的孤儿操作，其迟到回调会被吸收。发现失效后，后端以 `InvalidState` 拒绝包括 RSSI 在内的新 I/O，直到吸收迟到的发现回调或看门狗退役链路。孤儿发现或 I/O 超时会退役整条链路。取消待连接请求后，同一外设的重连先等待旧终态，等待超时（最多 2 秒）则重连以 `Timeout` 失败。取消等待或断开超时后，外设标识会被隔离，直到收到 `didFailToConnect`、`didDisconnect` 或本代管理器退出。活跃连接与隔离标识共用有界容量，满时拒绝新连接，不驱逐仍在等待回调的标识。
3. **能力边界诚实汇报**：完整支持广播扫描与过滤、连接/断开、全量 GATT 发现、特征读写（含无响应写流控）、通知/指示订阅、描述符读写（直接写 `0x2902` 按 CoreBluetooth 规范显式拒绝）、RSSI、MTU 查询、已连接设备清点、按平台 UUID 认领（`adopt_platform`）及 iOS 状态恢复；Apple 系统不开放的开关蓝牙电源、主动请求 MTU、连接优先级、手动配对（Bonding）、GATT 缓存强制刷新与伴随设备关联均如实返回类型化 `NotSupported`。

同一特征有排队或执行中的读取时不能启用订阅。订阅启用中、已启用或停用中时读取该特征、重复启用、停用与当前订阅不匹配的目标，均同步返回 `InvalidState` 且不产生事件。写入仍可用。CoreBluetooth 的读取和通知共用回调。成功停用后，后端丢弃无订阅归属的值，并在此连接内拒绝读取同一原生对象，包括重新发现时复用的对象。UUID 相同的新对象在确认已停止通知后可以读取。原对象仍可重新订阅。如果重新发现仍返回受保护对象，需要读取时请显式重连并重新发现。每条连接最多跟踪 1,024 个存活的通知来源，弱引用不会延长对象生命周期。容量耗尽时，新增来源返回 `ResourceExhausted`，不影响已有来源或其他连接。

RSSI 可以排在正在进行的发现之后。发现仍独占原生槽位和看门狗。发现失效后若旧回调尚未排空，新请求须等到回调到达或该链路退休。

重新发现 GATT 前必须先停用所有订阅。取消排队中的停用操作不会解除订阅。重发现失败时保留原会话及属性句柄，除非 CoreBluetooth 已明确通知服务失效。

适配器不可用时结束扫描和连接。状态降到 `PoweredOff` 以下时，缓存的外设对象及其 ID 失效。所有退役连接（包括空闲连接）的外设标识都会被隔离。对于同一代管理器，只有 `didDisconnect` 或 `didFailToConnect` 能解除隔离，等待或重新检索均无效。

每条连接正在执行和排队的 I/O 合计最多 1,024 项，包括订阅状态变更。达到上限时，后端在接收前以 `ResourceExhausted` 同步拒绝新 I/O，不产生事件。取消排队中的操作会立即释放名额。

可用的适配器进入 `PoweredOff` 或 `Resetting` 后，若恢复到已授权的 `PoweredOn` 时仍缺少连接终态，后端会在同一 owner 内尝试一次原生管理器换代。串行队列会再次检查迟到终态、活跃操作、iOS 恢复的外设和扫描，条件不满足时跳过换代。释放旧管理器前会使缓存的外设 ID 失效。如果系统仍持有旧管理器，后端会重新绑定它并保留隔离，避免重复注册同一个恢复标识。新管理器使用独立委托，旧回调不能修改新一代状态。

切换期间新操作返回 `BackendUnavailable`。若新管理器未能在看门狗期限内报告首次状态，后端上报一次 `Timeout`，仍需实际状态回调才能恢复接纳。恢复可用后，应用需要重新检索或扫描，显式连接、发现 GATT 并订阅。后端不会重放操作。若旧管理器仍缺少终态，使用有效句柄连接该外设会返回 `InvalidState`，其他外设仍可使用。必要时销毁旧 owner 并重新创建，禁止跨 owner 复用句柄。

macOS 恢复测试保持蓝牙开启，注入链路丢失，验证真实管理器换代、重新扫描、GATT 读取和旧管理器仍被持有时的回退。需预先授予蓝牙权限并让 DK-A 广播，在进程租约下串行运行。

```sh
pixi run cargo test -p bleng-backend-apple --lib recovery_rf_tests -- --ignored --test-threads=1
```

## 本机蓝牙控制器与硬件外设集成测试

以下 `#[ignore]` 测试直接驱动 Mac 真实蓝牙控制器（以及 nRF52840 测试外设），需人工显式运行，不包含在离线 `just verify` 中：

```sh
pixi run cargo test -p bleng-backend-apple --test rf_scan -- --ignored --nocapture
pixi run cargo test -p bleng-backend-apple --test rf_gatt -- --ignored --nocapture
pixi run just peripheral::apple-watchdog
```

GATT 测试需要已广播的夹具。`peripheral::apple-watchdog` 自行取得 DK-A 的新租约和现场证明。运行前请确保 DK-A 空闲，测试程序已获蓝牙权限。场景在发现 GATT 后才挂起读取，核实固件 `HELD`、生产默认 30 秒看门狗、连接退役和资源清理。证据保存在 `.work/desktop-radio/watchdog-<uuid>/`。CoreBluetooth 可能在接近 30 秒时先结束连接，收到 `Connection` 终态的测试按失败记录。`pixi run just peripheral::apple-watchdog control` 单独使用 5 秒看门狗验证后端主动退役路径。两条测试都要求在销毁后端前确认原生连接结束、同一张故障票据退役。
