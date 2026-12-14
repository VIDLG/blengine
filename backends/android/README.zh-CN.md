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

扫描结果、失败回调和停止请求均携带进程内唯一的扫描回调 ID。扫描管理器报错时，先尝试注销原回调，再上报错误。服务失效后，若仍在等待原生回调的发现或 I/O 操作触发孤儿看门狗，后端会关闭该 GATT client，重试需要新建连接。

每条连接正在执行和排队的 I/O 合计最多 1,024 项，包括订阅状态变更。达到上限时，后端在接收前以 `ResourceExhausted` 同步拒绝新 I/O，不产生事件。取消排队中的操作会立即释放名额。

同一特征有排队或执行中的读取时，不能变更订阅，反向同样互斥。API 33+ 的读与通知回调各自携带字节快照，订阅稳定后可以主动读取。旧版回调读取可变特征值，保留互斥。这些冲突、重复启用和停用与当前订阅不匹配的目标，均在提交 JNI 前同步返回 `InvalidState` 且不产生事件。订阅切换期间写入可以排队。正在发现 GATT 时可在其后排队 RSSI 和 MTU 协商。发现仍持有原生槽位和看门狗，旧原生回调未排空时仍禁止新入队。

重新发现 GATT 前必须先停用所有订阅。取消排队中的停用操作不会解除订阅。重发现失败时保留原会话，除非平台已通知失效。允许重复 UUID，但拒绝特征实例 ID 重复的拓扑，因为此时无法区分回调归属。

适配器仍开启时，观察到 SCAN 权限丢失仅结束扫描，CONNECT 权限丢失则退役连接和待处理的配对请求。适配器不可用时两者都清理。恢复授权或重新开机不会自动重启操作。上述处理要求进程存活且实际收到状态快照，不能仅凭系统设置推断。

已建立连接的断开请求若被同步拒绝，命令立即结束。`SecurityException` 映射为 `Permission`，`IllegalStateException` 或客户端缺失映射为 `InvalidState`。已提交的请求仍等待回调或看门狗。清理时即使 `disconnect()` 抛出异常，也会继续尝试 `close()`。内部 `disconnectGatt` 的 JNI 描述符由 `(J)V` 改为 `(J)I`，Java 和 Rust 需一起重新构建。

## 宿主初始化协议

1. 进程启动阶段调用一次 `BlengSeam.initialize(applicationContext)`（在 React Native 中由 `NativeBlengBridgeModule` 完成，在 Flutter 中由 `BlengFlutterPlugin` 完成，在 Tauri 中由 `BlengPlugin` 完成，无需 `ndk-context`）。
2. Rust 侧构造 `AndroidBackend::new()`——若未初始化 Context 则立即报错拒绝，若同进程试图创建第二个实例则由 `ProcessLease` 显式拦截。

## 日常检查命令

```sh
pixi run cargo test -p bleng-backend-android
pixi run cargo clippy -p bleng-backend-android --all-targets -- -D warnings
pixi run -e android cargo check -p bleng-backend-android --target aarch64-linux-android
```

在 macOS 上离线验证断开流程时，将 JDK 加入 PATH，从仓库根目录运行 `python3 backends/android/tests/jni/run.py`，参数为已安装的 SDK 平台 `android.jar` 路径。测试先编译生产 Java 接缝，再加载 Android 框架替身。测试专用 JNI 入口不会进入生产构建。
