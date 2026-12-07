# `@blengine/tauri-bleng` — API

[English](API.md) · [简体中文](API.zh.md)

面向 Tauri webview 的类型化 BLE Central。每个操作都由同一个 Rust 引擎拥有；本包是插件的
JavaScript 门面，每个命令都落在 `bleng::Bleng` 上——与桌面示例（`bleng-desktop`，CLI 及其
`serve` 模式）使用的同一个统一引擎。

> 这是 [`API.md`](API.md) 的中文镜像。两份文件由 `tools/tests/tauri/test_api_docs.py`
> 钉住：[`commands.txt`](commands.txt) 里的每个命令都必须出现在两份副本里，章节结构也必须一致，
> 所以任何一份都无法静默腐坏。

**TL;DR** — 与 `@blengine/react-native-bleng` 相同的三种形状：**capability**（`begin*()` →
`{ wait, cancel }`）、**cursor（游标，lane）**（用 `nextEvent` 拉取）、**保留型拉取**（带版本的
adapter 快照，以及链路的保留终点）。只有一处不同：webview 无法跨 `invoke` 持有 Rust handle，
所以 capability 以 `{ operation }` 传递，本包的 guest 包装把它们还原成 `{ wait, cancel }`。

## 目录

- [快速开始](#快速开始)
- [模型：三种形状，一个契约](#模型三种形状一个契约)
- [命令参考](#命令参考)
- [常见任务](#常见任务)
- [扫描](#扫描)
- [连接](#连接)
- [通知](#通知)
- [GATT、MTU 与配对](#gattmtu-与配对)
- [设备清单、伴侣与适配器](#设备清单伴侣与适配器)
- [失败、边界与生命周期](#失败边界与生命周期)

## 快速开始

六步，无隐藏状态。与 React Native 包同一流程、同一动词、同一词序。

```ts
import * as bleng from "@blengine/tauri-bleng";

// 1. owner 已存在，adapter 快照已知。关闭或被拒的电台同样会 resolve：读快照，不要假设。
const start = await bleng.initialize();

// 2. 观察 adapter。链路终点按链路单独读取（见“连接”）。
const stopAdapter = await bleng.watchAdapter((adapter) => console.log(adapter.state));

// 3. 扫描。`beginScan` 只是提交；`waitUntilStarted` 是回执，并交回 cursor。
const scan = await bleng.beginScan({ millis: 5_000, filters: { name_prefix: "BleHub" } });
await scan.waitUntilStarted(5_000);
let found;
for (;;) {
  const event = await scan.nextEvent(10_000);   // 一个事件；安静的电台是 `bleng.timeout`
  if (event.kind === "advertisement") { found = event; break; }
  if (event.kind === "ended") throw new Error("扫描结束却什么都没发现");
}

// 4. 连接。提交很便宜；`wait` 才是答案。
const connect = await bleng.beginConnect(found.peripheral);
const { connection } = await connect.wait(10_000);

// 5. 发现并读取。每次发现都是一份新拓扑。
const discovery = await bleng.beginDiscoverGatt(connection);
const gatt = await discovery.wait(10_000);
const where = {
  connection,
  session: gatt.session,
  characteristic: gatt.services[0].characteristics[0].id,
};
const read = await bleng.beginReadCharacteristic(where);
const value = await read.wait(5_000);            // Uint8Array（已在边界从 IPC base64 解码）

// 6. 订阅并拉取值；`beginDisable` 是终止。
const subscription = await bleng.beginSubscription(where, "platform_default");
await subscription.waitUntilEnabled(5_000);
for (;;) {
  const item = await subscription.nextEvent(10_000);
  if (item.kind === "value") console.log(item.value);   // Uint8Array
  if (item.kind === "ended") break;
}
const disable = await subscription.beginDisable();
await disable.wait(5_000);
```

## 模型：三种形状，一个契约

```mermaid
flowchart LR
    Init["initialize()"] --> Scan["beginScan -> nextEvent"]
    Scan -->|"peripheral id"| Conn["beginConnect + wait"]
    Init -->|"adopt*"| Conn
    Conn -->|"connection id"| Gatt["beginDiscoverGatt + wait"]
    Conn -->|"connectionEnd"| End["保留型断链终态"]
    Gatt -->|"where 寻址"| IO["beginRead* / beginWrite*"]
    Gatt -->|"where 寻址"| Sub["beginSubscription -> nextEvent"]
```

| 形状 | 例子 | 如何等待 |
|---|---|---|
| **capability** | `beginConnect`、`beginReadCharacteristic`、`beginBond` | `wait(ms)` 一次，`cancel()` 任意时刻 |
| **cursor（游标 / lane）** | `beginScan`、`beginSubscription`、`adapterNext`、`connectionEnd` | `nextEvent(ms)` / 拉取本身，同一时刻只允许一个 |
| **保留型** | `connectionEnd`、`bondNext` | 可重复读取；事实不会消失 |

每个 `begin*()` 都是**提交**，resolve 为 `{ operation }`（或带有同一 `operation` 的 lane）。它
从不等待，也从不表示 BLE 操作成功：

```ts
const submission = await bleng.beginReadCharacteristic(where);
const value = await submission.wait(5_000);   // 终止
// submission.cancel() 在终止之前仍然可用
```

为什么是 id 而不是对象：一个 Tauri 命令就是一次 `invoke`，所以插件保存提交，交给窗口一个
按窗口编号的 id；guest 包装（`Capability<T>`）把它还原成 `{ wait, cancel }`，因此应用代码读起来
与 React Native 完全一致。这个编号在 webview 重载后失去意义，正如 RN 的 native handle 在 JS
运行时重启后一样。

**取消是请求，不是回滚。** `cancel()` resolve 为 `outcome`；只有 `"requested"` 表示控制器接受了
请求，操作自己的终止仍会到来，对端也可能仍然完成了写入或配对。

## 命令参考

本插件暴露的全部命令，即 `commands.txt` 声明的内容。表里的名字同时也是权限：`commands.txt`
里没有的命令在 invoke 时失败，而不是静默存在。

**会话与适配器**

- `initialize`、`status`、`shutdown` —— 最后一个在 JS 包装里叫 `close()`（`shutdown` 属于高权限命令，需显式授予 `bleng:allow-shutdown` 或 `bleng:admin`，不包含在 `bleng:default` 中）
- `adapter_next` —— adapter 快照及其版本（`watchAdapter` 是它的 JS 糖）
- `check_permissions`、`request_permissions` —— BLE 栈需要的系统运行时权限，一个词
  （`authorized` / `denied` / `notDetermined`）；与 `initialize` 的 `scanAuthorization` 是
  同一个 enum，`request_permissions` 会弹出 Android 的对话框

**扫描**

- `begin_scan` → `wait_scan_started`（确认的会话与 cursor）→ `scan_next` / `scan_next_batch`
- `begin_scan_stop` —— 停止当前扫描；lane 的 `ended` 仍然是一次拉取
- `detach_scan` —— 仅分离本地扫描观察 lane，不停止原生扫描

**连接**

- `begin_connect`、`begin_auto_connect` → `wait_connect`
- `connection_end` —— 单条链路的保留终点
- `begin_disconnect`

**GATT**

- `begin_discover_gatt`
- `begin_read_characteristic`、`begin_write_characteristic`
- `begin_read_descriptor`、`begin_write_descriptor`
- `begin_read_rssi`、`begin_query_mtu`、`begin_request_mtu`
- `begin_set_connection_priority`、`begin_gatt_cache_refresh`

**配对**

- `begin_bond`、`begin_remove_bond` → `wait_operation`，进度用 `bond_next`

**设备清单与伴侣**

- `begin_device_query`、`adopt_peripheral`、`adopt_platform`
- `begin_companion_presence`、`companion_presence_next`、`detach_companion_presence`

**通知**

- `begin_subscription` → `wait_subscription_enabled`（确认的模式与 cursor）→
  `subscription_next` / `subscription_next_batch`
- `begin_disable_subscription`、`detach_subscription`

**两个通用出口**

- `wait_operation` —— 消费任意普通提交的终止
- `cancel_operation` —— 按 id 请求取消任意提交

`wait_operation` 返回该提交所蕴含的视图：读的 `{ value }`、发现的 `{ session, services }`、
MTU 的 `{ mtu, maximumWriteWithResponse, … }`、配对的 `{ state }`、设备数组、adopted 外设的
`{ peripheral }`，或空回执的 `null`。guest 包装声明了类型，因此调用方永远不读裸 JSON。

`adopt_platform` 是清单类任务里唯一**非本地**的一条：它要问后端平台是否认识某个已保存的
`platform_id`，所以答案通过 `wait_operation` 以 `{ peripheral }` 或类型化的 `not_found` 返回。
`adopt_peripheral` 仍是本地构造，同步返回。

`begin_auto_connect` 是 `begin_connect` 的“peer 何时出现就连”形式：peer 不在范围内时平台会等，
而不是直接失败。名字来自 Android 标志；它不等于持久保活——链路结束就是结束，重试或跨启动持久化
属于应用自己的策略。

## 常见任务

**持续通知。** 同一时刻只保留一个待决拉取；超时是你的预算，不是终点。

```ts
const lane = await bleng.beginSubscription(where, "notification");
const { actualMode } = await lane.waitUntilEnabled(5_000);
for (;;) {
  const item = await lane.nextEvent(10_000);
  if (item.kind === "value") handle(item.value);
  if (item.kind === "ended") break;          // 'requested' | 'connectionClosed' | 'ownerClosed'
}
```

**链路自行断开。** 终点是保留的，所以重载后的窗口仍能读到。`reason` 为 `"requested"`
（本窗口请求）、`"unrequested"`（对端、协议栈或适配器复位）或 `"ownerClosed"`。

```ts
const stop = await bleng.watchEnd(connection, (end) => {
  if (end.reason === "unrequested") reconnect();
});
```

**重连。** 只有扫描到的广告才能直接用新连接寻址；设备清单里的记录必须先 adopt。

```ts
const devices = await (await bleng.beginDeviceQuery("connected", [HEART_RATE])).wait(5_000);
const { peripheral } = await bleng.adoptPeripheral(devices[0].key);
const again = await bleng.beginConnect(peripheral);
```

**观察电台。** `watchAdapter` 只报告变化；UI 用 `initialize()` 播种。

```ts
const start = await bleng.initialize();             // 播种
const stop = await bleng.watchAdapter(render);      // 然后是每次变化
```

## 扫描

```ts
const scan = await bleng.beginScan({ millis: 5_000, filters: { serviceUuids: [HEART_RATE] } });
const started = await scan.waitUntilStarted(5_000);  // { session }
const next = await scan.nextEvent(5_000);            // { kind: "advertisement" } | { kind: "ended" }
```

- 过滤器直达平台的扫描谓词，被电台排除的对端永远不会被投递；不可用的过滤器以
  `invalid_filter` 拒绝，且什么都没提交。
- `isScanning()` 是**本 lane 自己**的知识：只有在该 lane 确认过开始、且尚未观察到终止时为
  `true`。`beginScanStop` 的回执不会清掉它——lane 的 `ended` 事件才会，这与 React Native 的
  `scan.isScanning()` 完全一致。
- 已有一个待决 `nextEvent` 时再拉取，会以 `delivery` 域的 `delivery.pull_busy` 拒绝；待决拉取与
  原生扫描都不受影响。
- `bleng.timeout` 是你自己的空闲上界，它从不停止原生扫描。
- 扫描 lane 有界（64 个事件）；停止拉取的消费者会让下一次拉取以
  `delivery.advertisement_overflow`（或 `delivery.byte_overflow`）拒绝，lane fail-closed，而不是
  静默丢失广告。`ended.reason` 为 `"requested" | "systemSuspended" | "failed"`。
- `cancelStart()` 可以撤回尚未落定的开始。停止是拆除的权威，因此不可取消。

## 连接

```ts
const connect = await bleng.beginConnect(advertisement.peripheral);
const { connection } = await connect.wait(5_000);
const stop = await bleng.watchEnd(connection, onEnd);
```

- `beginAutoConnect(peripheral)` 请求“对端一出现就重连”的常驻链路。两端都用等待表达：Android 给
  `connectGatt` 传 `autoConnect = true`，CoreBluetooth 的 `connect` 会一直挂起到外设可连。
  二者都不在已有链路结束后自动重连。
- 仍在等待确认的连接不是链路：只有回执命名之后，`status().connections` 才会列出它。
- 终点已经发生（包括发生在本窗口开始监听之前）时，`connection_end` 立即 resolve；否则等待。
  重复调用返回同一个终点。

## 通知

```ts
const lane = await bleng.beginSubscription(where, "indication");
const { actualMode } = await lane.waitUntilEnabled(5_000);   // 'notification' | 'indication' | null
const item = await lane.nextEvent(5_000);                     // { kind: "value" } | { kind: "ended" }
const disable = await lane.beginDisable();
await disable.wait(5_000);                                    // 同时也是 lane 的终止
```

- 请求模式为 `platformDefault` | `notification` | `indication`；结果里的 `actualMode` 是平台的
  选择，平台未报告时为 `null`。
- 值 lane 在**提交时**就已注册，因此对端在 `waitUntilEnabled` 待决期间发送的值已经可读。
- `nextEvent` 需要已确认的订阅：先调用 `waitUntilEnabled`。在此之前拉取或 disable 是调用方
  的 bug，以 `subscription_not_enabled` 拒绝。
- 终点在 `beginDisable` 退休订阅之前一直保留。停止拉取的消费者会让下一次拉取以
  `delivery.value_overflow`（或 `delivery.byte_overflow`）拒绝；原生订阅继续运行。

## GATT、MTU 与配对

```ts
const gatt = await (await bleng.beginDiscoverGatt(connection)).wait(10_000);
const value = await (await bleng.beginReadCharacteristic(where)).wait(5_000);
await (await bleng.beginWriteCharacteristic(where, bytes, "withResponse")).wait(5_000);

const mtu = await (await bleng.beginQueryMtu(connection)).wait(5_000);
await (await bleng.beginRequestMtu(connection, 247)).wait(5_000);

const rssi = await (await bleng.beginReadRssi(connection)).wait(5_000);   // 0 与负值都是真实读数
```

- 写回执**不是**回读，两种写类型也都不保证对端已应用。
- 本 API 不做分块：超过协商上限的负载必须由 App 自行拆分。
- Apple 上 `beginRequestMtu` 会被拒绝（`not_supported`）；`beginQueryMtu` 在那里只报告最大写入长度。
- 每次发现（以及 `beginGattCacheRefresh` 之后）都会产生新的 session id，因此不要跨 session
  复用 characteristic id。

```ts
const bond = await bleng.beginBond(connection, "123456");   // pin 仅 Android，永不记录日志
for (;;) {
  const step = await bond.nextState(60_000);               // { state, ended }
  if (step.ended) break;
}
const { state } = await bond.wait(60_000);                 // 'bonded'
```

- `nextState` 只是观察；终止回执仍在 `wait` 上。lane 结束或失败是类型化失败
  （`bond.ended` / `bond.failed`），调用方停止拉取。
- `beginRemoveBond` 报告平台的 `none` 状态。
- Apple 没有发起配对的公开 API，因此两个方向在那里都会被拒绝。

## 设备清单、伴侣与适配器

```ts
const devices = await (await bleng.beginDeviceQuery("connected", [HEART_RATE])).wait(5_000);
const { peripheral } = await bleng.adoptPeripheral(devices[0].key);
```

- 清单记录是数据，不是 capability；adopt 是显式的，`beginConnect` 之前不会连接任何东西。
- `kind` 为 `"connected" | "bonded" | "companion"`。Android 三者都支持；Apple 只支持 `connected`。
- `beginCompanionPresence` 是针对已 opt-in 伴侣关联的边沿触发 lane；不再观察时调用
  `detachCompanionPresence`。
- 适配器电源状态为只读观察（`adapter_next` / `watchAdapter`）：Apple 与现代 Android 均不向应用提供切换系统蓝牙开关的公开 API。

## 失败、边界与生命周期

被拒绝的 promise 是一个 `Failure`，字段与 React Native 的投影相同：

```ts
interface Failure {
  domain: "input" | "submission" | "operation" | "observation" | "delivery" | "lifecycle";
  code: string;      // 控制流分支用这个
  message: string;    // 仅用于展示
  platform?: PlatformErrorDetails;   // 平台自报的状态 / ATT code（当它报告时）
}
```

- 这个投影与 React Native 桥使用的是**同一张表**（`bleng_host::OperationFailure`，由 `bleng::failure`
  构建），所以同一个 code 在两边的含义不可能不同：`bleng.timeout`、`bleng.cancelled`、
  `bleng.dispatch_rejected.not_supported`、`delivery.pull_busy`、`central.busy` 都是共享词汇。
- `domain` 指明边界；`code` 稳定。`platform` 携带 `{ platform, code?, name?, message?, status?,
  att_code? }`——供日志使用，永不用于控制流。
- 窗口记账有自己的一套 code，因为 React Native 持有对象，而这里持有 id：`unknown_operation`、
  `wrong_operation`、`unknown_connection`、`no_scan`、`no_subscription`、`scan_active`。
- 命令与参数校验统一抛出 `BlengError`（`extends Error implements Failure`）；`isFailure(error)` 与 `isIdle(error)` 用于收窄捕获到的拒绝，`run(capability, { timeoutMs, signal })` 可将 `AbortSignal` 转发到 `cancel()`。
- 每次等待都显式传入 `timeoutMs`；没有全局 deadline，也没有隐式重试。
- **等待是一次性的，而超时不是终止。** 超时结束的是这一次等待，操作仍在进行：
  `cancel_operation` 仍可撤回它，重试会得到 `bleng.operation_result_consumed`，而真正的终止会花掉
  这个 id（之后再问就是 `unknown_operation`）。用错了 `wait_*`（`wrong_operation`）不会花掉任何东西。
- 每条 lane 最多一个待决拉取。第二次拉取是契约违反，不是队列。
- `close()`（即 `shutdown` 命令）退休 owner；它不能替代 `beginDisconnect` 或 `beginDisable`，
  除它返回的快照外，也不证明原生资源为零。
- 进程死亡不是资源归零。这里没有任何跨冷启动恢复的承诺。

### 平台说明

- iOS：App 需要 `NSBluetoothAlwaysUsageDescription`；后台订阅需要
  `UIBackgroundModes: bluetooth-central`。
- Android：`BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT`（API 31+），旧版本用位置权限；后台订阅需要
  `connectedDevice` 前台服务。
- 本插件不显示任何权限 UI，也不申请任何权限：宿主 App 负责声明、申请与解释。
