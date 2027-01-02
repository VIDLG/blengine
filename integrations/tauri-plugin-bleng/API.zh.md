# `@blengine/tauri` — API

[English](API.md) · [简体中文](API.zh.md)

面向 Tauri webview 的类型化 BLE Central。每个操作都由同一个 Rust 引擎拥有；本包是插件的
JavaScript 门面，每个命令都落在 `bleng::Bleng` 上——与 `bleng-desktop` 的单次命令和
`serve` 模式使用同一引擎。

> 这是 [`API.md`](API.md) 的中文镜像。两份文件由 `tools/tests/tauri/test_api_docs.py`
> 钉住：[`commands.txt`](commands.txt) 里的每个命令都必须出现在两份副本里，章节结构也必须一致，
> 所以任何一份都无法静默腐坏。

**TL;DR** — `@blengine/tauri` 提供两个入口：

- **`@blengine/tauri`（主入口，推荐）**：与 `@blengine/react-native` 1:1 对齐的跨平台统一
  `BlengCentral` 门面（`createBlengCentral()`、`getBlengCentral()`、`closeBlengCentral()`、全部
  `Bleng*` 类型、`BlengOperationError`、`BLENG_ERROR_CODES`、`failureReason`、`run`、`shareLane`、
  `watchAdapter`、`watchEnd`）。
- **`@blengine/tauri/commands`（底层 IPC 命令入口）**：下文逐命令详述的 Tauri 直接命令封装
  （`initialize`、`status`、`checkPermissions`、`requestPermissions`、字符串句柄 `begin*` 命令、
  `COMMANDS`、`PLUGIN_NAME`、`BlengError`）。

两者共享与 `@blengine/react-native` 相同的三种形状：**capability**（`begin*()` →
`{ wait, cancel }`）、**cursor（游标，lane）**（用 `nextEvent` 拉取）、**保留型拉取**（带版本的
adapter 快照，以及链路的保留终点）。`@blengine/tauri/commands` 只有一处不同：webview 无法跨
`invoke` 持有 Rust handle，所以 capability 以 `{ operation }` 传递，底层封装把它们还原成
`{ wait, cancel }`。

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

授予蓝牙权限后，查找名称以 `Sensor` 开头的设备。示例会等待每个已提交的操作完成。
等待回执遇到 `bleng.timeout` 时，继续等待同一个操作。每次拉取事件只等十秒。

```ts
import * as bleng from "@blengine/tauri/commands";

async function receipt<T>(wait: () => Promise<T>): Promise<T> {
  for (;;) {
    try { return await wait(); }
    catch (error) { if (!bleng.isBlengTimeout(error)) throw error; }
  }
}

async function sample() {
  const start = await bleng.initialize();
  if (start.adapter.state !== "poweredOn") return;
  const stopAdapter = await bleng.watchAdapter(
    adapter => console.log(adapter.state), start.adapterVersion, console.error,
  );
  try {
    const scan = await bleng.beginScan({ filters: { namePrefix: "Sensor" } });
    await receipt(() => scan.waitUntilStarted(5_000));
    let found: bleng.ScanEvent | undefined;
    try {
      found = await scan.nextEvent(10_000);
    } finally {
      if (found?.kind !== "ended") {
        const stop = await scan.beginStop();
        await receipt(() => stop.wait(5_000));
        await scan.detach();
      }
    }
    if (found.kind === "ended") {
      if (found.reason === "failed") throw new bleng.BlengError(found.failure);
      return;
    }
    if (found.connectable === false) return;

    const connect = await bleng.beginConnect(found.peripheral);
    const { connection } = await receipt(() => connect.wait(10_000));
    let linkClosed = false;
    try {
      const discovery = await bleng.beginDiscoverGatt(connection);
      const gatt = await receipt(() => discovery.wait(10_000));
      const target = gatt.services.flatMap(s => s.characteristics).find(({ properties: p }) =>
        p.readable && (p.notifiable || p.indicatable),
      );
      if (!target) return;
      const where = { connection, session: gatt.session, characteristic: target.id };
      const read = await bleng.beginReadCharacteristic(where);
      console.log(await receipt(() => read.wait(5_000)));

      const sub = await bleng.beginSubscription(where, "platformDefault");
      await receipt(() => sub.waitUntilEnabled(5_000));
      let ended = false;
      try {
        const item = await sub.nextEvent(10_000);
        if (item.kind === "ended") {
          ended = true;
          linkClosed = item.reason === "connectionClosed" || item.reason === "ownerClosed";
          return;
        }
        console.log(item.value);
      } finally {
        if (!ended) {
          const disable = await sub.beginDisable();
          await receipt(() => disable.wait(5_000));
        }
      }
    } finally {
      if (!linkClosed) {
        const disconnect = await bleng.beginDisconnect(connection);
        await receipt(() => disconnect.wait(5_000));
      }
    }
  } finally {
    stopAdapter();
  }
}

try {
  await sample();
} catch (error) {
  if (!bleng.isBlengError(error)) throw error;
  console.warn(error.domain, error.code, error.message);
}
```

