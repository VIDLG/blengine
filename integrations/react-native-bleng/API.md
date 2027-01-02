# `@blengine/react-native` — API

[English](API.md) · [简体中文](API.zh.md)

Typed BLE Central for React Native. One Rust engine owns every operation; this package is the
ubrn (`uniffi-bindgen-react-native`) JSI bridge to it, sharing the exact same direct-return +
throwing mental model as `flutter_bleng` and `@blengine/tauri`.

> This is the English mirror of [`API.zh.md`](API.zh.md). Both files are pinned by
> `tools/tests/react_native/test_api_docs.py`: a capability missing from either copy fails the
> suite, so neither can rot silently.
>
> This page owns behaviour. For full TypeScript signatures, generate the TypeDoc site with
> `pixi run just react-native::api-site` (see
> [`typedoc-site.md`](../../docs/research/react-native/typedoc-site.md)); it is derived from the specs
> and never hand-edited.

**TL;DR** — three shapes: **operation** (`BlengOperation<T>` with `.wait(timeoutMs?)` & `.cancel()`),
**lane** (a pull stream with `nextEvent(timeoutMs?)`), and **retained end** (`awaitEnd(timeoutMs?)`
or `awaitInvalidated(timeoutMs?)`).
`begin*()` returns the capability directly (or throws `BlengOperationError`); `wait()`/`nextEvent()`
resolves with the clean value/event (or rejects with `BlengOperationError`).

## Contents

