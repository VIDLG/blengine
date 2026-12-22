# React Native BLE API 竞品代码案例对照

[English](api-competitor-cookbook.md)

本文是 [`api-competitor-comparison.md`](api-competitor-comparison.md) 的场景级代码补充，不再只做
能力矩阵，而是按真实应用任务展示 `react-native-ble-plx`、`react-native-ble-manager`、
`react-native-ble-nitro` 与 BLEngine 的调用形状。

本文比较的是 API 形状和所有权模型，不是射频性能或实机通过证据。

## 版本与证据边界

竞品版本和本地源码来源沿用主对比报告：

- `react-native-ble-plx` 3.5.1
- `react-native-ble-manager` 12.5.3
- `react-native-ble-nitro` 1.15.1
- `@blengine/react-native-bleng`：当前 `ubrn` API；权威签名以 [`API.zh.md`](../../../integrations/react-native-bleng/API.zh.md) 为准。

竞品代码块是对应版本的代表性调用形状，不是完整 App recipe；真正复制到应用前仍应以锁定版本
自己的 TypeScript overload 和平台说明为准。BLEngine 代码块使用当前公开 API。

## 怎么看这组对照

| 关注点 | 竞品常见默认模型 | BLEngine 默认模型 |
|---|---|---|
| Owner | manager 单例或模块级对象 | 显式 `BlengCentral` owner |
| 操作 | `Promise`，可选 transaction id | `begin*()` 返回 `BlengOperation<T>` |
| 取消 | 外部 id，或者很多操作没有统一取消 | 操作自己的 `.cancel()` 回执 |
| 事件 | push callback / RxJS observable | 有界 pull lane；`events()` 只是 JS 辅助层 |
| 身份 | 常见是可复用的 MAC / UUID 字符串 | owner 作用域的不透明能力；持久身份要显式 adopt |
| 失败 | 库错误对象、平台错误或字符串 | 稳定 `BlengOperationError.code` + 类型化平台细节 |
| 完成语义 | Promise resolve 常被当成完成 | submission、wait 结果、资源生命周期和 delivery 分开 |

## 案例 1：扫描、消费一个结果并停止

### `react-native-ble-plx`

```ts
const manager = new BleManager()
const seen = new Map<string, Device>()

manager.startDeviceScan(['180d'], null, (error, device) => {
  if (error) throw error
  if (device) seen.set(device.id, device)
})

// 停止策略由应用自己维护。
setTimeout(() => manager.stopDeviceScan(), 5_000)
```

重点是 manager 驱动扫描、callback/push 交付，应用自己维护停止计时和收集策略。

### `react-native-ble-manager`

```ts
BleManager.start({ showAlert: false })

const discovered = new Promise<Peripheral>((resolve) => {
  const listener = BleManager.onDiscoverPeripheral((peripheral) => {
    listener.remove()
    resolve(peripheral)
  })

  BleManager.scan({ serviceUUIDs: ['180d'], seconds: 5, allowDuplicates: false })
})

const peripheral = await discovered
BleManager.stopScan()
```

### `react-native-ble-nitro`

```ts
import { AndroidScanMode, BleNitro } from 'react-native-ble-nitro'

const ble = BleNitro.instance()
const state = ble.state()

ble.startScan(
  {
    serviceUUIDs: ['180d'],
    rssiThreshold: -80,
    allowDuplicates: false,
    androidScanMode: AndroidScanMode.Balanced,
  },
  (device) => {
    // push callback 形状；由应用决定何时停止。
  },
  (error) => {
    // Android 扫描错误通过 error callback 交付。
  },
)

ble.stopScan()
```

### BLEngine

```ts
const central = createBlengCentral()
const adapter = await central.initialize()

const scan = central.beginScan({ serviceUuids: ['180d'] })
await scan.waitUntilStarted(5_000)

try {
  for (;;) {
    const event = await scan.nextEvent(10_000)
    if (event.kind === 'ended') break
    if (event.kind === 'advertisement') {
      // 以 owner 作用域的不透明 peripheral key 做主键。
      consume(event.advertisement)
      break
    }
  }
} finally {
  await scan.beginStop().wait(5_000)
}
```

**重要语义差异：** `nextEvent()` 超时不会停止 native scan，必须显式停止。lane 有界且同时只
允许一个 pending pull；消费过慢时会得到类型化 overflow 终态，而不是静默丢掉任意数量的事件。

## 案例 2：连接、发现 GATT 并读取

### `react-native-ble-plx`