读到 `ended` 后，宿主已移除该订阅。只有提前退出时才需要停用订阅，例如收到一个值或拉取超时后。
断开回执仅确认已提交断开请求。如需链路结束原因，请调用 `connectionEnd`。应用退出时由 Rust 宿主关闭共享的 owner。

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
| **capability** | `beginConnect`、`beginReadCharacteristic`、`beginBond` | `wait(ms)` 只能消费一次终态结果；遇到 `bleng.timeout` 可再次等待，也可在操作挂起时请求 `cancel()` |
| **cursor（游标 / lane）** | `beginScan`、`beginSubscription`、`adapterNext`、`connectionEnd` | `nextEvent(ms)` / 拉取本身，同一时刻只允许一个 |
| **保留型** | `connectionEnd`、`awaitGattInvalidated` | 保留期内可重复等待读取同一结果 |

每个 `begin*()` 都是**提交**，resolve 为 `{ operation }`（或带有同一 `operation` 的 lane）。它
从不等待，也从不表示 BLE 操作成功：

```ts
const submission = await bleng.beginReadCharacteristic(where);
const pending = submission.wait(5_000);
// 等待期间，取消按钮可以独立调用 submission.cancel()。
const value = await pending;
```

为什么是 id 而不是对象：一个 Tauri 命令就是一次 `invoke`，所以插件保存提交，交给窗口一个
按窗口编号的 id；guest 包装（`Capability<T>`）把它还原成 `{ wait, cancel }`，因此应用代码读起来
与 React Native 完全一致。这个编号在 webview 重载后失去意义，正如 RN 的 native handle 在 JS
运行时重启后一样。

**取消是请求，不是回滚。** `cancel()` 返回 `CancelOutcome` 字符串；只有 `"requested"` 表示控制器接受了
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
- `begin_scan_stop` —— 停止当前扫描（同时暴露为 `scan.beginStop()` 与顶层 `beginStopScan(session?)`）；lane 的 `ended` 仍然是一次拉取
- `detach_scan` —— 仅分离本地扫描观察 lane，不停止原生扫描

**连接**

- `begin_connect`、`begin_auto_connect` → `wait_connect`
- `connection_end` —— 单条链路的保留终点
- `begin_disconnect`

**GATT**

- `begin_discover_gatt`
- `gatt_invalidated` —— 等待某次发现得到的数据库失效
- `begin_read_characteristic`、`begin_write_characteristic`
- `begin_read_descriptor`、`begin_write_descriptor`
- `begin_read_rssi`、`begin_query_mtu`、`begin_request_mtu`、`begin_query_phy`、`begin_request_phy`
- `begin_set_connection_priority`、`begin_gatt_cache_refresh`

**配对**

- `begin_bond`、`begin_remove_bond` → `wait_operation`，进度用 `bond_next`

**设备清单与伴侣**

- `begin_device_query`、`adopt_peripheral`、`begin_adopt_platform`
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

