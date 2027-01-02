# `@blengine/react-native` — API 参考

[English](API.md) · [简体中文](API.zh.md)

面向 React Native 的强类型 BLE Central 集成包。底层由唯一的 Rust 引擎驱动，本包通过
ubrn（`uniffi-bindgen-react-native`）JSI 桥接将其投影到 TypeScript，并与 `flutter_bleng`、
`@blengine/tauri` 保持完全一致的“直接返回能力 + 失败抛错”心智模型。

> 本文是 [`API.md`](API.md) 的简体中文镜像。两份文档均由 `tools/tests/react_native/test_api_docs.py`
> 门禁校验：任意一边漏掉公开能力或契约说明都会导致测试失败。
>
> 本文说明**行为契约与使用范式**；完整 TypeScript 签名可通过 `pixi run just react-native::api-site`
> 从源码 specs 自动生成 TypeDoc 站点（参见 [`typedoc-site.md`](../../docs/research/react-native/typedoc-site.md)）。

**一句话总览** — 全包只有三种形态：**单次操作**（`BlengOperation<T>`，带 `.wait(timeoutMs?)` 与
`.cancel()`）、**拉取流**（`nextEvent(timeoutMs?)`）与**保留型终态**（`awaitEnd(timeoutMs?)` 或
`awaitInvalidated(timeoutMs?)`）。
`begin*()` 直接返回能力对象（被拒同步抛出 `BlengOperationError`）；`wait()` / `nextEvent()`
直接返回干净的值或带 `kind` 标签的事件（超时或失败 reject 为 `BlengOperationError`）。

## 目录