```ts
const device = await manager.connectToDevice(deviceId, {
  timeout: 10_000,
})
await device.discoverAllServicesAndCharacteristics()

const characteristic = await device.readCharacteristicForService(
  serviceUuid,
  characteristicUuid,
)
const bytes = characteristic.value // 常见 JS 形状为 base64
```

### `react-native-ble-manager`

```ts
await BleManager.connect(peripheralId)
await BleManager.retrieveServices(peripheralId, [serviceUuid])

const result = await BleManager.read(
  peripheralId,
  serviceUuid,
  characteristicUuid,
)
const bytes = result // 库自己的字节表示
```

### `react-native-ble-nitro`

```ts
import { BleNitro } from 'react-native-ble-nitro'

const ble = BleNitro.instance()
const connectedId = await ble.connect(deviceId)
await ble.discoverServices(connectedId)
const value = await ble.readCharacteristic(
  connectedId,
  serviceUuid,
  characteristicUuid,
)
```

### BLEngine

```ts
const connection = await peripheral.beginConnect().wait(10_000)
const session = await connection.beginDiscoverGatt().wait(10_000)
const characteristic = session.services[0].characteristics[0]
const value = await characteristic.beginRead().wait(5_000)
```

**所有权差异：** BLEngine 的 `connection`、`session` 和 `characteristic` 都绑定到精确 owner、
connection generation 和 GATT session。重发现或重连后，旧 characteristic 不能静默复用。竞品的
字符串 ID 则通常需要应用自己记录 discovery generation。

## 案例 3：订阅并消费通知

### `react-native-ble-plx`

```ts
const subscription = device.monitorCharacteristicForService(
  serviceUuid,
  characteristicUuid,
  (error, characteristic) => {
    if (error) throw error
    if (characteristic?.value) consume(base64ToBytes(characteristic.value))
  },
)

// 之后：
subscription.remove()
```

### `react-native-ble-manager`

```ts
await BleManager.startNotification(
  peripheralId,
  serviceUuid,
  characteristicUuid,
)

const listener = BleManager.onDidUpdateValueForCharacteristic(({ value }) => {
  consume(Uint8Array.from(value))
})

// 之后：
await BleManager.stopNotification(peripheralId, serviceUuid, characteristicUuid)
listener.remove()
```

### `react-native-ble-nitro`

```ts
import { BleNitro } from 'react-native-ble-nitro'

const ble = BleNitro.instance()
const subscription = await ble.subscribeToCharacteristic(
  deviceId,
  serviceUuid,
  characteristicUuid,
  (_characteristicId, value) => consume(value),
)

// 之后：
await subscription.remove()
```

### BLEngine

```ts
const subscription = characteristic.beginSubscription('requireNotification')
await subscription.waitUntilEnabled(5_000)

for (;;) {
  try {
    const event = await subscription.nextEvent(10_000)
    if (event.kind === 'ended') break
    consume(event.value)
  } catch (error) {
    if (isBlengTimeout(error)) continue
    throw error
  }
}

await subscription.beginDisable().wait(5_000)
```

BLEngine 不把 push callback 当成 native 真相。`nextEvent()` 是有界 cursor，`events()` 和
`watchSubscription()` 只是这个 cursor 之上的便利包装。这样可以保留背压，并将 overflow 变成
类型化终态，而不是静默丢值。

## 案例 4：取消正在进行的连接或读取

### `react-native-ble-plx`

```ts
const transactionId = `connect-${Date.now()}`
const pending = manager.connectToDevice(deviceId, { transactionId })

cancelButton.onclick = () => {
  manager.cancelTransaction(transactionId)
}

const device = await pending
```

### `react-native-ble-manager`

```ts
// 多数操作只是 Promise，没有统一的、操作自身携带回执的取消模型。
const pending = BleManager.connect(peripheralId)
await pending
```

### `react-native-ble-nitro`

```ts
import { BleNitro } from 'react-native-ble-nitro'

const ble = BleNitro.instance()
const pending = ble.connect(deviceId)
// 取消取决于具体操作/回调表面，并不是全 API 统一的 receipt-bearing operation contract。
await pending
```

### BLEngine

```ts
const operation = peripheral.beginConnect()

cancelButton.onclick = async () => {
  const outcome = await operation.cancel()
  // outcome 是类型化取消结果，但不声称远端 rollback 已完成。
}

const connection = await operation.wait(10_000)
```

绑定 timeout 或 `AbortSignal`：

```ts
const connection = await run(peripheral.beginConnect(), {
  timeoutMs: 10_000,
  signal,
})
```

取消/超时是请求，不是已经回滚 native submission 的证明。operation result、资源生命周期和观察
delivery 仍然是三个独立事实。

