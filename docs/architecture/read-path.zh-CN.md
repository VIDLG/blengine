# 跟踪一次 GATT 读取

[English](read-path.md) · [维护者手册](README.zh-CN.md) · [下一篇 · 修改与排障](maintenance.zh-CN.md)

## 先跑一个不用蓝牙设备的例子

在仓库根目录、已准备好的 Pixi 环境中执行。打开[测试源码](../../crates/bleng/src/runtime/tests/characteristic_io.rs)，搜索同名函数。预期恰好执行一个测试。

```sh
pixi run cargo test --locked -p bleng --lib read_timeout_retains_slot_until_late_domain_and_terminal
```

这个测试让两个请求读取**同一连接、同一会话、同一特征**。先遮住最后一行断言，判断第二次读取应该得到哪个值。

| 次序 | 输入 | 引擎应保留的事实 |
|---|---|---|
| 1 | 命令 1 连接，命令 2 发现服务 | 已提交的数据库包含特征 30 |
| 2 | 命令 3 读特征 30，调用方等待 20 ms 后超时 | 调用方结束这次等待，命令 3 的记录仍在 |
| 3 | 命令 4 再读特征 30 | 两个命令的目标相同，结果属于不同的请求 |
| 4 | 注入命令 3 的 `[0, 255]`，再注入成功终态 | 这些证据只结算命令 3 |
| 5 | 注入命令 4 的 `[128]`，再注入成功终态 | 第二次读取只得到 `[128]` |

`ScenarioBackend` 让测试控制事件到达顺序。这里验证的是 L2 的关联逻辑。要验证某个操作何时真正交给操作系统，还要看 L1 的队列和原生回调。

## 四个调用入口在哪里汇合

| 从哪里开始 | 跟到哪里 |
|---|---|
| [RN `beginRead`](../../integrations/react-native-bleng/src/facade/gatt.ts) 或 [Flutter `beginRead`](../../integrations/flutter-bleng/lib/src/facade/gatt.dart) | 生成绑定进入 [`CentralGattSession::begin_read_characteristic`](../../crates/bleng-ffi/src/views/gatt.rs)。会话对象已经携带连接和 GATT 会话身份 |
| [Tauri `beginReadCharacteristic`](../../integrations/tauri-plugin-bleng/guest-js/index.ts) | [Rust 命令](../../integrations/tauri-plugin-bleng/src/commands/gatt.rs)解析字符串 ID，通过[提交表](../../integrations/tauri-plugin-bleng/src/host/submissions.rs)向 WebView 返回操作编号 |
| [桌面服务 GATT 请求](../../crates/bleng-server/src/serve/gatt.rs) | 服务核对客户端可用的资源，通过自己的等待与取消路径调用引擎 |

在 [`Bleng::begin_read_characteristic`](../../crates/bleng/src/facade/mod.rs) 设第一个断点。到了这里，调用都带有 `connection`、`session` 和 `characteristic`。如果只有一个框架没走到这里，先检查该框架的输入转换、权限和句柄生命周期。

## 一条请求的五个检查点

```mermaid
sequenceDiagram
    participant C as 调用方
    participant A as RuntimeOwner 与 Actor
    participant G as BackendGate
    participant B as 平台后端
    C->>A: begin_read_characteristic
    A-->>C: ReadOperation
    A->>A: 验证身份，登记等待者和命令记录
    A->>G: dispatch
    G->>B: ReadCharacteristicCommand
    B-->>G: 接纳结果
    G-->>A: DispatchResolved
    B-->>A: CharacteristicRead 经 ingress
    B-->>A: CommandCompleted 经 ingress
    A-->>C: wait 领取字节
```

图中画的是一种常见顺序。调用方可以提前开始等待。后端也可能在 `dispatch` 返回前就发出事件。