- [Quick start](#quick-start)
- [Beyond the quick start](#beyond-the-quick-start)
- [Common tasks](#common-tasks)
- [Five rules worth reading first](#five-rules-worth-reading-first)
- [The model: three shapes, one contract](#the-model-three-shapes-one-contract)
- [Capabilities at a glance](#capabilities-at-a-glance)
- [Session and app wiring](#session-and-app-wiring)
- [Adapter state](#adapter-state)
- [Scan](#scan)
- [Connect](#connect)
- [Device inventory and adopt](#device-inventory-and-adopt)
- [Companion presence](#companion-presence)
- [GATT](#gatt)
- [MTU](#mtu)
- [Connection PHY](#connection-phy)
- [Connection priority](#connection-priority)
- [Bonding](#bonding)
- [GATT cache refresh](#gatt-cache-refresh)
- [Notifications](#notifications)
- [Operations, `run()`, and cancellation](#operations-run-and-cancellation)
- [Sharing one lane](#sharing-one-lane)
- [Push-style helpers](#push-style-helpers)
- [Failures](#failures)
- [Bounds and lifecycle](#bounds-and-lifecycle)
- [Platform notes](#platform-notes)
- [Coming from other React Native BLE libraries](#coming-from-other-react-native-ble-libraries)
- [Not in this API](#not-in-this-api)

## Quick start

Six steps, zero wrapper boilerplate, no hidden state. Each line maps to a section below.

```ts
import { createBlengCentral, isBlengError, isBlengTimeout } from '@blengine/react-native'

const HEART_RATE = '180d' // 16-bit, 32-bit and full 128-bit UUIDs are all accepted

// 1. Construct. Cheap: no radio access, no permission prompt.
const central = createBlengCentral()

try {
  // 2. Snapshot the adapter: state + authorizations, even when the radio is off.
  const adapter = await central.initialize()

  // 3. Scan. `beginScan` returns a live scan lane. Your pull timeout never stops
  //    the native scan, so stop explicitly once done.
  const scan = central.beginScan({ serviceUuids: [HEART_RATE] })
  await scan.waitUntilStarted(5_000)
  const event = await scan.nextEvent(10_000)
  await scan.beginStop().wait(5_000)

  if (event.kind === 'advertisement') {
    // 4. Connect. `beginConnect` returns `BlengOperation<BlengConnection>`.
    const connection = await event.advertisement.peripheral.beginConnect().wait(10_000)

    // 5. Discover GATT and read a characteristic.
    const session = await connection.beginDiscoverGatt().wait(10_000)
    const characteristic = session.services[0].characteristics[0]
    const value = await characteristic.beginRead().wait(5_000) // Uint8Array

    // 6. Subscribe and pull values.
    const notifications = characteristic.beginSubscription('requireNotification')
    await notifications.waitUntilEnabled(5_000)
    const first = await notifications.nextEvent(10_000) // { kind: 'value', value } | { kind: 'ended', ended }
    if (first.kind === 'value') console.log(first.value)
    await notifications.beginDisable().wait(5_000)

    // Cleanup is explicit and independent of closing the central.
    await connection.beginDisconnect().wait(5_000)
  }
} catch (error) {
  if (isBlengTimeout(error)) {
    // Caller wait budget expired — not a link failure.
  } else if (isBlengError(error)) {
    // Branch strictly on `error.code`, never on `error.message`.
    console.warn(error.code, error.reason)
  }
} finally {
  await central.close()
}
```

When you also want to bind an `AbortSignal`, pass the operation to `run(op, { timeoutMs, signal })`
— see [Operations, `run()`, and cancellation](#operations-run-and-cancellation).

## Beyond the quick start

| flow | what the quick start does not show | read |
|---|---|---|
| Adapter readiness and permissions | `initialize()` resolves even with the radio off or access denied. Check `snapshot.state` and both authorizations; a later scan/connect rejects with `adapter_unavailable` or `permission`. | [Adapter state](#adapter-state) |
| Adapter changes | The radio can change after initialize (including `'resetting'`). `beginAdapterObservation()` streams `{ kind: 'snapshot' }` / `{ kind: 'ended' }`. | [Adapter state](#adapter-state) |
| Connection end and reconnect | A link can end unrequested. `connection.awaitEnd(ms?)` is retained and re-readable; `connection.isConnected` is this lane's observation; `beginAutoConnect()` asks for a standing link (both platforms; neither reconnects after a link ends). | [Connect](#connect) |
| Writing and descriptors | Use `beginWrite(value, writeType)` and a descriptor's own `beginRead()` / `beginWrite(value)`. | [GATT](#gatt) |
| Notifications | `beginSubscription(mode?)` returns a pull lane; pull with `nextEvent(ms?)` or iterate with `for await (const e of lane.events())`, and stop with `beginDisable().wait(ms?)`. | [Notifications](#notifications) |
| Failure handling | All refusals and async failures raise `BlengOperationError`. Branch on `error.code` (or `isBlengError` / `isBlengTimeout`); never parse `message`. | [Failures](#failures) |
| Cancellation and deadlines | `op.cancel()` returns a `BlengCancelOutcome` receipt. `run(op, { timeoutMs?, signal? })` forwards abort to `cancel()` but settles from `wait()`. | [Which `cancel()` is real](#which-cancel-is-real) |
| Sharing one lane | A lane allows one pending pull. Several consumers use `shareLane` instead of racing two pulls. | [Sharing one lane](#sharing-one-lane) |
| Push-style helpers | `watchAdapter` / `watchEnd` are JavaScript loops over the existing pulls, for one consumer that wants a callback. | [Push-style helpers](#push-style-helpers) |
| App wiring | `getBlengCentral()` / `closeBlengCentral()` / `BlengProvider` / `useBlengCentral()`; mount/unmount never starts or closes BLE, and Fast Refresh keeps the owner. | [Session and app wiring](#session-and-app-wiring) |
| MTU, priority, bond, cache refresh | Android supports MTU request, connection priority, bonding, and cache refresh; Apple refuses unsupported controls with `bleng.dispatch_rejected.not_supported`. | [MTU](#mtu), [Bonding](#bonding) |
| Inventories and adoption | `beginDeviceQuery(kind, serviceUuids?)` is a read-only inventory; `adoptPeripheral(key)` and `beginAdoptPlatform(platformId)` re-address peers without scanning. | [Device inventory and adopt](#device-inventory-and-adopt) |
| Companion presence | Android-only: `beginCompanionPresence()` streams `{ kind: 'presence' }` / `{ kind: 'ended' }`; Apple refuses with `not_supported`. | [Companion presence](#companion-presence) |

## Common tasks

Copy these; each one has a scene plan in `tests/scenes/` that every lane executes.

**Keep listening to notifications**

```ts
const notifications = characteristic.beginSubscription('requireNotification')
await notifications.waitUntilEnabled(5_000)

for (;;) {
  try {
    const next = await notifications.nextEvent(10_000)
    if (next.kind === 'ended') break // normal terminal (requested / connectionClosed / overflowed / …)
    render(next.value)
  } catch (error) {
    if (isBlengTimeout(error)) continue // peer is quiet; keep waiting
    throw error
  }
}

await notifications.beginDisable().wait(5_000)
```

The loop **is** the listener: there is no callback registration and no queue of your own — the
native lane is already bounded, `isBlengTimeout(error)` (`bleng.timeout`) means "nothing yet", and
`ended.reason === 'overflowed'` means "you fell behind". One lane still has one consumer; when
several components need the same values, share it with `shareLane`.

**Notice a link that ended without you**

```ts
try {
  const ended = await connection.awaitEnd(30_000) // retained: readable more than once
  if (ended.reason === 'unrequested') {
    showLostLink(connection, ended.failure)
  }
} catch (error) {
  if (!isBlengTimeout(error)) throw error
}
if (!connection.isConnected) {
  // this lane's observation, not a fresh probe of the peer
}
```

`reason` is `'requested'` (this capability submitted the disconnect), `'unrequested'` (peer, stack,
or adapter reset), or `'ownerClosed'` (observation ended because the engine retired — not a claim
that the link is down).

**Deduplicate repeated scan advertisements from the same device**

Even with the default `allowDuplicates: false`, the scan lane can legitimately deliver more than one
advertisement for the same physical peer: the engine coalesces identical, RSSI-only, and subset
repeats (up to 4,096 seen peers per session), while still forwarding `SCAN_RSP` enrichments (such as
a newly observed `localName`, `serviceData`, or `manufacturerData`), dynamic beacon payloads, or
observations from a new scan session. With `allowDuplicates: true`, every radio packet is delivered
(useful for live RSSI meters or dynamic beacons).

Always key your device table by `advertisement.peripheral.key` (stable across the lifetime of one
`BlengCentral`) rather than `localName`, merge newly populated fields non-destructively, and guard
auto-connect so a follow-up `SCAN_RSP` packet does not submit a second concurrent `beginConnect()`:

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

If you auto-connect upon finding a target peer, set a guard flag and call `await scan.beginStop().wait(5_000)`
before submitting `beginConnect()` so a follow-up packet for the same peer cannot trigger a duplicate
connect (`busy`).

**Unstable signal (out of range & back) and peer power-off**

At the BLE Link Layer, moving out of range and pulling power (hard power-off) look identical to the
host: the OS stack waits until the negotiated **Link Supervision Timeout** (typically a few seconds)
expires before reporting the drop. A graceful software power-off sends `LL_TERMINATE_IND` and drops
within milliseconds. In both cases, BLEngine reacts across all three host surfaces consistently:

1. **`connection.awaitEnd()`** settles with `ended.reason === 'unrequested'` (retained and
   re-readable; `ended.failure?.platform` carries diagnostic OS codes such as Android GATT status
   `8` timeout / `19` peer terminate or Apple `CBError` `6` / `7` — always branch on `reason`, never
   on numeric platform codes).
2. **Every active `BlengSubscription`** ends cleanly with `{ kind: 'ended', ended: { reason: 'connectionClosed' } }`.
3. **In-flight GATT reads, writes, or discoveries** reject with `BlengOperationError` instead of
   hanging, and the old `BlengConnection` + `BlengGattSession` become permanently unusable.

Keep `bleng.timeout` distinct from link loss: a `nextEvent()` timeout only means the peer sent no
data during your poll window. To warn about weak signal early, poll `connection.beginReadRssi().wait()`
explicitly. When the link actually drops (`unrequested`), use a single-flight reconnect loop with
exponential backoff and `peripheral.beginAutoConnect()` (letting the OS wait in low power until the
peer walks back into range or powers back on), and **always re-run `beginDiscoverGatt()` and
`beginSubscription()`** on the new connection:

```ts
import { isBlengTimeout, run } from '@blengine/react-native'

async function maintainLink(
  peripheral: BlengPeripheral,
  signal: AbortSignal,
  onStatus: (state: 'connected' | 'waiting_for_peer') => void,
) {
  let backoffMs = 1_000
  while (!signal.aborted) {
    // 1. Wait for the peer to return in range or power back on; AbortSignal submits native cancel().
    onStatus('waiting_for_peer')
    const connection = await run(peripheral.beginAutoConnect(), { timeoutMs: 60_000, signal })
    backoffMs = 1_000
    onStatus('connected')

    // 2. Always build a fresh GATT topology and re-enable subscriptions on the new connection.
    const session = await run(connection.beginDiscoverGatt(), { timeoutMs: 10_000, signal })
    const notifications = session.services[0].characteristics[0].beginSubscription()
    await notifications.waitUntilEnabled(5_000)

    // 3. Observe until the link drops (supervision timeout, power-off, or local disconnect).
    for (;;) {
      try {
        const ended = await connection.awaitEnd(30_000)
        if (ended.reason !== 'unrequested') return // requested disconnect or ownerClosed
        break
      } catch (error) {
        if (!isBlengTimeout(error)) throw error
      }
    }

    // 4. Debounce/backoff before the next auto-connect to avoid thrashing at signal edge.
    await new Promise((resolve) => setTimeout(resolve, backoffMs))
    backoffMs = Math.min(backoffMs * 2, 30_000)
  }
}
```

If the peer stays powered off, either let `beginAutoConnect()` wait with a UI Cancel button wired to
`controller.abort()`, or enforce an upper deadline (such as `60_000` ms above) and fall back to
manual reconnect when `isBlengTimeout(error)` triggers.

**Reconnect after a passive loss**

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

**Cancel an operation you may no longer need**

```ts
const discovery = connection.beginDiscoverGatt()
screenTimeout.then(() => void discovery.cancel()) // a request; the operation still settles
const session = await discovery.wait(30_000)      // success, or rejects with code === 'bleng.cancelled'
```

Or bind an `AbortSignal`:

```ts
const controller = new AbortController()
const session = await run(connection.beginDiscoverGatt(), {
  timeoutMs: 30_000,
  signal: controller.signal,
})
```

Only operations the platform can withdraw accept a cancel; the rest resolve with `'notCancellable'`
and settle normally.

**Watch the adapter in real time**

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
    if (isBlengTimeout(error)) continue // idle; the radio said nothing
    throw error
  }
}
```

**Two links at once**

```ts
const a = await peerA.beginConnect().wait(10_000)
const b = await peerB.beginConnect().wait(10_000)
const sessionA = await a.beginDiscoverGatt().wait(10_000)
const sessionB = await b.beginDiscoverGatt().wait(10_000)
// `sessionA.services[0]` belongs to A only; reads name their own characteristic capability.
```

## Five rules worth reading first

| # | rule | what it means in practice |
|---|---|---|
| 1 | **`begin*()` submits immediately and returns a handle** | A refused submission throws `BlengOperationError` synchronously; an accepted submission returns a `BlengOperation<T>` or lane whose `wait(ms?)` / `nextEvent(ms?)` settles asynchronously. |
| 2 | **Every wait has *your* deadline** | `timeoutMs` defaults to `DEFAULT_OPERATION_TIMEOUT_MS` (`10_000` ms) and can be passed per call. `bleng.timeout` says your bound expired — never that the link is down or the peer is gone. |
| 3 | **A receipt is not delivery; a cancel is not rollback** | "Accepted" means the platform took the request. `cancel()` returns a `BlengCancelOutcome` receipt — the peer may still finish the write, read, or pairing. |
| 4 | **One pending pull per lane** | A second concurrent `nextEvent` rejects with `delivery.pull_busy`. Several consumers share one lane through `shareLane`. |
| 5 | **Unsupported is a typed refusal** | When a platform has no equivalent, the call throws/rejects with `bleng.dispatch_rejected.not_supported`. It is never emulated or silently ignored. |

## The model: three shapes, one contract

```mermaid
flowchart TD
    central["BlengCentral"]
    adapterLane["BlengAdapterObservation lane"]
    scanLane["BlengScan lane"]
    advertisement["advertisement"]
    connectOp["BlengOperation&lt;BlengConnection&gt;"]
    connection["BlengConnection"]
    session["BlengGattSession"]
    characteristic["BlengGattCharacteristic"]
    notificationsLane["BlengSubscription lane"]

    central -->|beginAdapterObservation| adapterLane
    central -->|beginScan| scanLane
    scanLane -->|nextEvent| advertisement
    advertisement -->|peripheral.beginConnect| connectOp
    connectOp -->|wait| connection
    connection -->|beginDiscoverGatt| session
    session -->|services| characteristic
    characteristic -->|beginSubscription| notificationsLane
```

Three shapes, and only three:

| shape | examples | lifetime | how you wait |
|---|---|---|---|
| **operation** | `BlengOperation<T>`, `BlengBond` | one terminal result | `wait(timeoutMs?)` or `run(op, { timeoutMs?, signal? })`; retry the same operation after `bleng.timeout` |
| **lane** | `BlengScan`, `BlengSubscription`, `BlengAdapterObservation`, `BlengCompanionPresence` | long-lived, streams discriminated `kind` events | `nextEvent(timeoutMs?)` or `for await (const e of lane.events())` |
| **retained end** | `BlengConnection`, `BlengGattSession` | Link end or GATT invalidation stays readable | `awaitEnd(timeoutMs?)` or `awaitInvalidated(timeoutMs?)` |

## Capabilities at a glance

Each capability is an owner-scoped handle backed by Rust (`bleng-ffi`). Every single-shot
`begin*()` returns `BlengOperation<T>` with `wait(timeoutMs?)` and `cancel()`. Read-only facts are
plain `readonly` properties, and all four pull lanes also expose `events(options?)` as a standard
`AsyncIterable` for `for await` loops.

**Session, adapter and inventory**

- `BlengCentral` — `createBlengCentral()` / `getBlengCentral()` — `isClosed`, `initialize`, `close`,
  `beginScan`, `beginAdapterObservation`, `beginCompanionPresence`, `beginDeviceQuery`,
  `adoptPeripheral`, `beginAdoptPlatform`
- `BlengAdapterObservation` — `central.beginAdapterObservation()` — `nextEvent`, `events`, `detach`
- `BlengCompanionPresence` — `central.beginCompanionPresence()` — `nextEvent`, `events`, `detach`

**Scanning and connecting**

- `BlengScan` — `central.beginScan(options?)` — `isScanning`, `waitUntilStarted`, `cancelStart`,
  `nextEvent`, `events`, `beginStop`, `detach`
- `BlengPeripheral` — a scan advertisement or `adopt*()` — `key`, `localName`, `samePeripheral`,
  `beginConnect`, `beginAutoConnect`
- `BlengConnection` — `peripheral.beginConnect().wait()` — `isConnected`, `localName`,
  `sameConnection`, `awaitEnd`, `beginDiscoverGatt`, `beginDisconnect`, `beginReadRssi`,
  `beginQueryMtu`, `beginRequestMtu`, `beginQueryPhy`, `beginRequestPhy`,
  `beginSetConnectionPriority`, `beginBond`, `beginRemoveBond`,
  `beginGattCacheRefresh`
- `BlengBond` (`extends BlengOperation<BlengBondState>`) — `connection.beginBond(pin?)` /
  `beginRemoveBond()` — `wait`, `cancel`, `nextState`

**GATT & Subscriptions**

- `BlengGattSession` — `connection.beginDiscoverGatt().wait()` — `services`, `sameSession`, `awaitInvalidated`
- `BlengGattService` — `session.services` — `uuid`, `kind`, `characteristics`
- `BlengGattCharacteristic` — `service.characteristics` — `uuid`, `properties`, `descriptors`,
  `beginRead`, `beginWrite`, `beginSubscription`
- `BlengGattDescriptor` — `characteristic.descriptors` — `uuid`, `beginRead`, `beginWrite`
- `BlengSubscription` — `characteristic.beginSubscription(mode?)` — `waitUntilEnabled`,
  `cancelEnable`, `nextEvent`, `events`, `beginDisable`, `detach`
- `BlengOperation<T>` — returned by every single-shot `begin*()` — `wait`, `cancel`

The full list of exported types is the generated
[`abi-freeze-inventory.md`](../../docs/research/abi-freeze/abi-freeze-inventory.md#2-js--规格面).

## Session and app wiring

**Construct and look up**

- `createBlengCentral()` → `BlengCentral` — always constructs a **new** central; construction does
  not initialize BLE.
- `getBlengCentral()` → the one central for this JS runtime — the normal app entry point.
- `closeBlengCentral()` → `Promise<void>` — closes that runtime central explicitly (rejects with
  `BlengOperationError` on retirement/cleanup failure).

**Lifecycle**

- `central.initialize()` → `Promise<BlengAdapterSnapshot>` — resolves with
  `{ state, scanAuthorization, connectionAuthorization, name? }` even when the radio is off or
  access is denied; rejects with `BlengOperationError` on startup/assembly failure.
- `central.close()` → `Promise<void>` — retires the owner and verifies native resource-zero
  cleanup, rejecting with `BlengOperationError` if retirement fails or resources remain after
  closure (`central.isClosed` reports whether logical closure completed).

**Submissions**

- `central.beginScan(options?)` → `BlengScan`
- `central.beginDeviceQuery(kind, serviceUuids?)` → `BlengOperation<BlengDeviceInfo[]>`
- `central.beginCompanionPresence()` → `BlengCompanionPresence`
- `central.adoptPeripheral(key)` → `BlengPeripheral`
- `central.beginAdoptPlatform(platformId)` → `BlengOperation<BlengPeripheral>`

`state` is `'unknown' | 'unavailable' | 'poweredOff' | 'poweredOn' | 'resetting'`; authorization is
`'notRequired' | 'notDetermined' | 'denied' | 'restricted' | 'authorized'`.

`initialize()` is bounded by the library (currently 10 s of owner assembly). A bound hit rejects
with `BlengOperationError` (`domain: 'lifecycle'`, `code: 'bleng.timeout'`); native work may still
be running, so `close()` is the only meaningful next step.

All UUID inputs accept 4, 8, 32 or 36 hexadecimal characters (with or without hyphens) and are
canonicalized to lowercase hyphenated 128-bit form.

### React and Fast Refresh

```tsx
import { BlengProvider, useBlengCentral } from '@blengine/react-native/react'

<BlengProvider>
  <Screen />
</BlengProvider>

function Screen() {
  const central = useBlengCentral()
  // ...
}
```

- `BlengProvider` resolves the runtime central unless you pass an explicit `central`.
- The slot lives on `globalThis`, so **React Fast Refresh keeps the same central and live
  capabilities**.
- A full reload or process restart creates a new JS runtime; native retires the previous owner.
- Mounting/unmounting `BlengProvider` never starts or closes BLE. Closing is explicit:
  `closeBlengCentral()`.

### Driving a lane from React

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
            if (isBlengTimeout(error)) continue // idle; not an end
            break
          }
        }
      } catch {
        // Handle refused start or fatal lane error in your UI state.
      }
    }

    void loop()
    return () => {
      active = false
      if (scan) void scan.beginStop().wait(5_000).catch(() => {})
    }
  }, [central])

  return found.length === 0 ? null : /* render found */
}
```

## Adapter state

```ts
const lane = central.beginAdapterObservation()
const next = await lane.nextEvent(30_000) // { kind: 'snapshot', snapshot } | { kind: 'ended', ended }
```

- This is the **only** surface that reports a radio change after `initialize()`.
- A timeout rejects with `BlengOperationError` (`isBlengTimeout(error) === true`); it neither ends
  observation nor says anything about the radio.
- `ended.reason` is `'ownerClosed'` or `'detached'`.
- Several observers on one central coexist (bounded 64-item buffer; overflow fails closed).

## Scan

```ts
const scan = central.beginScan()
await scan.waitUntilStarted(5_000)
const next = await scan.nextEvent(5_000) // { kind: 'advertisement', advertisement } | { kind: 'ended', ended }
```

- **Options.** `serviceUuids`, `namePrefix`, `exactName`, `companyId`, `minRssi`,
  `manufacturerData` (`{ companyId, data, mask? }`), `android` (`scanMode`, `phy`, `reportDelayMs`,
  `legacy`), and `allowDuplicates` (default `false`). Apple refuses scans that set `android` with
  `bleng.dispatch_rejected.not_supported`.
- **Numeric options.** Before native encoding, `beginScan` requires finite integers: `companyId` and
  `manufacturerData.companyId` in `0..65535`, `minRssi` in `-32768..32767`, and `android.reportDelayMs`
  in `0..4294967295`. Violations throw `BlengOperationError` synchronously (`input` / `invalid_scan_options`).
- **Android scan batching.** Omit `android.reportDelayMs` or set it to `0` for immediate delivery.
  BLEngine forwards positive values unchanged. Android batches results for the longer of the requested
  delay and 5,000 ms, but may deliver them sooner if its buffers fill.
- **Events.** `nextEvent(timeoutMs?)` resolves to `{ kind: 'advertisement', advertisement }` or
  `{ kind: 'ended', ended }`, or rejects with `BlengOperationError` on timeout/fault.
  For ergonomic iteration, `for await (const event of scan.events())` transparently skips
  `bleng.timeout` and calls `detach()` on early exit (without stopping the radio scan).
  Calling the iterator’s `return()` during a pending `next()` exits once that pull settles, with no further idle retries.
  Each iteration yields the terminal event once, then finishes. `delivery.detached` ends iteration
  quietly. A competing iterator reports `delivery.pull_busy` without detaching the pending pull.
  `ended.reason` is `'requested'`, `'systemSuspended'`, `'failed'`, `'ownerClosed'`, or
  `'overflowed'`.
- **Identity.** `peripheral.key` is an opaque, owner-scoped key stable across advertisements of
  the same peer (`peripheral.samePeripheral(other)` checks native identity).
- **State and control.** `scan.isScanning` reflects this lane's confirmed start; `scan.beginStop()`
  returns `BlengOperation<void>`; `scan.cancelStart()` returns `Promise<BlengCancelOutcome>`;
  `scan.detach()` discards unread items and late batches without stopping the radio scan.
- **One pending pull.** A concurrent `nextEvent` rejects with `delivery.pull_busy`. Buffer is 64
  events FIFO; overflow ends the lane with `ended.reason === 'overflowed'`.

## Connect

```ts
const connection = await advertisement.peripheral.beginConnect().wait(5_000)
const ended = await connection.awaitEnd(10_000) // BlengEnd { reason, failure? } — retained
```

- `awaitEnd(timeoutMs?)` resolves with `BlengEnd` (`reason`: `'requested' | 'unrequested' | 'ownerClosed'`,
  optional `failure`), or rejects with `BlengOperationError` on timeout/fault.
- `connection.isConnected` reflects this connection lane's observation (not a probe).
- `connection.localName` returns the self-reported advertisement name carried by the peripheral.
- `connection.sameConnection(other)` checks whether two handles refer to the same native connection
  generation.
- `peripheral.beginAutoConnect()` returns `BlengOperation<BlengConnection>` (standing connect on
  both Android and iOS; neither reconnects after an established link ends).
- `connection.beginDisconnect()` returns `BlengOperation<void>` (teardown authority;
  `cancel()` resolves `'notCancellable'`).

## Device inventory and adopt

```ts
const devices = await central.beginDeviceQuery('connected', [HEART_RATE]).wait(5_000)
const peripheral = central.adoptPeripheral(devices[0].key)

// Persistent-identity path (no scan required):
const restored = await central.beginAdoptPlatform(savedPlatformId).wait(5_000)
const connection = await restored.beginConnect().wait(10_000)
```

- `beginDeviceQuery(kind, serviceUuids = [])` queries `'connected' | 'bonded' | 'companion'`
  (Android supports all three; Apple supports `'connected'` with at least one service UUID and
  refuses `'bonded'`/`'companion'` with `bleng.dispatch_rejected.not_supported`).
- Each `BlengDeviceInfo` carries `{ key, platformId?, localName?, connected, bonded }`.
- `adoptPeripheral(key)` synchronously mints a `BlengPeripheral` for an owner-scoped key (throws
  `BlengOperationError` on refusal).
- `beginAdoptPlatform(platformId)` returns `BlengOperation<BlengPeripheral>` that resolves
  asynchronously through the platform (rejects with `not_found` when unknown or `not_supported` when
  unsupported).

## Companion presence

```ts
const lane = central.beginCompanionPresence()
for await (const next of lane.events()) {
  // { kind: 'presence', present, key, localName? } | { kind: 'ended', ended }
}
```

- Android-only edge-triggered transitions for opted-in associated peers (`present` is an association
  fact, never a link). Apple throws `bleng.dispatch_rejected.not_supported`.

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

| call | `wait(timeoutMs?)` resolves to |
|---|---|
| `connection.beginDiscoverGatt()` | `BlengGattSession` |
| `characteristic.beginRead()` | `Uint8Array` |
| `characteristic.beginWrite(value, 'withResponse' \| 'withoutResponse')` | `void` (not a read-back) |
| `descriptor.beginRead()` | `Uint8Array` |
| `descriptor.beginWrite(value)` | `void` (always with response) |
| `connection.beginReadRssi()` | `number` (dBm; `0` and negatives are real readings) |

- The API **does not chunk**: split payloads larger than the negotiated write limit yourself.
- `session.awaitInvalidated(timeoutMs?: number): Promise<void>` resolves when this discovered GATT
  database becomes invalid, even if the link stays connected (for example, after Service Changed).
  If it is already invalid, the wait resolves immediately. As with `connection.awaitEnd()`, the
  default is `10_000` ms. A timeout rejects with `BlengOperationError` (`bleng.timeout`). You can
  wait again on the same session.
- After invalidation, use `connection.beginDiscoverGatt().wait()` to get a fresh session and select
  the characteristics again. Stale handles reject I/O with `bleng.not_ready.gatt_not_ready`.
  BLEngine does not automatically resubscribe. Call `beginSubscription()` on the new characteristic
  to resume notifications.

## MTU

```ts
const info = await connection.beginQueryMtu().wait(5_000)
// { mtu?, maximumWriteWithResponse?, maximumWriteWithoutResponse? }

const negotiated = await connection.beginRequestMtu(247).wait(5_000)
```

- `mtu` must be an integer in `23…517`. Invalid values throw `BlengOperationError`
  (`input` / `invalid_mtu`) synchronously before native submission.
- Android reports negotiated MTU and payload limits; Apple reports only
  write limits (`mtu` is `undefined`) and refuses `beginRequestMtu` with
  `bleng.dispatch_rejected.not_supported`.

## Connection PHY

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

- Both `tx` and `rx` masks must enable at least one PHY; empty masks throw
  `BlengOperationError` (`input` / `invalid_phy`) synchronously before native submission.
- Android executes `readPhy` / `setPreferredPhy` on the serialized link I/O lane and returns the
  active TX/RX PHY reported by the controller. Apple refuses both calls with
  `bleng.dispatch_rejected.not_supported` because CoreBluetooth does not expose connection PHY APIs.

## Connection priority

```ts
await connection.beginSetConnectionPriority('high').wait(5_000)
```

- `'balanced' | 'high' | 'lowPower'`. Android applies via `requestConnectionPriority`; Apple refuses
  with `bleng.dispatch_rejected.not_supported`.

## Bonding

```ts
const bond = connection.beginBond() // optional Android numeric PIN: connection.beginBond('123456')
const step = await bond.nextState(60_000) // { kind: 'state', state: BlengBondState, ended: boolean } | { kind: 'ended' }
const finalState = await bond.wait(60_000) // 'bonded'

const removedState = await connection.beginRemoveBond().wait(60_000) // 'none'
```

- `BlengBond extends BlengOperation<BlengBondState>`. Android initiates/removes bonds; Apple refuses
  with `bleng.dispatch_rejected.not_supported`.

## GATT cache refresh

```ts
await connection.beginGattCacheRefresh().wait(5_000)
```

- Android invalidates the platform GATT cache and retires earlier sessions on this connection
  (rediscover before further I/O); Apple refuses with `bleng.dispatch_rejected.not_supported`.

## Notifications

```ts
const notifications = characteristic.beginSubscription('requireNotification')
const mode = await notifications.waitUntilEnabled(5_000) // 'notification' | 'indication' | undefined

const next = await notifications.nextEvent(5_000) // { kind: 'value', value: Uint8Array } | { kind: 'ended', ended }
await notifications.beginDisable().wait(5_000)    // disable receipt, not a cursor pull
```

- `mode` defaults to `'platformDefault'` (`'platformDefault' | 'requireNotification' | 'requireIndication'`).
- `ended.reason` is `'requested'`, `'connectionClosed'`, `'ownerClosed'`, `'overflowed'`, or
  `'gattInvalidated'`.
- Only **Android API 33+** supports an explicit `beginRead()` on the same characteristic while
  notifications are stably enabled. On older Android versions and Apple, reads and notifications
  are mutually exclusive. During enable or disable, all platforms reject reads on that
  characteristic and serialize writes with the transition. On Apple, rediscovery after disable
  can return the same native object, which remains protected from reads. If so, reconnect and
  discover again before reading. Explicit resubscription remains available.
- `nextEvent()` drains up to 64 items per native pull, in order, with the end after the last value.
  Each value owns its bytes. A second pull while a batch is pending rejects with `delivery.pull_busy`.
- `detach()` discards unread items and late batches without disabling the remote subscription.
  Use `beginDisable()` to request that separately.

## Operations, `run()`, and cancellation

Every single-shot `begin*()` returns `BlengOperation<T>` directly. `run()` is an optional, derived
`AbortSignal` adapter over `BlengOperation<T>` — it adds **no** new semantics: it settles through
the operation's own `wait()`, and cancellation only happens when `cancel()` is called or `signal`
aborts. Dropping a promise never cancels native work.

```ts
import { BlengOperationError, isBlengError, isBlengTimeout, run } from '@blengine/react-native'

// 1. Simple case — await directly:
const value = await characteristic.beginRead().wait(5_000)

// 2. Manual cancel handle:
const op = connection.beginDiscoverGatt()
setTimeout(() => void op.cancel(), 3_000)
const session = await op.wait(10_000)

// 3. AbortSignal binding (identical to `@blengine/tauri`):
const controller = new AbortController()
const conn = await run(peripheral.beginConnect(), {
  timeoutMs: 10_000,
  signal: controller.signal,
})
```

### Under the hood: `BlengOperation<T>`, `run()`, and object shapes

`run()` in `src/operation.ts` validates the timeout before handling even an already-aborted
signal. An invalid budget neither waits nor cancels the submitted operation. After a deadline,
the old signal cannot cancel a later wait. The listener lifecycle after validation is:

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

| Object | Shape & fields |
|---|---|
| `BlengOperation<T>` | `{ wait(timeoutMs?: number): Promise<T>, cancel(): Promise<BlengCancelOutcome> }` (default `timeoutMs = 10_000`) |
| `BlengBond` | `extends BlengOperation<BlengBondState>` + `nextState(timeoutMs?: number): Promise<BlengBondProgress>` |
| `BlengBondProgress` | `{ kind: 'state', state: BlengBondState, ended: boolean } \| { kind: 'ended' }` |
| `BlengScanEvent` | `{ kind: 'advertisement', advertisement: BlengScanAdvertisement } \| { kind: 'ended', ended: BlengEnd }` |
| `BlengSubscriptionEvent` | `{ kind: 'value', value: Uint8Array } \| { kind: 'ended', ended: BlengEnd }` |
| `BlengAdapterEvent` | `{ kind: 'snapshot', snapshot: BlengAdapterSnapshot } \| { kind: 'ended', ended: BlengEnd }` |
| `BlengCompanionPresenceEvent` | `{ kind: 'presence', present: boolean, key: string, localName?: string } \| { kind: 'ended', ended: BlengEnd }` |
| `BlengEnd` | `{ reason: BlengEndReason, failure?: BlengFailureInfo }` |
| `BlengOperationError` | `extends Error` with `.failure: BlengFailureInfo`, `.domain`, `.code`, `.reason`, `.platform`, `.isTimeout` |

### Which `cancel()` is real

Every `BlengOperation<T>` (plus `scan.cancelStart()` and `subscription.cancelEnable()`) resolves to a
`BlengCancelOutcome` receipt (or rejects with `BlengOperationError` only on a real bridge fault):

| `BlengCancelOutcome` | meaning | what to do |
|---|---|---|
| `'requested'` | a controller accepted the request; the operation's own terminal still follows | keep awaiting `wait()` — the peer may still finish |
| `'alreadyTerminal'` | the operation already finished | read the terminal |
| `'notInFlight'` | no operation of that kind is in flight | nothing was withdrawn |
| `'notCancellable'` | this capability is the authority over its own end | let it settle (`beginStop`, `beginDisconnect`, `beginDeviceQuery`) |
| `'ownerUnavailable'` | the owner is closing | expect the terminal from shutdown |

```ts
const outcome = await op.cancel()
if (outcome === 'requested') {
  // delivered; op.wait() still tells you how the operation itself settled
}
```

## Sharing one lane

```ts
import { shareLane } from '@blengine/react-native'

const shared = shareLane(scan, {
  timeoutMs: 5_000,
  onError: (err) => console.warn(err),
})
const unsubscribe = shared.subscribe((event) => {
  if (event.kind === 'advertisement') {
    // fanned out in order to every subscriber
  }
})
```

`shareLane` keeps one pull loop, keeps draining even when no listener is attached, retries
`bleng.timeout` silently, replays `{ kind: 'ended', ended }` to late subscribers, and forwards any
non-timeout error to `onError`. `close()` stops pulling and calls `lane.detach?.()`; it never
cancels native work.

## Push-style helpers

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

Both return `StopWatching` (unsubscribe ends only the local pull loop; it never cancels native work).

## Failures

Every refused submission or failed wait throws/rejects with `BlengOperationError`, wrapping the
canonical Rust `BlengFailureInfo` (`{ domain, code, message, platform? }`):

- `error.domain` — `'input' | 'submission' | 'operation' | 'observation' | 'delivery' | 'lifecycle'`.
- `error.code` — **the only field safe for control flow** (typed as `BlengErrorCode`, with canonical constants in `BLENG_ERROR_CODES`, e.g. `BLENG_ERROR_CODES.TIMEOUT` / `'bleng.timeout'`).
- `error.isTimeout` — shorthand for `error.code === 'bleng.timeout'` (also `isBlengTimeout(error)`).
- `error.reason` / `failureReason(error)` — stable English display sentence derived from `code`.
- `error.platform` — diagnostic platform details `{ platform, code?, name?, message?, status?, attCode? }`.

### Codes you will actually branch on

| code | domain | meaning | typical response |
|---|---|---|---|
| `bleng.timeout` | operation / observation / lifecycle | your deadline expired | not a link failure; pull again or widen the budget |
| `bleng.cancelled` | operation | the request was cancelled | usually terminal for that operation |
| `bleng.operation.adapter_unavailable` | operation | radio off or unavailable | observe the adapter lane; retry when it returns |
| `bleng.operation.permission` | operation | permission missing or denied | request host permissions, then retry |
| `bleng.dispatch_rejected.not_supported` | submission | the platform has no equivalent | do not retry; change strategy |
| `bleng.dispatch_rejected.invalid_state` | submission | not valid in the current state | fix the sequence |
| `bleng.dispatch_rejected.invalid_request` / `invalid_timeout` | submission / input | caller bug | fix the argument |
| `bleng.operation_result_consumed` | operation | the native result was already claimed | do not repeat the command just to read its result |
| `central.busy` | lifecycle | another lifecycle call is in flight | retry after it finishes |
| `delivery.pull_busy` | delivery | a second concurrent pull | one pull at a time, or `shareLane` |

## Bounds and lifecycle

- Every wait has a bounded `timeoutMs` (default `10_000` ms, range `1..86_400_000` ms); no global
  deadline object and no implicit retry.
- At most **one** pending pull per stream; use `shareLane` for multiple consumers.
- Cancelling returns a receipt (`BlengCancelOutcome`) and never rolls back BLE state.
- Delivery overflow ends only that observation lane (`ended.reason === 'overflowed'`).
- `central.close()` retires observation; it is not a substitute for `beginDisconnect()` / `beginDisable()`.
- Process death is not resource-zero.

## Platform notes

- **iOS**: declare `NSBluetoothAlwaysUsageDescription`; background central mode requires
  `UIBackgroundModes: bluetooth-central`.
- **Android**: declare `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT` (API 31+); background work requires a
  `connectedDevice` foreground service.
- Construction and `initialize()` are cheap and safe on mount; they never prompt or scan.

## Coming from other React Native BLE libraries

| aspect | ble-plx / ble-manager / ble-nitro | `@blengine/react-native` |
|---|---|---|
| scan results | callback / event emitter | pull lane (`nextEvent`, discriminated `kind`) |
| single-shot commands | bare Promise (cancel hidden) | `BlengOperation<T>` (`wait(ms?)` + `cancel()` + optional `run(op, { signal })`) |
| error shape | ad-hoc / string | `BlengOperationError` (`domain`, stable `code`, `platform?`) |
| wait budget | implicit | bounded per-call `timeoutMs` (default 10 s) |
| identity | `device.id` string | opaque owner-scoped capability (`BlengPeripheral`) |
| cross-platform parity | RN-only | 100% aligned with `flutter_bleng` and `@blengine/tauri` |

## Not in this API

No implicit local cancellation, no automatic reconnect or retry/backoff, no hidden advertisement
cache, no raw platform device IDs as command keys, and no emulated platform controls. Policy belongs
in your app, while the Rust engine enforces deterministic bounds and honest failure classification.