`begin_adopt_platform` 是清单类任务里唯一**非本地**的一条：它要问后端平台是否认识某个已保存的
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
  if (item.kind === "ended") break;          // 'disabled' | 'connectionClosed' | 'gattInvalidated' | 'ownerClosed'
}
```

**链路自行断开。** 终点是保留的，所以重载后的窗口仍能读到。`reason` 为 `"requested"`
（本窗口请求）、`"unrequested"`（对端、协议栈或适配器复位）或 `"ownerClosed"`。

```ts
const stop = await bleng.watchEnd(connection, (end) => {
  if (end.reason === "unrequested") reconnect();
});
```

**扫描去重：同一设备多次上报广播如何处理。** 即使使用默认的 `allowDuplicates: false`，扫描 lane 仍可能
合法地为同一台设备投递多条 `"advertisement"`：Rust 后端会在单次扫描会话内合并完全相同、仅 RSSI 变化
与字段子集的重复包（单会话上限 4,096 个对端），但会放行 `SCAN_RSP` 带来的增量字段（如 `name`、
`serviceData`、`manufacturerData`）、动态信标载荷或新一轮扫描的结果。宿主列表请始终以
**`event.peripheral`**（同一 owner 生命周期内稳定唯一）作为 `Map` 主键去重，对可选字段做非破坏性合并，
并在命中目标准备自动连接前先停止扫描，防止下一帧 `SCAN_RSP` 重复触发并发 `beginConnect()`：

```ts
type DiscoveredPeer = Extract<bleng.ScanEvent, { kind: "advertisement" }> & { lastSeenAt: number };
const peers = new Map<string, DiscoveredPeer>();