1. **提交。** [`RuntimeOwner::submit_operation`](../../crates/bleng/src/runtime/owner.rs) 检查生命周期，分配 `CommandId`，创建结果通道，把 `BeginItem` 交给有界队列。队列满可立即拒绝。拿到操作句柄后，actor 仍可能拒绝该操作。
2. **准入。** [`BeginRead::handle_begin`](../../crates/bleng/src/runtime/messages/io.rs) 调用 [`BlengActor::admit_validated_io`](../../crates/bleng/src/runtime/actor.rs)。检查初始化、连接、已提交的拓扑、可读属性和预算。`launch_dispatch` 在派发前处理取消竞争，登记 reservation，再用 `spawn_blocking` 调同步 [gate](../../crates/bleng-core/src/gate.rs)。reservation 记录这条命令仍在等哪些事实。waiter 保存把结果交给调用方的通道。两者寿命可以不同。
3. **原生队列。** 两个平台都通过 [`OperationLane::try_push_back`](../../crates/bleng-backend-kit/src/lane.rs) 限制每条连接的活跃与排队操作总数。Apple 从 [`read_characteristic`](../../backends/apple/src/backend.rs) 到 [`drive_io`](../../backends/apple/src/gatt.rs)，经 [Delegate](../../backends/apple/src/delegate.rs) 回到 `handle_characteristic_value`。Android 从 [`read_characteristic`](../../backends/android/src/backend.rs) 到 [`drive_io_loop`](../../backends/android/src/jni_bridge.rs)，经 `nativeCharacteristicRead` 回到 [`on_characteristic_read`](../../backends/android/src/io.rs)。看这里时，问原生对象和正在执行的操作是否匹配。
4. **回调与派发结果汇合。** [`Shared::act`](../../crates/bleng-backend-kit/src/shared.rs) 在锁内收集事件，释放状态锁后再交付。[弱引用入口](../../crates/bleng-core/src/ingress.rs) 将事件交给 [`BackendPort::on_event`](../../crates/bleng/src/runtime/backend_port.rs)。actor 的 `handle_ingress_event` 和 `handle_dispatch_result` 分别处理两条路径。派发尚未确认时，相关证据需要暂存。若后端同步拒绝却又产生了归属于该命令的证据，检查 [`CommandProgress::resolve_rejected_dispatch`](../../crates/bleng/src/runtime/reservations/command_progress.rs) 的故障分支。
5. **结算。** 在 [`IoSlot::matches_domain`、`record_event`、`waiter_result`](../../crates/bleng/src/runtime/reservations/io.rs) 核对命令、连接、会话和特征四个 ID。读取成功需要匹配的 `CharacteristicRead` 和成功的 `CommandCompleted`。失败终态可以直接结束等待。`settle_waiter_if_ready` 交付结果，`BeginRead::decode_success` 再核对目标并取出字节。只有终态证据的操作各有规则，不能把读取条件套到所有命令上。

## 三种常被混淆的结束

| 观察 | 可以得出的结论 | 调用方的下一步 |
|---|---|---|
| `bleng.timeout` | 本次等待的期限已到。[`ResultClaim`](../../crates/bleng/src/runtime/operation.rs) 把尚未消费的票据放回原槽位 | 保留原操作时，可在同一个句柄上再次等待。重新提交写操作可能产生第二次写入 |
| `cancel()` 返回 `requested` | 取消请求已获接纳。若尚未派发，可以阻止原生提交。已提交的动作仍受平台约束 | 读取原操作结果。取消回执本身不保证远端回滚 |
| `bleng.operation.timeout` | 操作已以超时失败，来源可能是平台或看门狗 | 检查连接是否已退役，再决定是否显式建立新连接和新操作 |

同一操作同时只允许一个等待者领取结果。超时与等待者被丢弃的边界见 [`Operation::wait`](../../crates/bleng/src/facade/operations.rs) 和 [`ResultSlot::claim_wait_until`](../../crates/bleng/src/runtime/operation.rs)。操作结果已经消费后，FFI 可报告 `bleng.operation_result_consumed`，Tauri 已删除的编号返回 `unknown_operation`。两种表现记录在[共享契约](../../testkits/facade-contract.json)的 `afterTerminal` 中。

