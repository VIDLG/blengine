# React Native BLE API competitor cookbook

[简体中文](api-competitor-cookbook.zh-CN.md)

This document adds **scenario-level code comparisons** to the capability matrix in
[`api-competitor-comparison.md`](api-competitor-comparison.md). It is about API shape and ownership,
not radio performance or device pass/fail evidence.

## Versions and evidence boundary

The competitor shapes below follow the versions and local source references recorded in the comparison
report:

- `react-native-ble-plx` 3.5.1
- `react-native-ble-manager` 12.5.3
- `react-native-ble-nitro` 1.15.1
- `@blengine/react-native-bleng`: current `ubrn` API; use [`API.md`](../../../integrations/react-native-bleng/API.md)
  for the authoritative signatures.

The competitor blocks are representative TypeScript call shapes, not copied application recipes. Check
the exact overloads in the pinned dependency before pasting into an app. The BLEngine blocks are the
current public API shape.

## How to read the comparisons

| Concern | Competitor default | BLEngine default |
|---|---|---|
| Owner | manager singleton / module-global object | explicit `BlengCentral` owner |
| Operation | `Promise` plus optional transaction id | `begin*()` returns `BlengOperation<T>` |
| Cancellation | external id or often unavailable | operation-local `.cancel()` receipt |
| Events | push callback / RxJS observable | bounded pull lane; `events()` is a JS helper |
| Identity | string MAC / UUID is commonly reusable | owner-scoped opaque capability; explicit adopt for persistent identity |
| Failure | library/platform error object or string | stable `BlengOperationError.code` plus typed platform details |
| Completion | Promise resolve often means local API completion | submission, wait result, resource lifetime and delivery stay distinct |

## Case 1 — Scan, consume one result, and stop

### `react-native-ble-plx`

```ts
const manager = new BleManager()

const state = await manager.state()
if (state !== 'PoweredOn') throw new Error(`Bluetooth is ${state}`)

const seen = new Map<string, Device>()

manager.startDeviceScan(['180d'], null, (error, device) => {
  if (error) throw error
  if (device) seen.set(device.id, device)
})

// Application-owned timeout / stop policy.
setTimeout(() => manager.stopDeviceScan(), 5_000)
```

The important comparison is that scanning is manager-driven and callback/push-oriented; the
application owns the stop timer and the collection policy.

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
    // Push callback shape; application decides when to stop.
  },
  (error) => {
    // Android scan errors arrive through the error callback.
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
      // Key by the opaque owner-scoped peripheral key.
      consume(event.advertisement)
      break
    }
  }
} finally {
  await scan.beginStop().wait(5_000)
}
```

**Important semantic difference:** `nextEvent()` timing out does not stop the native scan. The scan
must be explicitly stopped. The lane is bounded and has one pending pull; a slow consumer eventually
gets a typed overflow terminal instead of silently losing an arbitrary number of values.

## Case 2 — Connect, discover GATT, and read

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
const bytes = characteristic.value // base64 in the common JS shape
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
const bytes = result // library-specific byte representation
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

**Ownership difference:** in BLEngine, `connection`, `session`, and `characteristic` are capabilities
bound to the exact owner, connection generation, and GATT session. A stale characteristic cannot be
silently reused after rediscovery or reconnect. Competitor string IDs normally require application
code to remember which discovery generation they came from.

## Case 3 — Subscribe and consume notification values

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

// Later:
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

// Later:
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

// Later:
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

BLEngine deliberately does not make push callbacks the native truth. `nextEvent()` is the bounded
cursor; `events()` and `watchSubscription()` are convenience wrappers above the same cursor. This
preserves backpressure and gives overflow a typed terminal instead of silently dropping values.

## Case 4 — Cancel an in-flight connect or read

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
// Most operations are Promise-based without a uniform operation-local cancellation receipt.
const pending = BleManager.connect(peripheralId)
await pending
```

### `react-native-ble-nitro`

```ts
import { BleNitro } from 'react-native-ble-nitro'

const ble = BleNitro.instance()
const pending = ble.connect(deviceId)
// Cancellation depends on the particular operation/callback surface and is not one uniform
// receipt-bearing operation contract across the API.
await pending
```

### BLEngine