function upsertAdvertisement(event: Extract<bleng.ScanEvent, { kind: "advertisement" }>) {
  const prev = peers.get(event.peripheral);
  peers.set(event.peripheral, {
    ...event,
    name: event.name ?? prev?.name ?? null,
    services: event.services.length > 0 ? event.services : (prev?.services ?? []),
    manufacturerData:
      event.manufacturerData?.length ? event.manufacturerData : prev?.manufacturerData,
    serviceData: event.serviceData?.length ? event.serviceData : prev?.serviceData,
    rssi: event.rssi ?? prev?.rssi ?? null,
    connectable: event.connectable ?? prev?.connectable ?? null,
    lastSeenAt: Date.now(),
  });
}
```

**信号不稳定（离远又回来）与设备直接关机。** 在 BLE 链路层，设备走远超出范围与突然硬断电关机在宿主机
上的表现完全一致：操作系统协议栈会等待 **Link Supervision Timeout（连接监督超时，通常数秒）** 到期后
宣告断链；若设备优雅软关机（发送 `LL_TERMINATE_IND`），宿主机则在毫秒级收到断链。无论哪种情况，
BLEngine 都会触发三路一致响应：

1. **`connectionEnd` / `watchEnd`** 报告 `reason === "unrequested"`（保留型终态，窗口重载仍可读；
   控制流一律只判断 `reason`，不要硬编码平台错误码）。
2. **该连接上所有活跃订阅**自动输出 `{ kind: "ended", reason: "connectionClosed" }`。
3. **飞行中的 GATT 命令**立即以 `BlengError` 拒绝，绝不永久挂死；旧 `connection` 与旧 `session` 永久作废。

不要把 `nextEvent()` 上的 `bleng.isIdle(err)`（`bleng.timeout`）当作断链——那只代表窗口内暂无新数据；
如需信号变弱预警，请按需调用 `bleng.beginReadRssi(connection)`。由于 `beginAutoConnect()` 仅在建链前
挂起等待对端出现、**绝不在已有链路结束后静默重连**，推荐用单飞循环 + 指数退避，并在每次重连后
**重新发现 GATT 并重建订阅**：

```ts
async function maintainLink(peripheral: string, signal: AbortSignal) {
  let backoffMs = 1_000;
  while (!signal.aborted) {
    // 1. 低功耗挂起等待设备回到信号范围或重新开机；signal.abort() 会转发到底层 cancel()。
    const { connection } = await bleng.run(await bleng.beginAutoConnect(peripheral), {
      timeoutMs: 60_000,
      signal,
    });
    backoffMs = 1_000;

    // 2. 新连接必须重新发现 GATT 并重建订阅，旧 session 不可复用。
    const gatt = await bleng.run(await bleng.beginDiscoverGatt(connection), {
      timeoutMs: 10_000,
      signal,
    });
    const sub = await bleng.beginSubscription(
      { connection, session: gatt.session, characteristic: gatt.services[0].characteristics[0].id },
      "platformDefault",
    );
    await sub.waitUntilEnabled(5_000);

    // 3. 持续观察直到链路断开（监督超时、设备关机或主动断开）。
    const end = await bleng.connectionEnd(connection, 300_000);
    if (end.reason !== "unrequested") break; // 主动断开或 ownerClosed

    // 4. 信号边缘加指数退避，防止闪断闪连风暴。
    await new Promise((resolve) => setTimeout(resolve, backoffMs));
    backoffMs = Math.min(backoffMs * 2, 30_000);
  }
}
```

当设备直接关机时，`connectionEnd` 会触发 `"unrequested"` 且订阅流收到 `"connectionClosed"`；业务层既可
继续保持 `beginAutoConnect()` 等待下次开机（配 UI 取消按钮调用 `controller.abort()`），也可像上面一样设
等待上限（如 `60_000` ms），在 `bleng.isIdle(err)` 时退回手动连接状态。

**重连。** 只有扫描到的广告才能直接用新连接寻址；设备清单里的记录必须先 adopt。

```ts
const devices = await (await bleng.beginDeviceQuery("connected", [HEART_RATE])).wait(5_000);
const { peripheral } = await bleng.adoptPeripheral(devices[0].key);
const again = await bleng.beginConnect(peripheral);
```

**观察电台。** `watchAdapter` 只报告变化；UI 用 `initialize()` 播种。

```ts
const start = await bleng.initialize();             // 播种
const stop = await bleng.watchAdapter(render, start.adapterVersion, console.error); // 然后是每次变化
```

## 扫描

```ts
const scan = await bleng.beginScan({ millis: 5_000, filters: { serviceUuids: [HEART_RATE] } });
const started = await scan.waitUntilStarted(5_000);  // { session }
const next = await scan.nextEvent(5_000);            // { kind: "advertisement" } | { kind: "ended" }
```

- 设置 `millis` 时，宿主从引擎确认启动后开始计时，到期请求停止该扫描。延迟调用 `waitUntilStarted()` 不会延长扫描时间。
- `beginScan` 在 IPC 前检查数值过滤条件，非法值会触发 `BlengError`（`input/invalid_scan_options`）。
  `companyId` 和 `manufacturerData.companyId` 必须为 0–65535 的整数，`minRssi` 为 −32768–32767 的整数，
  `android.reportDelayMs` 为 0–4294967295 的整数。可空字段允许传 `null`。提供 `manufacturerData` 时，
  必须指定其中的 `companyId`。宿主会检查过滤条件的语义，并以 `invalid_filter` 拒绝不可用的过滤条件。
- 在 Android 上，省略 `android.reportDelayMs` 或设为 `0` 时，扫描结果立即上报。BLEngine 原样传递正值。
  Android 取请求的延迟与 5,000 毫秒中的较大值作为批量上报间隔，缓冲区满时可能提前上报。
- `isScanning` 描述本地观察状态，不代表底层是否还在扫描。`detach()` 成功后它变为 `false`，
  迟到的成功响应会被丢弃并报告 `delivery.detached`。分离失败不影响在途拉取。要停扫请调用
  `beginStop()` 并等待回执。
- `for await (const event of scan.events())` 自动跳过 `bleng.timeout`，提前跳出时仅调用 `detach()`（不停扫）。
  如果 `next()` 仍在等待，调用迭代器的 `return()` 会在当前拉取结束后退出，不会在空闲超时后再次轮询。
  迭代器交付一次终态事件后结束；遇到 `delivery.detached` 则正常结束。两者都不会再次发送分离请求。
  并发拉取被拒的迭代器会抛出 `delivery.pull_busy`，不会分离已有的挂起拉取。
- `nextEvent()` 与 `nextEvents(maxItems, timeoutMs)` 共享游标，重叠拉取会报 `delivery.pull_busy`。
  每批返回 1 到 `maxItems` 项（默认 64，上限 256），剩余空间足够时包含终态。空批次报 `bridge_failure`。
- `bleng.timeout` 是你自己的空闲上界，它从不停止原生扫描。
- 扫描 lane 有界（64 个事件）；停止拉取的消费者会让下一次拉取以
  `delivery.advertisement_overflow`（或 `delivery.byte_overflow`）拒绝，lane fail-closed，而不是
  静默丢失广告。
- 启动确认后的 BLE 失败会以 `reason: "failed"` 的 `ended` 事件返回。请根据 `failure.domain` 和
  `failure.code` 分支处理，原生诊断信息（如有）位于 `failure.platform`。`error` 仅用于显示，内容与
  `failure.message` 相同。`"requested"` 和 `"systemSuspended"` 终态省略 `failure`，并返回 `error: null`。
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

Android API 33+ 在订阅稳定后允许主动读取同一特征。较早的 Android 和 Apple 保留互斥。
待完成读取与订阅切换双向互斥，写入可进入原生队列。Apple 停用后重新发现仍可能返回原对象。
若读取仍被拒绝，请显式重连并重新发现后再读取。原对象仍可显式重新订阅。

```ts
const lane = await bleng.beginSubscription(where, "indication");
const { actualMode } = await lane.waitUntilEnabled(5_000);   // 'notification' | 'indication' | null
let item: bleng.NotificationEvent | undefined;
try {
  item = await lane.nextEvent(5_000);
  if (item.kind === "value") console.log(item.value);
} finally {
  if (item?.kind !== "ended") await (await lane.beginDisable()).wait(5_000);
}
```

- 请求模式为 `"platformDefault"`（缺省默认值） | `"notification"` | `"indication"`；结果里的 `actualMode` 是平台的
  选择，平台未报告时为 `null`。
- 值 lane 在**提交时**就已注册，因此对端在 `waitUntilEnabled` 待决期间发送的值已经可读。
- `nextEvent` 需要已确认的订阅：先调用 `waitUntilEnabled`。在此之前拉取或 disable 是调用方
  的 bug，以 `subscription_not_enabled` 拒绝。
- 即使缓存值尚未读完，`status()` 也不再列出原生会话已结束的订阅。所有连接合计最多保留 64 条
  已结束的订阅供继续读取，超出时先淘汰最旧的。仅分离仍活跃的观察流不会关闭通知。
- `nextEvents(maxValues, timeoutMs)` 返回 1 到 `maxValues` 项（默认 64，上限 256）。终态占一项，
  排在所有值之后，读取后宿主回收该订阅 ID。空批次会报 `bridge_failure`，零字节的值合法。
  `nextEvent()` 和 `nextEvents()` 共享游标，并发拉取会收到 `delivery.pull_busy`。
- `detach()` 成功后，在途拉取会丢弃迟到的成功响应并以 `delivery.detached` 拒绝。
  分离失败不会使原有响应失效。
- 原生积压溢出时，拉取会以 `delivery.value_overflow` 或 `delivery.byte_overflow` 拒绝。
  这会结束观察，不会停用仍活跃的订阅。

## GATT、MTU 与配对

```ts
const gatt = await (await bleng.beginDiscoverGatt(connection)).wait(10_000);
const value = await (await bleng.beginReadCharacteristic(where)).wait(5_000);
await (await bleng.beginWriteCharacteristic(where, bytes, "withResponse")).wait(5_000);