- [快速上手](#快速上手)
- [进阶流程速查](#进阶流程速查)
- [常见任务](#常见任务)
- [先读这五条规则](#先读这五条规则)
- [模型：三种形态，同一契约](#模型三种形态同一契约)
- [能力一览](#能力一览)
- [会话与应用接入](#会话与应用接入)
- [适配器状态](#适配器状态)
- [扫描](#扫描)
- [连接](#连接)
- [设备清单与采纳](#设备清单与采纳)
- [Companion 伴随在场观察](#companion-伴随在场观察)
- [GATT](#gatt)
- [MTU](#mtu)
- [连接 PHY](#连接-phy)
- [连接优先级](#连接优先级)
- [配对与绑定](#配对与绑定)
- [GATT 缓存刷新](#gatt-缓存刷新)
- [通知订阅](#通知订阅)
- [单次操作、`run()` 与取消](#单次操作run-与取消)
- [共享一条拉取流](#共享一条拉取流)
- [回调风格辅助函数](#回调风格辅助函数)
- [失败与错误码](#失败与错误码)
- [边界与生命周期](#边界与生命周期)
- [平台注意事项](#平台注意事项)
- [从其他 React Native 蓝牙库迁移](#从其他-react-native-蓝牙库迁移)
- [本 API 刻意不包含的内容](#本-api-刻意不包含的内容)

## 快速上手

六步跑通完整链路，零冗余拆包辅助函数，无隐式状态：

```ts
import { createBlengCentral, isBlengError, isBlengTimeout } from '@blengine/react-native'

const HEART_RATE = '180d' // 支持 16-bit、32-bit 与完整 128-bit UUID

// 1. 创建中心实例（极轻，不访问射频也不弹权限框）
const central = createBlengCentral()

try {
  // 2. 初始化并读取适配器时间点快照（即便蓝牙关闭或权限被拒也会正常返回快照）
  const adapter = await central.initialize()

  // 3. 扫描：`beginScan` 直接返回扫描流；拉取超时不会停扫，用完需显式停止
  const scan = central.beginScan({ serviceUuids: [HEART_RATE] })
  await scan.waitUntilStarted(5_000)
  const event = await scan.nextEvent(10_000)
  await scan.beginStop().wait(5_000)

  if (event.kind === 'advertisement') {
    // 4. 连接：`beginConnect` 返回 `BlengOperation<BlengConnection>`
    const connection = await event.advertisement.peripheral.beginConnect().wait(10_000)

    // 5. 发现 GATT 并读取特征值
    const session = await connection.beginDiscoverGatt().wait(10_000)
    const characteristic = session.services[0].characteristics[0]
    const value = await characteristic.beginRead().wait(5_000) // Uint8Array

    // 6. 订阅通知并拉取数据
    const notifications = characteristic.beginSubscription('requireNotification')
    await notifications.waitUntilEnabled(5_000)
    const first = await notifications.nextEvent(10_000) // { kind: 'value', value } | { kind: 'ended', ended }
    if (first.kind === 'value') console.log(first.value)
    await notifications.beginDisable().wait(5_000)

    // 显式断开连接；它与关闭 central 相互独立
    await connection.beginDisconnect().wait(5_000)
  }
} catch (error) {
  if (isBlengTimeout(error)) {
    // 仅表示调用方等待预算到期，并非断连或硬件故障
  } else if (isBlengError(error)) {
    // 仅按稳定的 error.code 分支，切勿解析 error.message
    console.warn(error.code, error.reason)
  }
} finally {
  await central.close()
}
```

如果还需要绑定 `AbortSignal` 取消信号，请使用 `run(op, { timeoutMs, signal })` — 见
[单次操作、`run()` 与取消](#单次操作run-与取消)。

## 进阶流程速查

| 场景 | 快速上手未展开的要点 | 章节 |
|---|---|---|
| 蓝牙就绪与权限 | `initialize()` 即使在关蓝牙/拒权限时也会返回快照；后续扫描或连接失败时抛出 `adapter_unavailable` 或 `permission`。 | [适配器状态](#适配器状态) |
| 蓝牙状态实时变化 | 初始化后蓝牙状态（含 `'resetting'`）可能变化，通过 `beginAdapterObservation()` 拉取 `{ kind: 'snapshot' }` / `{ kind: 'ended' }`。 | [适配器状态](#适配器状态) |
| 被动断连与重连 | `connection.awaitEnd(ms?)` 保留终态且可重复读取；`beginAutoConnect()` 等待设备回到范围后建链（不负责断后无限自动重连）。 | [连接](#连接) |
| 写入与描述符 | `characteristic.beginWrite(value, writeType)` 与描述符 `descriptor.beginRead()` / `beginWrite(value)`。 | [GATT](#gatt) |
| 通知订阅流 | `beginSubscription(mode?)` 返回有界拉取流，支持 `nextEvent(ms?)` 或 `for await (const e of lane.events())`，用 `beginDisable().wait(ms?)` 停用。 | [通知订阅](#通知订阅) |
| 失败与错误码 | 所有同步拒绝与异步失败均抛出 `BlengOperationError`，通过 `error.code`、`isBlengError`、`isBlengTimeout` 判断。 | [失败与错误码](#失败与错误码) |
| 取消与超时预算 | `op.cancel()` 返回 `BlengCancelOutcome` 回执。`run(op, { timeoutMs?, signal? })` 将中止信号转发给 `cancel()`，但仍以 `wait()` 的结果结算。 | [哪些 `cancel()` 真正有效](#哪些-cancel-真正有效) |
| 多组件共享一条流 | 每条流同时只允许一个挂起 pull，多处消费请用 `shareLane`。 | [共享一条拉取流](#共享一条拉取流) |
| 回调风格包装 | `watchAdapter` / `watchEnd` 是基于拉取流的纯 JS 语法糖。 | [回调风格辅助函数](#回调风格辅助函数) |
| 应用与 Fast Refresh 接入 | `getBlengCentral()` / `closeBlengCentral()` / `BlengProvider` / `useBlengCentral()`。 | [会话与应用接入](#会话与应用接入) |
| MTU、优先级、配对、清缓存 | Android 支持完整控制；Apple 不支持的能力一律以 `bleng.dispatch_rejected.not_supported` 拒绝。 | [MTU](#mtu)、[配对与绑定](#配对与绑定) |
| 系统设备清单与采纳 | `beginDeviceQuery(kind, serviceUuids?)` 读取系统清单，`adoptPeripheral` / `beginAdoptPlatform` 免扫描重寻址。 | [设备清单与采纳](#设备清单与采纳) |
| Companion 在场观察 | 仅 Android：`beginCompanionPresence()` 推送关联设备在场状态变化，Apple 返回 `not_supported`。 | [Companion 伴随在场观察](#companion-伴随在场观察) |

## 常见任务

**持续接收通知数据**

```ts
const notifications = characteristic.beginSubscription('requireNotification')
await notifications.waitUntilEnabled(5_000)

for (;;) {
  try {
    const next = await notifications.nextEvent(10_000)
    if (next.kind === 'ended') break // 正常终态（requested / connectionClosed / overflowed / …）
    render(next.value)
  } catch (error) {
    if (isBlengTimeout(error)) continue // 设备安静期，继续等待
    throw error
  }
}

await notifications.beginDisable().wait(5_000)
```

这个 `for` 循环本身就是监听器：无需注册回调或维护私有队列，底层原生通道已自带背压有界队列，
`isBlengTimeout(error)`（`bleng.timeout`）代表安静期，`ended.reason === 'overflowed'` 代表
消费过慢导致有界缓冲溢出。如果多个组件需要同一条流，请使用 `shareLane`。

**监听非主动断连**

```ts
try {
  const ended = await connection.awaitEnd(30_000) // 保留型终态，可多次读取
  if (ended.reason === 'unrequested') {
    showLostLink(connection, ended.failure)
  }
} catch (error) {
  if (!isBlengTimeout(error)) throw error
}
if (!connection.isConnected) {
  // 当前连接通道的本地观察，并非向对端发起探测
}
```

`reason` 取值：`'requested'`（本端主动调用 `beginDisconnect`）、`'unrequested'`（对端断开、
超距超时、关机或蓝牙栈重置）或 `'ownerClosed'`（本端引擎关闭导致观察结束）。

**扫描时同一设备发出多条广播（重复去重与字段合并）**

即便保持默认的 `allowDuplicates: false`，扫描流依然**可能**为同一物理设备交付多条广播：
引擎会对完全相同、仅 RSSI 变化或字段子集的重复包做去重合并（单会话上限 4,096 台），但仍会放行
`SCAN_RSP` 补全包（如新出现的 `localName`、`serviceData`、`manufacturerData`）、动态载荷信标
或新一轮扫描会话。开启 `allowDuplicates: true` 则会透传每一个射频广播包（适合实时 RSSI 测距）。

业务侧应始终以 **`advertisement.peripheral.key`**（同一 `BlengCentral` 生命周期内稳定）作为
`Map` 主键做 upsert，对可选字段做**非破坏性合并**（保留先前收到的名称/服务数据），并在自动建链前
加互斥锁并停扫，避免后续 `SCAN_RSP` 包触发重复的 `beginConnect()`（`busy`）：

```ts
type DiscoveredPeer = {
  peripheral: BlengPeripheral
  localName?: string
  advertisedServices: string[]
  manufacturerData: BlengManufacturerData[]
  serviceData: BlengServiceData[]
  rssi?: number
  connectable?: boolean
  lastSeenAt: number
}

const peers = new Map<string, DiscoveredPeer>()

function upsertAdvertisement(ad: BlengScanAdvertisement) {
  const key = ad.peripheral.key
  const prev = peers.get(key)
  peers.set(key, {
    peripheral: ad.peripheral,
    localName: ad.localName ?? prev?.localName,
    advertisedServices:
      ad.advertisedServices.length > 0 ? ad.advertisedServices : (prev?.advertisedServices ?? []),
    manufacturerData:
      ad.manufacturerData.length > 0 ? ad.manufacturerData : (prev?.manufacturerData ?? []),
    serviceData: ad.serviceData.length > 0 ? ad.serviceData : (prev?.serviceData ?? []),
    rssi: ad.rssi ?? prev?.rssi,
    connectable: ad.connectable ?? prev?.connectable,
    lastSeenAt: Date.now(),
  })
}
```

**信号不稳定（离远丢失又回来）与对端直接关机**

在 BLE 链路层，设备走远失联与突然拔电关机对宿主机而言现象完全一致：系统蓝牙栈会在协商好的
**Link Supervision Timeout**（通常数秒）到期后上报断连；若对端执行软关机并发送了
`LL_TERMINATE_IND`，宿主机在毫秒级即可感知。两种情况下 BLEngine 三端响应完全一致：

1. **`connection.awaitEnd()`** 结算为 `ended.reason === 'unrequested'`（保留可重读；`ended.failure?.platform`
   附带诊断用平台码，如 Android GATT status `8` 超时 / `19` 对端断开，或 Apple `CBError` `6` / `7` —
   业务分支始终只判断 `reason`，切勿硬编码平台数字）。
2. **该连接上所有活跃的 `BlengSubscription`** 自动以 `{ kind: 'ended', ended: { reason: 'connectionClosed' } }` 干净终止。
3. **所有在途 GATT 读/写/发现操作** 立刻以 `BlengOperationError` 结束而不会永久挂起；旧的
   `BlengConnection` 与 `BlengGattSession` 永久失效。

切勿把拉取流上的 `bleng.timeout` 当作断连（它只说明安静期内无新包）。如需提前预警弱信号，可定期
调用 `connection.beginReadRssi().wait()`。真正收到 `unrequested` 断连后，推荐使用单飞行重连循环 +
指数退避 + `peripheral.beginAutoConnect()`（由系统低功耗等待对端回到范围或重新开机），并在建链后
**重新执行 `beginDiscoverGatt()` 与 `beginSubscription()`**：

```ts
import { isBlengTimeout, run } from '@blengine/react-native'

async function maintainLink(
  peripheral: BlengPeripheral,
  signal: AbortSignal,
  onStatus: (state: 'connected' | 'waiting_for_peer') => void,
) {
  let backoffMs = 1_000
  while (!signal.aborted) {
    // 1. 低功耗等待设备回到范围或重新开机；AbortSignal 触发时提交原生 cancel()
    onStatus('waiting_for_peer')
    const connection = await run(peripheral.beginAutoConnect(), { timeoutMs: 60_000, signal })
    backoffMs = 1_000
    onStatus('connected')

    // 2. 每次新连接必须重新发现 GATT 并重新开启订阅（旧拓扑与旧订阅句柄已失效）
    const session = await run(connection.beginDiscoverGatt(), { timeoutMs: 10_000, signal })
    const notifications = session.services[0].characteristics[0].beginSubscription()
    await notifications.waitUntilEnabled(5_000)

    // 3. 阻塞监听断连（超距超时、对端关机或本端主动断开）
    for (;;) {
      try {
        const ended = await connection.awaitEnd(30_000)
        if (ended.reason !== 'unrequested') return // 主动断开或 ownerClosed，停止重连
        break
      } catch (error) {
        if (!isBlengTimeout(error)) throw error
      }
    }

    // 4. 信号边缘防抖与指数退避，避免频繁重连抖动
    await new Promise((resolve) => setTimeout(resolve, backoffMs))
    backoffMs = Math.min(backoffMs * 2, 30_000)
  }
}
```

若对端长期关机，既可以让 `beginAutoConnect()` 配合 UI 取消按钮（`controller.abort()`）持续等待，
也可以像上面那样设定上限预算（`60_000` ms），捕获 `isBlengTimeout(error)` 后切回手动重连提示。

**被动断连后重新扫描并建链**

```ts
const ended = await connection.awaitEnd(30_000)
if (ended.reason === 'unrequested') {
  const scan = central.beginScan({ serviceUuids: [HEART_RATE] })
  await scan.waitUntilStarted(5_000)
  for (;;) {
    try {
      const next = await scan.nextEvent(10_000)
      if (next.kind === 'ended') break
      await next.advertisement.peripheral.beginConnect().wait(10_000)
      break
    } catch (error) {
      if (isBlengTimeout(error)) continue
      throw error
    }
  }
  await scan.beginStop().wait(10_000)
}
```

**取消不再需要的在途操作**

```ts
const discovery = connection.beginDiscoverGatt()
screenTimeout.then(() => void discovery.cancel()) // 仅提交取消请求，操作仍按原生结果结算
const session = await discovery.wait(30_000)      // 成功或以 code === 'bleng.cancelled' reject
```

或配合 `AbortSignal`：

```ts
const controller = new AbortController()
const session = await run(connection.beginDiscoverGatt(), {
  timeoutMs: 30_000,
  signal: controller.signal,
})
```

**实时观察适配器状态变化**

```ts
let snapshot = await central.initialize()
render(snapshot)

const lane = central.beginAdapterObservation()
for (;;) {
  try {
    const next = await lane.nextEvent(30_000)
    if (next.kind === 'ended') break
    snapshot = next.snapshot
    render(snapshot)
  } catch (error) {
    if (isBlengTimeout(error)) continue // 安静期，状态无变化
    throw error
  }
}
```

**同时管理多条连接**

```ts
const a = await peerA.beginConnect().wait(10_000)
const b = await peerB.beginConnect().wait(10_000)
const sessionA = await a.beginDiscoverGatt().wait(10_000)
const sessionB = await b.beginDiscoverGatt().wait(10_000)
// sessionA 与 sessionB 各自绑定对应连接，互不干扰
```

## 先读这五条规则

| # | 规则 | 实践含义 |
|---|---|---|
| 1 | **`begin*()` 立即提交并返回句柄** | 同步被拒直接抛出 `BlengOperationError`；受理成功直接返回 `BlengOperation<T>` 或拉取流，结果通过 `wait(ms?)` / `nextEvent(ms?)` 异步结算。 |
| 2 | **每次等待都有调用方自己的超时预算** | `timeoutMs` 默认 `DEFAULT_OPERATION_TIMEOUT_MS`（`10_000` ms），按次传入。`bleng.timeout` 只表示本次等待到期，不代表断连或操作失败。 |
| 3 | **受理不等于送达，取消不等于回滚** | 取消返回 `BlengCancelOutcome` 回执；对端可能仍已完成读/写或配对，最终结果仍以原 `wait()` 为准。 |
| 4 | **每条流同时只允许一个挂起 pull** | 并发发起第二次 `nextEvent` 会以 `delivery.pull_busy` reject；多方共享请使用 `shareLane`。 |
| 5 | **平台不支持即显式拒绝** | 无原生等价能力时统一以 `bleng.dispatch_rejected.not_supported` 拒绝，绝不静默伪装。 |

## 模型：三种形态，同一契约

```mermaid
flowchart TD
    central["BlengCentral"]
    adapterLane["BlengAdapterObservation 流"]
    scanLane["BlengScan 流"]
    advertisement["广播事件"]
    connectOp["BlengOperation&lt;BlengConnection&gt;"]
    connection["BlengConnection"]
    session["BlengGattSession"]
    characteristic["BlengGattCharacteristic"]
    notificationsLane["BlengSubscription 流"]

    central -->|beginAdapterObservation| adapterLane
    central -->|beginScan| scanLane
    scanLane -->|nextEvent| advertisement
    advertisement -->|peripheral.beginConnect| connectOp
    connectOp -->|wait| connection
    connection -->|beginDiscoverGatt| session
    session -->|services| characteristic
    characteristic -->|beginSubscription| notificationsLane
```

三种形态：

| 形态 | 代表类型 | 生命周期 | 等待方式 |
|---|---|---|---|
| **单次操作** | `BlengOperation<T>`、`BlengBond` | 终态结果只能消费一次 | `wait(timeoutMs?)` 或 `run(op, { timeoutMs?, signal? })`；遇到 `bleng.timeout` 可对同一操作再次等待 |
| **拉取流** | `BlengScan`、`BlengSubscription`、`BlengAdapterObservation`、`BlengCompanionPresence` | 长生命周期，按 `kind` 区分事件 | `nextEvent(timeoutMs?)` 或 `for await (const e of lane.events())` |
| **保留型终态** | `BlengConnection`、`BlengGattSession` | 连接结束或 GATT 会话失效后，终态可重读 | `awaitEnd(timeoutMs?)` 或 `awaitInvalidated(timeoutMs?)` |

## 能力一览

每个能力句柄均由 Rust（`bleng-ffi`）按 Owner 作用域创建；只读状态与拓扑元数据统一暴露为 `readonly` 属性；所有单次操作统一返回泛型 `BlengOperation<T>`（提供 `wait(timeoutMs?)` 与 `cancel()`），4 条拉取流同时提供标准 `AsyncIterable` 方法 `events(options?)`（可直接 `for await`）：

**会话、适配器与设备清单**

- `BlengCentral` — `createBlengCentral()` / `getBlengCentral()` — `isClosed`、`initialize`、`close`、
  `beginScan`、`beginAdapterObservation`、`beginCompanionPresence`、`beginDeviceQuery`、
  `adoptPeripheral`、`beginAdoptPlatform`
- `BlengAdapterObservation` — `central.beginAdapterObservation()` — `nextEvent`、`events`、`detach`
- `BlengCompanionPresence` — `central.beginCompanionPresence()` — `nextEvent`、`events`、`detach`

**扫描与连接**

- `BlengScan` — `central.beginScan(options?)` — `isScanning`、`waitUntilStarted`、`cancelStart`、
  `nextEvent`、`events`、`beginStop`、`detach`
- `BlengPeripheral` — 扫描广播或 `adopt*()` — `key`、`localName`、`samePeripheral`、`beginConnect`、`beginAutoConnect`
- `BlengConnection` — `peripheral.beginConnect().wait()` — `isConnected`、`localName`、`sameConnection`、`awaitEnd`、
  `beginDiscoverGatt`、`beginDisconnect`、`beginReadRssi`、`beginQueryMtu`、`beginRequestMtu`、
  `beginQueryPhy`、`beginRequestPhy`、
  `beginSetConnectionPriority`、`beginBond`、`beginRemoveBond`、`beginGattCacheRefresh`
- `BlengBond`（继承 `BlengOperation<BlengBondState>`）— `connection.beginBond(pin?)` /
  `beginRemoveBond()` — `wait`、`cancel`、`nextState`

**GATT 与通知订阅**

- `BlengGattSession` — `connection.beginDiscoverGatt().wait()` — `services`、`sameSession`、`awaitInvalidated`
- `BlengGattService` — `session.services` — `uuid`、`kind`、`characteristics`
- `BlengGattCharacteristic` — `service.characteristics` — `uuid`、`properties`、`descriptors`、
  `beginRead`、`beginWrite`、`beginSubscription`
- `BlengGattDescriptor` — `characteristic.descriptors` — `uuid`、`beginRead`、`beginWrite`
- `BlengSubscription` — `characteristic.beginSubscription(mode?)` — `waitUntilEnabled`、`cancelEnable`、
  `nextEvent`、`events`、`beginDisable`、`detach`
- `BlengOperation<T>` — 所有单次 `begin*()` 的统一返回类型 — `wait`、`cancel`

完整导出符号列表见自动生成的
[`abi-freeze-inventory.md`](../../docs/research/abi-freeze/abi-freeze-inventory.md#2-js--规格面)。

## 会话与应用接入

- `createBlengCentral()` → `BlengCentral`（创建全新实例，不访问射频）。
- `getBlengCentral()` / `closeBlengCentral()` — JS 运行时级单例入口与显式释放（`closeBlengCentral()` 返回 `Promise<void>`，清理失败抛 `BlengOperationError`）。
- `central.initialize()` → `Promise<BlengAdapterSnapshot>` — 返回初始快照，失败时 reject
  `BlengOperationError`（库内置 10 秒装配上限）。
- `central.close()` → `Promise<void>` — 退役当前 Owner 并校验原生资源归零；若关闭失败或仍有残留资源则 reject `BlengOperationError`（可通过 `central.isClosed` 区分“逻辑已关闭但清理告警”与“繁忙拒绝、可重试”）。
- 所有 UUID 入参均接受 4/8/32/36 位十六进制并归一化为小写连字符 128-bit 形式。

### React 与 Fast Refresh

```tsx
import { BlengProvider, useBlengCentral } from '@blengine/react-native/react'

<BlengProvider>
  <Screen />
</BlengProvider>
```

`BlengProvider` 将单例缓存在 `globalThis`，因此 React Fast Refresh 不会断开已有连接；组件卸载也不
会关闭蓝牙。完整 JS 重载会建立新运行时并由原生桥接自动退役旧 Owner。

### 在 React 中驱动拉取流

```tsx
import { useEffect, useState } from 'react'
import {
  isBlengTimeout,
  type BlengScan,
  type BlengScanAdvertisement,
} from '@blengine/react-native'
import { useBlengCentral } from '@blengine/react-native/react'

function ScanScreen() {
  const central = useBlengCentral()
  const [found, setFound] = useState<BlengScanAdvertisement[]>([])

  useEffect(() => {
    let active = true
    let scan: BlengScan | undefined

    const loop = async () => {
      try {
        scan = central.beginScan({ serviceUuids: ['180d'] })
        await scan.waitUntilStarted(5_000)

        while (active) {
          try {
            const next = await scan.nextEvent(5_000)
            if (!active) break
            if (next.kind === 'ended') break
            setFound((previous) => [...previous.slice(-63), next.advertisement])
          } catch (error) {
            if (!active) break
            if (isBlengTimeout(error)) continue
            break
          }
        }
      } catch {
        // 处理启动拒绝或致命错误
      }
    }

    void loop()
    return () => {
      active = false
      if (scan) void scan.beginStop().wait(5_000).catch(() => {})
    }
  }, [central])

  return found.length === 0 ? null : /* 渲染列表 */
}
```

## 适配器状态

```ts
const lane = central.beginAdapterObservation()
const next = await lane.nextEvent(30_000) // { kind: 'snapshot', snapshot } | { kind: 'ended', ended }
```

- 这是 `initialize()` 之后唯一报告蓝牙状态与权限变化的通道（支持多个观察者共存，有界 64 条）。
- 超时 reject 为 `BlengOperationError`（`isBlengTimeout(error)`），不会结束观察。
- `ended.reason` 为 `'ownerClosed'` 或 `'detached'`。

## 扫描

```ts
const scan = central.beginScan()
await scan.waitUntilStarted(5_000)
const next = await scan.nextEvent(5_000) // { kind: 'advertisement', advertisement } | { kind: 'ended', ended }
```

- 选项：`serviceUuids`、`namePrefix`、`exactName`、`companyId`、`minRssi`、`manufacturerData`、
  `android`（仅 Android，含 `scanMode`、`phy`、`reportDelayMs`、`legacy`，Apple 传入会以 `not_supported` 拒绝）、`allowDuplicates`（默认 `false`）。
- 数值选项：`beginScan` 在原生编码前要求以下字段为有限整数：`companyId` 和 `manufacturerData.companyId`
  为 `0..65535`，`minRssi` 为 `-32768..32767`，`android.reportDelayMs` 为 `0..4294967295`。
  不符合要求时同步抛出 `BlengOperationError`（`input` / `invalid_scan_options`）。
- Android 批量上报。省略 `android.reportDelayMs` 或设为 `0` 时，扫描结果立即上报。
  BLEngine 原样传递正值。Android 取请求的延迟与 5,000 毫秒中的较大值作为批量上报间隔，
  缓冲区满时可能提前上报。
- 终态原因：`ended.reason` 为 `'requested'`、`'systemSuspended'`、`'failed'`、`'ownerClosed'` 或
  `'overflowed'`（64 条有界 FIFO 溢出仅结束当前观察通道，不停扫）。
- 流式遍历：`for await (const event of scan.events())` 自动跳过 `bleng.timeout`，提前跳出时仅调用 `detach()`（不停扫）。
  如果 `next()` 仍在等待，调用迭代器的 `return()` 会在当前拉取结束后退出，不会在空闲超时后再次轮询。
  每次遍历交付一次终态事件后结束；遇到 `delivery.detached` 则正常结束。并发拉取被拒的迭代器会抛出
  `delivery.pull_busy`，不会分离已有的挂起拉取。
- 显式停扫：`await scan.beginStop().wait(5_000)`；`scan.detach()` 丢弃未读项和迟到批次，不会停扫。

## 连接

```ts
const connection = await advertisement.peripheral.beginConnect().wait(5_000)
const ended = await connection.awaitEnd(10_000) // BlengEnd { reason, failure? }
```

- `peripheral.beginAutoConnect()` 返回 `BlengOperation<BlengConnection>`（等待对端可达后建链，
  不负责链路断开后的自动重连）。
- `connection.beginDisconnect()` 返回 `BlengOperation<void>`（销毁权威，`cancel()` 返回 `'notCancellable'`）。

## 设备清单与采纳

```ts
const devices = await central.beginDeviceQuery('connected', [HEART_RATE]).wait(5_000)
const peripheral = central.adoptPeripheral(devices[0].key)

// 冷启动免扫描重寻址：
const restored = await central.beginAdoptPlatform(savedPlatformId).wait(5_000)
const connection = await restored.beginConnect().wait(10_000)
```

- `beginDeviceQuery(kind, serviceUuids = [])` 支持 `'connected' | 'bonded' | 'companion'`
  （Apple 仅支持带 UUID 的 `'connected'`，其余以 `not_supported` 拒绝），返回 `BlengDeviceInfo[]`
  （`{ key, platformId?, localName?, connected, bonded }`）。
- `adoptPeripheral(key)` 同步返回 `BlengPeripheral`；`beginAdoptPlatform(platformId)` 返回异步
  `BlengOperation<BlengPeripheral>`。

## Companion 伴随在场观察

```ts
const lane = central.beginCompanionPresence()
for await (const next of lane.events()) {
  // { kind: 'presence', present, key, localName? } | { kind: 'ended', ended }
}
```

- 仅 Android 支持（边沿触发的伴随关联在场状态，不等于蓝牙连接）；Apple 抛出 `not_supported`。

## GATT

```ts
const session = await connection.beginDiscoverGatt().wait(10_000)
for (const service of session.services) {
  for (const characteristic of service.characteristics) {
    characteristic.uuid
    characteristic.properties
    characteristic.descriptors
  }
}
```

| 调用 | `wait(timeoutMs?)` 返回值 |
|---|---|
| `connection.beginDiscoverGatt()` | `BlengGattSession` |
| `characteristic.beginRead()` | `Uint8Array` |
| `characteristic.beginWrite(value, 'withResponse' \| 'withoutResponse')` | `void`（非回读证明） |
| `descriptor.beginRead()` | `Uint8Array` |
| `descriptor.beginWrite(value)` | `void`（固定带响应） |
| `connection.beginReadRssi()` | `number`（dBm） |

- 本包**不自动分包**：超过协商写入上限的载荷需由业务层自行切分。
- `session.awaitInvalidated(timeoutMs?: number): Promise<void>` 等待本次发现的 GATT 数据库失效。
  即使连接仍然有效，也可能发生这种情况（例如收到 Service Changed）。若会话已经失效，等待会立即完成。
  与 `connection.awaitEnd()` 一样，默认等待 `10_000` ms。超时会抛出 `BlengOperationError`
  （`bleng.timeout`），之后仍可在同一会话上再次等待。
- 会话失效后，调用 `connection.beginDiscoverGatt().wait()` 获取新会话并重新选择特征。
  使用旧句柄执行 I/O 会收到 `bleng.not_ready.gatt_not_ready`。BLEngine 不会自动重新订阅，
  如需恢复通知，请在新特征上调用 `beginSubscription()`。

## MTU

```ts
const info = await connection.beginQueryMtu().wait(5_000)
const negotiated = await connection.beginRequestMtu(247).wait(5_000)
```

- `mtu` 必须为 `23…517` 范围内的整数。非法值在提交到原生层之前同步抛出
  `BlengOperationError`（`input` / `invalid_mtu`）。
- Android 支持协商与查询，返回 `{ mtu?, maximumWriteWithResponse?, maximumWriteWithoutResponse? }`；Apple 仅在 `beginQueryMtu()` 中返回写入上限
  （`maximumWriteWithResponse` / `maximumWriteWithoutResponse`，`mtu` 为 `undefined`），并对 `beginRequestMtu` 返回 `bleng.dispatch_rejected.not_supported`。

## 连接 PHY

```ts
const current = await connection.beginQueryPhy().wait(5_000)
// { txPhy: 'le1m' | 'le2m' | 'leCoded', rxPhy: 'le1m' | 'le2m' | 'leCoded' }

const updated = await connection
  .beginRequestPhy({
    tx: { le1m: false, le2m: true, leCoded: false },
    rx: { le1m: false, le2m: true, leCoded: false },
    codedOption: 'noPreferred',
  })
  .wait(5_000)
```

- `tx` 与 `rx` 掩码均需至少启用一个 PHY；空掩码会在提交到原生层之前同步抛出
  `BlengOperationError`（`input` / `invalid_phy`）。
- Android 通过串行链路 I/O 队列执行 `readPhy` / `setPreferredPhy` 并返回控制器实际生效的 TX/RX PHY；
  Apple 因 CoreBluetooth 不暴露连接 PHY 接口，两个操作均返回 `bleng.dispatch_rejected.not_supported`。

## 连接优先级

```ts
await connection.beginSetConnectionPriority('high').wait(5_000)
```

- `'balanced' | 'high' | 'lowPower'`；仅 Android 支持，Apple 拒绝为 `not_supported`。

## 配对与绑定

```ts
const bond = connection.beginBond() // 可选 Android 数字 PIN：connection.beginBond('123456')
const step = await bond.nextState(60_000) // { kind: 'state', state, ended } | { kind: 'ended' }
const finalState = await bond.wait(60_000) // 'bonded'

const removedState = await connection.beginRemoveBond().wait(60_000) // 'none'
```

- `BlengBond` 继承 `BlengOperation<BlengBondState>`；Apple 无公开配对 API，返回 `not_supported`。

## GATT 缓存刷新

```ts
await connection.beginGattCacheRefresh().wait(5_000)
```

- 仅 Android 支持，成功后旧 GATT 会话立即作废，需重新 `beginDiscoverGatt()`；Apple 返回 `not_supported`。

## 通知订阅

```ts
const notifications = characteristic.beginSubscription('requireNotification')
const mode = await notifications.waitUntilEnabled(5_000) // 'notification' | 'indication' | undefined

const next = await notifications.nextEvent(5_000) // { kind: 'value', value: Uint8Array } | { kind: 'ended', ended }
await notifications.beginDisable().wait(5_000)    // 停用回执，不是游标拉取
```

- `mode` 默认 `'platformDefault'`；`ended.reason` 可为 `'requested'`、`'connectionClosed'`、
  `'ownerClosed'`、`'overflowed'` 或 `'gattInvalidated'`。
- 仅 **Android API 33+** 支持在通知已稳定启用时对同一特征调用 `beginRead()` 显式读取。
  在旧版 Android 和 Apple 平台上，同一特征的读取与通知互斥。启用或停用通知期间，
  所有平台都会拒绝对该特征的读取，并将写入与启停操作串行执行。Apple 停用后重新发现仍可能
  返回原对象，读取保护继续生效。此时请显式重连并重新发现后再读取，原对象仍可重新订阅。
- `nextEvent()` 每次从原生层最多取 64 项，按序交付，终态在最后一个值之后。各值的字节相互独立。
  一批尚未返回时再次拉取会收到 `delivery.pull_busy`。
- `detach()` 丢弃未读项和迟到批次，不会停用远端订阅。需要停用时另行调用 `beginDisable()`。

## 单次操作、`run()` 与取消

所有单次 `begin*()` 直接返回 `BlengOperation<T>`。`run()` 是建在它之上的薄 `AbortSignal` 适配器，
**不新增任何语义**：它依然通过该操作自身的 `wait()` 结算，且仅在显式调用 `cancel()` 或 `signal`
触发中止时才提交取消请求。丢弃 Promise 不会取消原生在途蓝牙工作。

```ts
import { BlengOperationError, isBlengError, isBlengTimeout, run } from '@blengine/react-native'

// 1. 最常见写法：直接 wait
const value = await characteristic.beginRead().wait(5_000)

// 2. 手动保留取消句柄：
const op = connection.beginDiscoverGatt()
setTimeout(() => void op.cancel(), 3_000)
const session = await op.wait(10_000)

// 3. 绑定 AbortSignal（与 `@blengine/tauri` 完全一致）：
const controller = new AbortController()
const conn = await run(peripheral.beginConnect(), {
  timeoutMs: 10_000,
  signal: controller.signal,
})
```

### 底层实现：`BlengOperation<T>`、`run()` 与返回对象结构（零魔法）

`src/operation.ts` 的 `run()` 先校验超时，再处理信号，即使信号已中止也一样。非法预算不会触发等待，
也不会取消已提交的操作。等待超时后，旧信号不会取消后续重试。以下展示校验后的监听逻辑：

```ts
export async function run<T>(
  operation: BlengOperation<T>,
  options: BlengRunOptions = {},
): Promise<T> {
  const { timeoutMs, signal } = options
  const onAbort = (): void => {
    void operation.cancel().catch(() => {})
  }
  if (signal !== undefined) {
    if (signal.aborted) onAbort()
    else signal.addEventListener('abort', onAbort, { once: true })
  }
  try {
    return await operation.wait(timeoutMs)
  } finally {
    signal?.removeEventListener('abort', onAbort)
  }
}
```

| 对象 | 结构与字段 |
|---|---|
| `BlengOperation<T>` | `{ wait(timeoutMs?: number): Promise<T>, cancel(): Promise<BlengCancelOutcome> }`（默认 `timeoutMs = 10_000`） |
| `BlengBond` | 继承 `BlengOperation<BlengBondState>`，另加 `nextState(timeoutMs?: number): Promise<BlengBondProgress>` |
| `BlengBondProgress` | `{ kind: 'state', state: BlengBondState, ended: boolean } \| { kind: 'ended' }` |
| `BlengScanEvent` | `{ kind: 'advertisement', advertisement: BlengScanAdvertisement } \| { kind: 'ended', ended: BlengEnd }` |
| `BlengSubscriptionEvent` | `{ kind: 'value', value: Uint8Array } \| { kind: 'ended', ended: BlengEnd }` |
| `BlengAdapterEvent` | `{ kind: 'snapshot', snapshot: BlengAdapterSnapshot } \| { kind: 'ended', ended: BlengEnd }` |
| `BlengCompanionPresenceEvent` | `{ kind: 'presence', present: boolean, key: string, localName?: string } \| { kind: 'ended', ended: BlengEnd }` |
| `BlengEnd` | `{ reason: BlengEndReason, failure?: BlengFailureInfo }` |
| `BlengOperationError` | 继承 `Error`，带 `.failure`、`.domain`、`.code`、`.reason`、`.platform`、`.isTimeout` |

### 哪些 `cancel()` 真正有效

每次调用 `cancel()` 都返回 `BlengCancelOutcome`（仅在桥接自身异常时才 reject `BlengOperationError`）：

| `BlengCancelOutcome` | 含义 | 建议处理 |
|---|---|---|
| `'requested'` | 控制器已受理取消请求，操作自身的终态随后到达 | 继续等待 `wait()` 确认最终结局 |
| `'alreadyTerminal'` | 操作早已结束 | 直接读取终态 |
| `'notInFlight'` | 当前无对应在途操作 | 无需进一步动作 |
| `'notCancellable'` | 该操作本身是销毁权威（`beginStop`、`beginDisconnect`、`beginDeviceQuery`） | 等待其自然结算 |
| `'ownerUnavailable'` | Owner 正在关闭 | 等待关机终态 |

```ts
const outcome = await op.cancel()
if (outcome === 'requested') {
  // 取消请求已递交；最终是否被取消仍以 op.wait() 的结算为准
}
```

## 共享一条拉取流

```ts
import { shareLane } from '@blengine/react-native'

const shared = shareLane(scan, {
  timeoutMs: 5_000,
  onError: (err) => console.warn(err),
})
const unsubscribe = shared.subscribe((event) => {
  if (event.kind === 'advertisement') {
    // 按序广播给所有订阅者
  }
})
```

`shareLane` 内部维护单一拉取循环，无监听者时也会持续排空原生队列防止溢出，静默重试 `bleng.timeout`，
向后加入的订阅者重放 `{ kind: 'ended', ended }`，并将非超时异常交给 `onError`。调用 `shared.close()`
可停止拉取循环并调用底层 `lane.detach?.()`（同样不会停止原生扫描或停用远端订阅）。

## 回调风格辅助函数

```ts
import { watchAdapter, watchEnd } from '@blengine/react-native'

render(await central.initialize())
const stopAdapter = watchAdapter(
  central,
  (event) => {
    if (event.kind === 'ended') showEnded(event.ended)
    else render(event.snapshot)
  },
  (error) => showError(error),
)

const stopEnd = watchEnd(
  connection,
  (ended) => showEnded(ended),
  (error) => showError(error),
)
```

两者均返回 `StopWatching`，调用后仅结束本地拉取循环，不会取消任何原生蓝牙操作。

## 失败与错误码

所有被拒绝的提交和失败的等待统一抛出 `BlengOperationError`，内部完整携带 Rust 投影的
`BlengFailureInfo`（`{ domain, code, message, platform? }`）：

- `error.domain`：`'input' | 'submission' | 'operation' | 'observation' | 'delivery' | 'lifecycle'`。
- `error.code`：**唯一适合用于控制流分支的稳定字段**（类型为 `BlengErrorCode`，并提供 `BLENG_ERROR_CODES` 常量表，如 `BLENG_ERROR_CODES.TIMEOUT` / `'bleng.timeout'`）。
- `error.isTimeout`：等同于 `error.code === 'bleng.timeout'`（亦有独立守卫 `isBlengTimeout(error)`）。
- `error.reason` / `failureReason(error)`：按 `code` 查表得到的稳定英文说明，仅用于展示/日志。
- `error.platform`：底层诊断信息 `{ platform, code?, name?, message?, status?, attCode? }`。

### 常见分支错误码

| code | domain | 含义 | 典型处理 |
|---|---|---|---|
| `bleng.timeout` | operation / observation / lifecycle | 调用方等待预算到期 | 非断连；继续拉取或放宽预算 |
| `bleng.cancelled` | operation | 操作已被取消 | 视为本次操作终态 |
| `bleng.operation.adapter_unavailable` | operation | 蓝牙关闭或不可用 | 观察适配器流，恢复后重试 |
| `bleng.operation.permission` | operation | 缺少或被拒权限 | 引导用户授权后重试 |
| `bleng.dispatch_rejected.not_supported` | submission | 平台无对应能力 | 不重试，切换策略 |
| `bleng.dispatch_rejected.invalid_state` | submission | 当前状态不允许 | 修正调用顺序 |
| `bleng.dispatch_rejected.invalid_request` / `invalid_timeout` | submission / input | 参数非法 | 修正调用入参 |
| `bleng.operation_result_consumed` | operation | 原生结果已被领取 | 不要为了再次读取结果而重复提交命令 |
| `central.busy` | lifecycle | 存在并发的 `initialize` / `close` | 待当前调用结束后重试 |
| `delivery.pull_busy` | delivery | 同一条流并发调用了两次 `nextEvent` | 保持单挂起拉取或用 `shareLane` |

## 边界与生命周期

- 每次等待都有显式有界 `timeoutMs`（默认 `10_000` ms，范围 `1..86_400_000` ms），无隐式重试。
- 每条流同时只允许一个挂起拉取；多消费者通过 `shareLane` 共享。
- 取消返回 `BlengCancelOutcome` 回执，绝不回滚蓝牙状态。
- 队列溢出仅终结该观察通道（`ended.reason === 'overflowed'`），不停扫也不关闭会话。
- `central.close()` 不能替代显式的 `beginDisconnect()` / `beginDisable()`；进程死亡不等于资源归零。

## 平台注意事项

- **iOS**：需声明 `NSBluetoothAlwaysUsageDescription`；后台订阅需开启 `UIBackgroundModes: bluetooth-central`。
- **Android**：API 31+ 需声明 `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT`；后台保活需配置 `connectedDevice` 前台服务。
- 构造与 `initialize()` 不弹权限框、不开扫描，可在首屏安全调用。

## 从其他 React Native 蓝牙库迁移

| 维度 | ble-plx / ble-manager / ble-nitro | `@blengine/react-native` |
|---|---|---|
| 扫描结果 | 回调 / EventEmitter | 有界拉取流（`nextEvent`，带 `kind` 标签） |
| 单次命令 | 裸 Promise（无法显式取消） | `BlengOperation<T>`（`wait(ms?)` + `cancel()` + 可选 `run(op, { signal })`） |
| 错误形态 | 散装错误 / 字符串 | 统一 `BlengOperationError`（`domain`、稳定 `code`、`platform?`） |
| 超时预算 | 隐式 | 每次等待显式有界（默认 10 秒） |
| 设备标识 | 字符串 `device.id` | 不透明、绑定 Owner 的能力句柄 `BlengPeripheral` |
| 跨端一致性 | 仅 RN | 与 `flutter_bleng`、`@blengine/tauri` 100% 统一心智模型 |

## 本 API 刻意不包含的内容

不包含隐式本地取消、自动重连或退避策略、隐藏广播缓存、将平台原始设备 ID 当作命令主键、或跨平台伪造模拟。
业务策略留在应用层，由 Rust 引擎严格保障有界资源与诚实的失败分类。