```ts
const operation = peripheral.beginConnect()

cancelButton.onclick = async () => {
  const outcome = await operation.cancel()
  // outcome is a typed cancellation result; it does not claim remote rollback.
}

const connection = await operation.wait(10_000)
```

For a timeout or `AbortSignal`:

```ts
const connection = await run(peripheral.beginConnect(), {
  timeoutMs: 10_000,
  signal,
})
```

The timeout/cancel contract is explicit: cancellation is a request, not a claim that a native
submission was rolled back. The operation result, resource lifetime, and observation delivery remain
separate facts.

## Case 5 — Unexpected link end and reconnect

### Typical competitor shape

```ts
try {
  await device.readCharacteristicForService(serviceUuid, characteristicUuid)
} catch (error) {
  // Usually inspect a library/platform error and start a new connect manually.
  await manager.connectToDevice(deviceId)
  await manager.discoverAllServicesAndCharacteristics()
}
```

Some libraries expose a disconnect callback, but the callback is normally a one-shot push event and
application code must decide whether it was requested, peer-initiated, timeout-related, or caused by
adapter reset.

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
  // Reconnect is a new capability and must rediscover GATT/subscriptions.
  const next = await peripheral.beginAutoConnect().wait(60_000)
  const nextSession = await next.beginDiscoverGatt().wait(10_000)
}
```

`awaitEnd()` is a retained, re-readable terminal. `requested`, `unrequested`, and `ownerClosed` are
not interchangeable. Old connection/GATT capabilities remain retired rather than silently binding to
the new generation.

## Case 6 — Persistent device identity and adopt

### Competitor shape

```ts
// Common pattern: persist a platform MAC/UUID and hand it back to the manager.
const savedId = await storage.getItem('peer-id')
const device = await manager.connectToDevice(savedId)
```

This is convenient, but a syntactically valid MAC/UUID can still be unknown, stale, or owned by a
different application/session. The application usually owns the validity policy.

### BLEngine

```ts
const inventory = await central.beginDeviceQuery('connected', ['180d']).wait(5_000)
const key = inventory[0]?.key

if (key) {
  // Synchronous owner-scoped capability creation; no native operation is submitted here.
  const peripheral = central.adoptPeripheral(key)
  const connection = await peripheral.beginConnect().wait(10_000)
}

// Platform identity is a separate, explicitly admitted path:
const adopted = await central.beginAdoptPlatform(platformId).wait(5_000)
```

BLEngine keeps normal capability keys owner-scoped and opaque. Platform identity adoption is explicit,
backend-validated, and typed-failure based; it does not turn arbitrary strings into connection
authority.

## Case 7 — Error handling

### Competitor shape

```ts
try {
  await manager.read(peripheralId, serviceUuid, characteristicUuid)
} catch (error) {
  // Library-specific: BleError, Error.message, numeric platform fields, or a timeout exception.
  if (error.errorCode === 'OperationCancelled') {
    // library-specific branch
  }
}
```

### BLEngine

```ts
try {
  await characteristic.beginRead().wait(5_000)
} catch (error) {
  if (isBlengTimeout(error)) {
    // `bleng.timeout`: caller wait budget expired; not proof of link loss.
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

The stable `code` is the control-flow field. `message` and `reason` are presentation/diagnostic
fields; platform details are attached without making callers parse platform-specific strings.

## What these examples imply

1. BLEngine is not trying to win by copying every manager method. Its primary difference is the
   operation/lane/capability contract: typed admission, bounded waits, explicit cancellation,
   retained terminals, and owner-scoped identities.
2. Competitor conveniences such as `ConnectionOptions`, `monitorCharacteristic`,
   `connectAndDiscover`, and `removePeripheral` can be added as JS helpers without changing the
   native ABI or weakening the Rust ownership model.
3. The main capability gap identified by the comparison remains persistent platform identity with an
   explicit adopt flow. The current API has the primitives; the policy must stay explicit.
4. These examples do not constitute RF evidence. For physical behavior, use the managed RF reports
   and the current native/reference fixture routing rules.

See also:

- [`API.md`](../../../integrations/react-native-bleng/API.md) — current public API;
- [`api-competitor-comparison.md`](api-competitor-comparison.md) — evidence-backed matrix and
  design conclusions;
- [`device-identity.md`](../cross-cutting/device-identity.md) — persistent identity comparison.