const mtu = await (await bleng.beginQueryMtu(connection)).wait(5_000);
await (await bleng.beginRequestMtu(connection, 247)).wait(5_000);

const phy = await (await bleng.beginQueryPhy(connection)).wait(5_000);
await (
  await bleng.beginRequestPhy(connection, {
    tx: { le1m: false, le2m: true, leCoded: false },
    rx: { le1m: false, le2m: true, leCoded: false },
    codedOption: "noPreferred",
  })
).wait(5_000);

const rssi = await (await bleng.beginReadRssi(connection)).wait(5_000);   // 0 与负值都是真实读数
```

- 写回执**不是**回读，两种写类型也都不保证对端已应用。
- 本 API 不做分块：超过协商上限的负载必须由 App 自行拆分。
- Apple 上 `beginRequestMtu` 会被拒绝（`not_supported`）；`beginQueryMtu` 在那里只报告最大写入长度。
- Apple 上 `beginQueryPhy` 与 `beginRequestPhy` 均会返回类型化拒绝（`not_supported`），因为 CoreBluetooth 不暴露连接 PHY 查询或协商；Android 上它们经链路串行 I/O 队列执行并返回平台真实生效的 `PhyInfo`。
- 每次成功发现都会返回新的会话 ID。请配对使用该次发现的 `connection` 和 `gatt.session`。
  会话失效后，丢弃该会话的属性 ID，并在可用的链路上重新发现服务。

`awaitGattInvalidated(connection: string, session: string, timeoutMs?: number): Promise<void>`
在原生服务发生变化、新数据库提交、GATT 缓存成功刷新、链路断开或 owner 关闭时完成。
无需订阅通知，等待也不会消耗已排队的通知。即使数据库在 `discovery.wait()` 返回前就已失效，
仍可读取这一结果。

```ts
await bleng.awaitGattInvalidated(connection, gatt.session, 30_000);
```

默认等待 10 秒，可传入 1 到 86,400,000 之间的整数毫秒数。`bleng.timeout` 仅结束本次等待，
可用同一对 ID 重试。宿主保留每条活跃链路的最新发现，以及所有链路合计最多 32 条历史发现记录。
owner 关闭后仍可读取保留的失效记录，重新打开时会清空这些记录。未知连接返回 `unknown_connection`。
已知链路上的会话不匹配或记录已被淘汰时返回 `bleng.not_ready.gatt_not_ready`。自定义 ACL 可授予
`bleng:allow-gatt-invalidated`，`default`、`read-only` 和 `admin` 预设均包含此权限。

```ts
const bond = await bleng.beginBond(connection, "123456");   // pin 仅 Android，永不记录日志
for (;;) {
  const step = await bond.nextState(60_000);               // { kind: "state", state, ended } | { kind: "ended" }
  if (step.kind === "ended" || step.ended) break;
}
const { state } = await bond.wait(60_000);                 // 'bonded'
```

- `nextState` 只是观察；终止回执仍在 `wait` 上。正常结束返回 `{ kind: "ended" }`；异常结束会以类型化失败
  （`delivery.start_failed`、`bond_progress.overflow`、`bond_progress.owner_retired` 或 `ble`）拒绝，
  调用方停止拉取。
- `beginRemoveBond` 报告平台的 `none` 状态。
- Apple 没有发起配对的公开 API，因此两个方向在那里都会被拒绝。

## 设备清单、伴侣与适配器

```ts
const devices = await (await bleng.beginDeviceQuery("connected", [HEART_RATE])).wait(5_000);
const { peripheral } = await bleng.adoptPeripheral(devices[0].key);
```

- 清单记录是数据，不是 capability；adopt 是显式的，`beginConnect` 之前不会连接任何东西。
- `kind` 为 `"connected" | "bonded" | "companion"`。Android 三者都支持；Apple 只支持 `connected`。
- `beginCompanionPresence` 为已选择加入的伴侣关联打开边沿触发的观察流。新流会替换旧流。
  清理时调用 `lane.detach()`：旧句柄不会关闭新流，旧句柄的 `nextEvent()` 会以
  `delivery.detached` 拒绝。顶层函数 `companionPresenceNext()` 和 `detachCompanionPresence()`
  始终操作当前观察流。
- 适配器电源状态为只读观察（`adapter_next` / `watchAdapter`）：Apple 与现代 Android 均不向应用提供切换系统蓝牙开关的公开 API。

## 失败、边界与生命周期

Rust 宿主在同一个插件实例内调用 `reopen()` 时，不会复用扫描、连接、GATT 会话和订阅 ID。
重开后请丢弃旧句柄并重新发现外设；外设键由后端分配，不是持久化的设备身份。

被拒绝的 promise 是一个 `Failure`，字段与 React Native 的投影相同：

```ts
interface Failure {
  domain: "input" | "submission" | "operation" | "observation" | "delivery" | "lifecycle";
  code: string;      // 控制流分支用这个
  message: string;    // 仅用于展示
  platform?: PlatformErrorDetails;   // 平台自报的状态 / ATT code（当它报告时）
}
```

- 这个投影与 React Native 桥使用的是**同一张表**（`bleng_core::OperationFailure`，由 `bleng::failure`
  构建），所以同一个 code 在两边的含义不可能不同：`bleng.timeout`、`bleng.cancelled`、
  `bleng.dispatch_rejected.not_supported`、`delivery.pull_busy`、`central.busy` 都是共享词汇。
- `domain` 指明边界；`code` 稳定。`platform` 携带 `{ platform, code?, name?, message?, status?,
  attCode? }`——供日志使用，永不用于控制流。
- 窗口记账有自己的一套 code，因为 React Native 持有对象，而这里持有 id：`unknown_operation`、
  `wrong_operation`、`unknown_connection`、`no_scan`、`no_subscription`、`scan_active`。
- 命令会把序列化的失败包装成 `BlengError`（`extends Error implements Failure`），参数校验也抛出
  该类型。`isBlengError` 检查实例；`isFailure` 和 `isBlengTimeout`（别名 `isIdle`）也接受普通失败对象。
  `run(capability, { timeoutMs, signal })` 可将 `AbortSignal` 转发到 `cancel()`。
- 每次等待都显式传入 `timeoutMs`（缺省为 `DEFAULT_OPERATION_TIMEOUT_MS = 10_000`）；没有全局 deadline，也没有隐式重试。
- **终态结果只能领取一次。** 调用方超时（`bleng.timeout`）只结束本次等待。
  可以对同一操作再次等待，也可以请求取消。领取终态结果（包括 `bleng.cancelled`）后，
  该 id 才会失效（后续返回 `unknown_operation`）。用错 `wait_*`（`wrong_operation`）不消耗结果。
- 宿主最多保留 256 个提交。满载时，已确认失败或原生资源已结束的连接、订阅提交，
  在无人等待且空闲五分钟后可被回收。已结束的扫描可更早回收。仅凭空闲超时不会释放
  仍在进行或仍持有资源的提交。请领取结果或关闭 owner，否则新提交可能被拒绝。
- 已开始等待的资源即使 IPC 调用方离开，仍可能成功并登记句柄。可通过 `status()` 恢复控制。
  分离游标或观察溢出不代表扫描已停止或远端订阅已禁用。
- 每条 lane 最多一个待决拉取。第二次拉取是契约违反，不是队列。
- `close()`（即 `shutdown` 命令）退休 owner；它不能替代 `beginDisconnect` 或 `beginDisable`，
  除它返回的快照外，也不证明原生资源为零。
- 进程死亡不是资源归零。这里没有任何跨冷启动恢复的承诺。

### 底层实现：`Capability<T>`、`run()`、`BlengError` 与返回对象结构

由于 Tauri 的 `invoke` 原生即返回会 reject 的 `Promise`，`@blengine/tauri` 与
`@blengine/react-native`、`flutter_bleng` 共享完全一致的“直接返回能力 + 失败抛错”心智模型。每个单次 `begin*()` 只是把 Rust 返回的数字操作 id 包装成
一个 `Capability<T>` 对象。`run()` 先校验预算，再处理信号，即使信号已中止也一样。非法预算不会触发
等待或取消。本次等待结束后（包括调用方超时），旧信号不会取消后续重试。

```ts
export interface Capability<T> {
  readonly operation: number;
  wait(timeoutMs?: number): Promise<T>;
  cancel(): Promise<CancelOutcome>; // "requested" | "alreadyTerminal" | "notInFlight" | "notCancellable" | "ownerUnavailable"
}