## 案例 5：非主动断连与重连

### 竞品常见形状

```ts
try {
  await device.readCharacteristicForService(serviceUuid, characteristicUuid)
} catch (error) {
  // 通常检查库/平台错误，再由应用自己重新连接。
  await manager.connectToDevice(deviceId)
  await manager.discoverAllServicesAndCharacteristics()
}
```

很多库提供断连 callback，但应用仍需要自己判断它是主动断开、对端断开、超时还是 adapter reset。

### BLEngine

```ts
const connection = await peripheral.beginConnect().wait(10_000)
const session = await connection.beginDiscoverGatt().wait(10_000)
const characteristic = session.services[0].characteristics[0]
const endPromise = connection.awaitEnd(30_000)

try {
  await characteristic.beginRead().wait(5_000)
} catch (error) {
  if (!isBlengError(error)) throw error
}

const ended = await endPromise
if (ended.reason === 'unrequested') {
  // 重连产生新的 capability，必须重新发现 GATT/订阅。
  const next = await peripheral.beginAutoConnect().wait(60_000)
  const nextSession = await next.beginDiscoverGatt().wait(10_000)
}
```

`awaitEnd()` 是保留型、可重读的终态。`requested`、`unrequested` 和 `ownerClosed` 不可混用；
旧 connection/GATT capability 会退休，不会静默绑定到新 generation。

## 案例 6：持久设备身份与 adopt

### 竞品常见形状

```ts
// 常见做法：保存平台 MAC/UUID，再交回 manager。
const savedId = await storage.getItem('peer-id')
const device = await manager.connectToDevice(savedId)
```

这种方式方便，但格式正确的 MAC/UUID 也可能未知、过期，或属于其他应用/session；有效性策略通常
由应用自己维护。

### BLEngine

```ts
const inventory = await central.beginDeviceQuery('connected', ['180d']).wait(5_000)
const key = inventory[0]?.key

if (key) {
  // 同步创建 owner 作用域 capability；这里不会提交 native operation。
  const peripheral = central.adoptPeripheral(key)
  const connection = await peripheral.beginConnect().wait(10_000)
}

// 平台身份是显式准入路径：
const adopted = await central.beginAdoptPlatform(platformId).wait(5_000)
```

BLEngine 的普通 capability key 是 owner 作用域且不透明的。平台身份 adoption 是显式、后端校验、
类型化失败的路径，不会把任意字符串变成连接 authority。

## 案例 7：错误处理

### 竞品常见形状

```ts
try {
  await manager.read(peripheralId, serviceUuid, characteristicUuid)
} catch (error) {
  // 可能是 BleError、Error.message、平台数字字段或 timeout exception。
  if (error.errorCode === 'OperationCancelled') {
    // 库特定分支
  }
}
```

### BLEngine

```ts
try {
  await characteristic.beginRead().wait(5_000)
} catch (error) {
  if (isBlengTimeout(error)) {
    // bleng.timeout：调用方等待预算到期，不是链路丢失证明。
  } else if (isBlengError(error)) {
    switch (error.code) {
      case 'bleng.dispatch_rejected.not_supported':
        showUnsupported(error.reason)
        break
      case 'bleng.timeout':
        retryObservationOnly()
        break
      default:
        reportTypedFailure(error.code, error.platformDetails)
    }
  } else {
    throw error
  }
}
```

稳定 `code` 才是控制流字段。`message` 和 `reason` 是展示/诊断字段，平台细节作为附加信息携带，
调用方不需要解析平台字符串。

## 这些案例说明什么

1. BLEngine 不是简单复制 manager 方法；主要差异是 operation/lane/capability 契约：类型化准入、
   有界等待、显式取消、保留型终态与 owner 作用域身份。
2. `ConnectionOptions`、`monitorCharacteristic`、`connectAndDiscover`、`removePeripheral` 等竞品便利，
   可以在 JS 层包装，不需要改变 native ABI，也不应削弱 Rust 所有权模型。
3. 竞品对比目前指出的主要能力差距仍是持久平台身份 + 显式 adopt；当前 API 已有 primitives，策略必须
   继续保持显式。
4. 这些代码案例不是 RF 证据。物理行为请看 managed RF reports 和当前 native/reference fixture 路由规则。

另见：

- [`API.zh.md`](../../../integrations/react-native-bleng/API.zh.md)：当前公开 API；
- [`api-competitor-comparison.md`](api-competitor-comparison.md)：有证据的矩阵与设计结论；
- [`device-identity.md`](../cross-cutting/device-identity.md)：持久身份竞品对比。