## 如果读取旁边还有通知

同一连接和会话内，某个特征实例上待完成的读与订阅的启用、禁用双向互斥。写入与普通描述符操作可以按任一顺序排队，CCCD 写入仍由订阅流程独占。[L2 预留逻辑](../../crates/bleng/src/runtime/reservations/connection.rs)和 [L1 准入逻辑](../../crates/bleng-backend-kit/src/notifications.rs)根据各自掌握的事实使用同一张[冲突矩阵](../../crates/bleng-core/src/contract/capabilities.rs)。L2 报告操作忙。直接派发冲突命令时，L1 在接纳前返回 `InvalidState`，不产生事件。

- **Apple** 通过同一个 CoreBluetooth 回调交付两类值。即使禁用成功，迟到的通知仍可能与读取响应无法区分。[后端](../../backends/apple/src/model.rs)用[原生对象弱引用](../../backends/apple/src/native.rs)保留来源身份，直到对象释放或连接退休。新的会话 ID 可能仍指向同一对象。重新发现后读取仍被拒绝时，请显式重连并重新发现。原对象仍可重新订阅。不能把下一次更新当作读取证据。
- **Android** API 33+ 的两种回调各自携带字节快照。订阅生效后可以主动读取，期间到达的通知仍留给通知流的消费者。Android 31–32 从可变特征对象取值，因此保留互斥。若会话失效与 JNI 提交并发，提交方从 JNI 返回后完成[延迟注销](../../backends/android/src/io.rs)。[该连接](../../backends/android/src/link.rs)的清理全部完成后，才能推进后续原生 I/O，包括重新启用通知。其他连接可独立推进。

## 数据库能用到什么时候？

`Bleng::begin_discover_gatt_lane` 同时创建操作与失效信号。[发现预留](../../crates/bleng/src/runtime/reservations/gatt.rs)将负责发出失效信号的 guard 随数据库一起提交。原生失效、成功替换或刷新、断连及关闭都会释放 guard。重新发现失败时，仍有效的旧数据库可以继续使用。晚领取的成功回执可能对应已经失效的会话。

Rust 观察 `validity.invalidated()`，RN 和 Flutter 等待 `session.awaitInvalidated()`，Tauri 等待 `awaitGattInvalidated(connection, session)`，Daemon 推送 `gattInvalidated`。观察超时可重试。丢弃旧句柄后，在仍存活的连接上显式重新发现。只安装当前 owner、连接和会话的结果。客户端在传输中断期间可能错过事件，重附时应丢弃无法确认的缓存拓扑。

在计入扫描观察通道的待处理预算前，`BlengActor` 先根据广告的 session 找到原启动命令，避免旧广告挤占新通道。启动与停止控制事件仍会到达已 detach 的观察者。

排查其他句柄的通知时，按订阅 ID 和 GATT 会话跟踪 [`ObservationRouter::publish_routed`](../../crates/bleng/src/lanes/mod.rs) 和[通知路由](../../crates/bleng/src/lanes/notification.rs)。`GattInvalidated` 之后旧会话的值不得进入新订阅。

再运行两条测试。第一条在[门面测试](../../crates/bleng/src/tests/facade_tests.rs)里分离 `wait` 和 `cancel`。第二条在[多设备测试](../../crates/bleng/src/runtime/tests/multi_device.rs)里让两台设备复用特征编号，检查路由隔离。

```sh
pixi run cargo test --locked -p bleng --lib public_read_operation_wait_and_cancel_are_independent
pixi run cargo test --locked -p bleng --lib one_gate_two_peripherals_keep_gatt_operations_and_notification_routes_independent
```

读完后试着回答一个问题。如果命令 4 收到命令 3 的值，应该先追查哪里？先看 L1 把哪个 `CommandId` 写入事件。如果这里已经错了，检查原生回调关联。如果事件带的是 3，沿 L2 的 `matches_domain` 和 waiter 路由继续查。如果引擎交付正确，最后查看 L3 的操作编号或句柄映射。