function capability<T>(
  operation: number,
  project: (raw: unknown) => T = (raw) => raw as T,
): Capability<T> {
  return {
    operation,
    wait: (timeoutMs?: number) =>
      call<unknown>("wait_operation", { operation, timeoutMs }).then(project),
    cancel: () => cancelOperation(operation),
  };
}

export async function run<T>(
  cap: Capability<T>,
  options: { timeoutMs?: number; signal?: AbortSignal } = {},
): Promise<T> {
  const { timeoutMs, signal } = options;
  validateOptionalDuration(timeoutMs, "timeoutMs");
  const onAbort = () => { void cap.cancel().catch(() => undefined); };
  if (signal !== undefined) {
    if (signal.aborted) onAbort();
    else signal.addEventListener("abort", onAbort, { once: true });
  }
  try {
    return await cap.wait(timeoutMs);
  } finally {
    signal?.removeEventListener("abort", onAbort);
  }
}

export function isBlengError(error: unknown): error is BlengError {
  return error instanceof BlengError;
}

export function isFailure(error: unknown): error is Failure {
  return typeof error === "object" && error !== null
    && typeof (error as Failure).code === "string"
    && typeof (error as Failure).domain === "string"
    && typeof (error as Failure).message === "string";
}

export function isBlengTimeout(error: unknown): boolean {
  return isFailure(error) && error.code === "bleng.timeout";
}

export const isIdle = isBlengTimeout;
```

| 对象 | 精确结构与字段说明 |
|---|---|
| `Capability<T>` | `{ operation: number, wait(timeoutMs?): Promise<T>, cancel(): Promise<CancelOutcome> }`（默认 `timeoutMs = 10_000`） |
| `wait()` / `run()` 返回的 `T` | `beginConnect` / `beginAutoConnect` → `{ connection: string }`；`beginDiscoverGatt` → `{ session: string, services: GattService[] }`；`beginReadCharacteristic` / `beginReadDescriptor` → `Uint8Array`；`beginReadRssi` → `number`；`beginQueryMtu` / `beginRequestMtu` → `MtuInfo`；`beginQueryPhy` / `beginRequestPhy` → `PhyInfo`；`beginBond` / `beginRemoveBond` → `{ state: BondState }`（`nextState()` 返回 `BondProgress`：`{ kind: "state", state, ended } \| { kind: "ended" }`）；`beginDeviceQuery` → `DeviceRecord[]`；`beginAdoptPlatform` → `{ peripheral: string }`；写/停扫描/断开/优先级/刷新缓存/退订 → `void` |
| `CancelOutcome` | `"requested" \| "alreadyTerminal" \| "notInFlight" \| "notCancellable" \| "ownerUnavailable"` |
| `BlengError`（失败时抛出） | `extends Error implements Failure`，携带 `.domain`、`.code`（控制流分支用）、`.message`（仅展示）、`.isTimeout`、`.platform?` |

### 平台说明

- iOS：App 需要 `NSBluetoothAlwaysUsageDescription`；后台订阅需要
  `UIBackgroundModes: bluetooth-central`。
- Android（`minSdk = 31`）：需要 `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT`（API 31+）；后台订阅需要
  `connectedDevice` 前台服务。
- `checkPermissions()` 无弹窗读取当前系统运行时授权，`requestPermissions()` 按需拉起 Android
  运行时权限弹窗；权限说明文案与清单声明由宿主 App 负责。
