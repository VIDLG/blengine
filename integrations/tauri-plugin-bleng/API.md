# `@blengine/tauri` — API

[English](API.md) · [简体中文](API.zh.md)

Typed BLE Central for a Tauri webview. One Rust engine owns every operation; this package is the
plugin's JavaScript face, and every command lands on `bleng::Bleng` — the same unified engine
the `bleng-desktop` CLI uses for both one-shot commands and `serve`.

> This is the English mirror of [`API.zh.md`](API.zh.md). Both files are pinned by
> `tools/tests/tauri/test_api_docs.py`: every command in [`commands.txt`](commands.txt) must
> appear in both copies, and the section shape must match, so neither can rot silently.

**TL;DR** — `@blengine/tauri` exposes two entrypoints:

- **`@blengine/tauri` (primary, recommended)**: the unified cross-platform `BlengCentral` facade
  (`createBlengCentral()`, `getBlengCentral()`, `closeBlengCentral()`, `Bleng*` types,
  `BlengOperationError`, `BLENG_ERROR_CODES`, `failureReason`, `run`, `shareLane`, `watchAdapter`,
  `watchEnd`), matching `@blengine/react-native` 1:1.
- **`@blengine/tauri/commands` (low-level IPC commands)**: the direct command-per-function Tauri
  bindings documented in detail below (`initialize`, `status`, `checkPermissions`,
  `requestPermissions`, string-handle `begin*` commands, `COMMANDS`, `PLUGIN_NAME`, `BlengError`).

Both share the same three shapes as `@blengine/react-native`: a **capability**
(`begin*()` → `{ wait, cancel }`), a **cursor** (a lane you pull with `nextEvent`), and a
**retained pull** (the adapter snapshot with its version, and a link's retained end). One
difference on `@blengine/tauri/commands`: a webview cannot hold a Rust handle across an `invoke`, so
a capability travels as `{ operation }` and the guest wrappers below turn it back into
`{ wait, cancel }`.

## Contents

- [Quick start](#quick-start)
- [The model: three shapes, one contract](#the-model-three-shapes-one-contract)
- [Command reference](#command-reference)
- [Common tasks](#common-tasks)
- [Scan](#scan)
- [Connect](#connect)
- [Notifications](#notifications)
- [GATT, MTU and bonds](#gatt-mtu-and-bonds)
- [Inventory, companion, adapter](#inventory-companion-adapter)
- [Failures, bounds and lifecycle](#failures-bounds-and-lifecycle)

## Quick start

With Bluetooth permissions granted, look for a device whose name starts with `Sensor`.
This example waits for each submitted operation to settle. A `bleng.timeout` on a receipt
retries the same wait. Each event pull gets one ten-second window.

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

Reading `ended` retires the subscription. Disable only when leaving earlier, such as after
one value or a pull timeout. The disconnect receipt confirms submission. Use `connectionEnd`
if you need the link's terminal reason. The Rust host shuts down the shared owner at app exit.

## The model: three shapes, one contract

```mermaid
flowchart LR
    Init["initialize()"] --> Scan["beginScan -> nextEvent"]
    Scan -->|"peripheral id"| Conn["beginConnect + wait"]
    Init -->|"adopt*"| Conn
    Conn -->|"connection id"| Gatt["beginDiscoverGatt + wait"]
    Conn -->|"connectionEnd"| End["Retained Link End"]
    Gatt -->|"where"| IO["beginRead* / beginWrite*"]
    Gatt -->|"where"| Sub["beginSubscription -> nextEvent"]
```

| shape | examples | how you wait |
|---|---|---|
| **capability** | `beginConnect`, `beginReadCharacteristic`, `beginBond` | `wait(ms)` consumes one terminal result; retry after `bleng.timeout`, or request `cancel()` while pending |
| **cursor** (lane) | `beginScan`, `beginSubscription`, `adapterNext`, `connectionEnd` | `nextEvent(ms)` / the pull itself, one pull at a time |
| **retained** | `connectionEnd`, `awaitGattInvalidated` | repeated waits can read a retained fact |

Every `begin*()` **submits** and resolves with `{ operation }` (or with a lane that carries the
same `operation`). It never waits, and it never means the BLE operation succeeded:

```ts
const submission = await bleng.beginReadCharacteristic(where);
const pending = submission.wait(5_000);
// A Cancel button can call submission.cancel() independently while pending.
const value = await pending;
```

Why an id instead of an object: a Tauri command is one `invoke`, so the plugin keeps the
submission and hands the window a per-window number. Guest wrappers (`Capability<T>`) turn it back
into `{ wait, cancel }`, so application code reads exactly like the React Native surface. The
number is meaningless after a webview reload, exactly like an RN native handle after a JS runtime
restart.

**Cancellation is a request, not a rollback.** `cancel()` resolves with the `CancelOutcome` string; only
`"requested"` means a controller accepted it, the operation's own terminal still follows, and a
peer may still finish the write or the pairing.

## Command reference

Every command this plugin exposes, as `commands.txt` declares them. A name in this table is also a
permission: a command missing from `commands.txt` fails at invoke time instead of existing
silently.

**Session and adapter**

- `initialize`, `status`, `shutdown` — the JS wrapper names the last one `close()` (`shutdown` is
  opt-in via `bleng:allow-shutdown` or `bleng:admin`, not included in `bleng:default`)
- `adapter_next` — the adapter snapshot and its version (`watchAdapter` is JS sugar over it)
- `check_permissions`, `request_permissions` — the OS runtime permission a BLE stack needs, one
  word (`authorized` / `denied` / `notDetermined`); the same enum `initialize` reports as
  `scanAuthorization`, and `request_permissions` raises Android's dialog

**Scan**

- `begin_scan` → `wait_scan_started` (the confirmed session, and the cursor) → `scan_next` /
  `scan_next_batch`
- `begin_scan_stop` — stop the live scan (exposed both as `scan.beginStop()` and top-level `beginStopScan(session?)`); the lane's `ended` is still a pull
- `detach_scan` — detach the window's local scan observation lane without stopping native scanning

**Connect**

- `begin_connect`, `begin_auto_connect` → `wait_connect`
- `connection_end` — the retained end of one link
- `begin_disconnect`

**GATT**

- `begin_discover_gatt`
- `gatt_invalidated` — wait for one discovered database to become invalid
- `begin_read_characteristic`, `begin_write_characteristic`
- `begin_read_descriptor`, `begin_write_descriptor`
- `begin_read_rssi`, `begin_query_mtu`, `begin_request_mtu`, `begin_query_phy`, `begin_request_phy`
- `begin_set_connection_priority`, `begin_gatt_cache_refresh`

**Bonding**

- `begin_bond`, `begin_remove_bond` → `wait_operation`, plus `bond_next` for progress

**Inventory and companion**

- `begin_device_query`, `adopt_peripheral`, `begin_adopt_platform`
- `begin_companion_presence`, `companion_presence_next`, `detach_companion_presence`

**Notifications**

- `begin_subscription` → `wait_subscription_enabled` (the confirmed mode, and the cursor) →
  `subscription_next` / `subscription_next_batch`
- `begin_disable_subscription`, `detach_subscription`

**The two shared exits**

- `wait_operation` — consume the terminal of any plain submission
- `cancel_operation` — request cancellation of any submission, by id

`wait_operation` answers with the view that submission implied: a read's `{ value }`, a discovery's
`{ session, services }`, an MTU `{ mtu, maximumWriteWithResponse, … }`, a bond `{ state }`, an
inventory array, an adopted peripheral `{ peripheral }`, or `null` for an empty acknowledgement. The
guest wrappers declare the type, so a caller never reads raw JSON.

`begin_adopt_platform` is the one inventory task that is not local: it asks the backend whether the
platform knows a saved `platform_id`, so its answer arrives through `wait_operation` as
`{ peripheral }` or a typed `not_found`. `adopt_peripheral` stays a local constructor and answers
synchronously.

`begin_auto_connect` is the peer-availability form of `begin_connect`: the platform waits for the
peer instead of failing when it is out of range. The name is Android's; it is not a persistent
keep-alive — a link that ends stays ended, and retry or persistence across app launches is your
policy.

## Common tasks

**Continuous notifications.** One pending pull at a time; a timeout is your budget, not an end.

```ts
const lane = await bleng.beginSubscription(where, "notification");
const { actualMode } = await lane.waitUntilEnabled(5_000);
for (;;) {
  const item = await lane.nextEvent(10_000);
  if (item.kind === "value") handle(item.value);
  if (item.kind === "ended") break;          // 'disabled' | 'connectionClosed' | 'gattInvalidated' | 'ownerClosed'
}
```

**A link that ends by itself.** The end is retained, so a reloaded window still reads it. `reason`
is `"requested"` (this window asked), `"unrequested"` (peer, stack or adapter reset), or
`"ownerClosed"`.

```ts
const stop = await bleng.watchEnd(connection, (end) => {
  if (end.reason === "unrequested") reconnect();
});
```

**Deduplicating repeated scan advertisements.** Even with `allowDuplicates: false` (default), the
scan lane can legitimately deliver more than one `"advertisement"` item for the same peer: the Rust
backend coalesces identical, RSSI-only, and subset repeats (up to 4,096 peers per session), while
forwarding `SCAN_RSP` enrichments (such as `name`, `serviceData`, or `manufacturerData`), dynamic
beacons, or observations from a new scan. Key your device map by `event.peripheral` (stable for the
owner's lifetime), merge optional fields non-destructively, and stop scanning before auto-connecting
so a follow-up `SCAN_RSP` does not trigger a duplicate `beginConnect()`:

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

**Unstable signal (out of range & back) and peer power-off.** At the BLE Link Layer, walking out of
range and sudden hard power-off look identical: the OS stack waits until **Link Supervision Timeout**
(typically a few seconds) expires before reporting the drop, whereas a graceful software power-off
sends `LL_TERMINATE_IND` and drops within milliseconds. In all cases, BLEngine reacts consistently
across three surfaces:

1. **`connectionEnd` / `watchEnd`** reports `reason === "unrequested"` (retained even across window
   reloads; branch on `reason`, not platform error numbers).
2. **Every active subscription** emits `{ kind: "ended", reason: "connectionClosed" }`.
3. **In-flight GATT commands** reject with `BlengError` instead of hanging, and the old `connection`
   and `session` are permanently obsolete.

Do not confuse `bleng.isIdle(err)` (`bleng.timeout`) on `nextEvent()` with a broken link — it only
means no packet arrived inside your poll window. Poll `bleng.beginReadRssi(connection)` if your UI
needs weak-signal warnings. Because `beginAutoConnect()` waits for peer availability only *before*
link establishment and never silently reconnects *after* a link ends, run a single-flight loop with
exponential backoff and always re-discover GATT and re-subscribe on the new link:

```ts
async function maintainLink(peripheral: string, signal: AbortSignal) {
  let backoffMs = 1_000;
  while (!signal.aborted) {
    // 1. Wait in low power until the peer returns in range or powers back on.
    const { connection } = await bleng.run(await bleng.beginAutoConnect(peripheral), {
      timeoutMs: 60_000,
      signal,
    });
    backoffMs = 1_000;

    // 2. Always discover a fresh GATT topology and re-enable subscriptions on the new connection.
    const gatt = await bleng.run(await bleng.beginDiscoverGatt(connection), {
      timeoutMs: 10_000,
      signal,
    });
    const sub = await bleng.beginSubscription(
      { connection, session: gatt.session, characteristic: gatt.services[0].characteristics[0].id },
      "platformDefault",
    );
    await sub.waitUntilEnabled(5_000);

    // 3. Observe until supervision timeout, peer power-off, or explicit disconnect.
    const end = await bleng.connectionEnd(connection, 300_000);
    if (end.reason !== "unrequested") break; // requested disconnect or ownerClosed

    // 4. Exponential backoff prevents reconnect thrashing at the edge of radio range.
    await new Promise((resolve) => setTimeout(resolve, backoffMs));
    backoffMs = Math.min(backoffMs * 2, 30_000);
  }
}
```

When a peer is powered off directly, `connectionEnd` reports `"unrequested"` and active subscriptions
emit `"connectionClosed"`; either let `beginAutoConnect()` stay pending with a UI cancel button
wired to `controller.abort()`, or cap the wait (`60_000` ms above) and fall back to manual reconnect
when `bleng.isIdle(err)` triggers.

**Reconnecting.** A scan advertisement is the only way to address a peer by a fresh connect; an
inventory record must be adopted first.

```ts
const devices = await (await bleng.beginDeviceQuery("connected", [HEART_RATE])).wait(5_000);
const { peripheral } = await bleng.adoptPeripheral(devices[0].key);
const again = await bleng.beginConnect(peripheral);
```

**Watching the radio.** `watchAdapter` reports changes only; seed the UI from `initialize()`.

```ts
const start = await bleng.initialize();             // seed
const stop = await bleng.watchAdapter(render, start.adapterVersion, console.error); // then every change
```

## Scan

```ts
const scan = await bleng.beginScan({ millis: 5_000, filters: { serviceUuids: [HEART_RATE] } });
const started = await scan.waitUntilStarted(5_000);  // { session }
const next = await scan.nextEvent(5_000);            // { kind: "advertisement" } | { kind: "ended" }
```

- With `millis`, the host starts the timer on engine confirmation and requests a stop for that scan when it expires. Delaying `waitUntilStarted()` does not extend the scan.
- Before IPC, `beginScan` rejects invalid numeric filters with `BlengError` (`input/invalid_scan_options`).
  `companyId` and `manufacturerData.companyId` must be integers in 0–65535, `minRssi` in
  −32768–32767, and `android.reportDelayMs` in 0–4294967295. Nullable fields accept `null`.
  A supplied `manufacturerData` requires its own `companyId`. The host checks filter semantics
  and rejects unusable filters with `invalid_filter`.
- On Android, omit `android.reportDelayMs` or set it to `0` for immediate delivery. BLEngine forwards
  positive values unchanged. Android batches results for the longer of the requested delay and
  5,000 ms, but may deliver them sooner if its buffers fill.
- `isScanning` describes local observation, not the radio. A successful `detach()` clears it and
  discards late successful replies with `delivery.detached`. A failed detach leaves the pending
  pull intact. To stop scanning, call `beginStop()` and wait for its receipt.
- `for await (const event of scan.events())` transparently skips `bleng.timeout` and calls
  `detach()` on early exit (without stopping the radio scan).
  Calling the iterator’s `return()` during a pending `next()` exits once that pull settles, with no further idle retries.
  The iterator yields the terminal event once. A `delivery.detached` failure ends iteration quietly.
  Neither path sends another detach. A competing iterator reports `delivery.pull_busy` without
  detaching the pending pull.
- `nextEvent()` and `nextEvents(maxItems, timeoutMs)` share one cursor. An overlapping pull
  rejects with `delivery.pull_busy`. A batch contains 1 to `maxItems` items (default 64, maximum
  256), including the end when it fits. An empty batch is a `bridge_failure`.
- A `bleng.timeout` is your own idle bound. It never stops native scanning.
- Scan lanes are bounded (64 events); a consumer that stops pulling makes the next pull reject
  with `delivery.advertisement_overflow` (or `delivery.byte_overflow`), so the lane fails closed
  instead of losing advertisements silently.
- After a confirmed start, a BLE failure arrives as an `ended` item with `reason: "failed"`.
  Branch on `failure.domain` and `failure.code`. `failure.platform` holds any native diagnostics.
  `error` mirrors `failure.message` for display. The `"requested"` and `"systemSuspended"` ends
  omit `failure` and carry `error: null`.
- `cancelStart()` withdraws a start that has not settled. A stop is the teardown authority, so it
  is not cancellable.

## Connect

```ts
const connect = await bleng.beginConnect(advertisement.peripheral);
const { connection } = await connect.wait(5_000);
const stop = await bleng.watchEnd(connection, onEnd);
```

- `beginAutoConnect(peripheral)` asks for a standing link that re-establishes whenever the peer
  appears. Both platforms express it by waiting: Android passes `autoConnect = true` to
  `connectGatt`, and CoreBluetooth's `connect` stays pending until the peripheral is connectable.
  Neither reconnects after an established link ends.
- A connect still awaiting confirmation is not a link: `status().connections` lists it only after
  the receipt named it.
- `connection_end` resolves immediately when the end already happened — including before this
  window listened — and otherwise waits. Repeated calls return the same end.

## Notifications

On Android API 33+ a stable subscription permits explicit reads of the same characteristic.
Older Android versions and Apple require exclusive access. A pending read and a subscription
change exclude each other. Writes can queue in the native FIFO. On Apple, rediscovery after
disable can return the same native object. If a read is still rejected, explicitly reconnect
and rediscover before reading. Resubscription remains available and is always explicit.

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

- The request mode is `"platformDefault"` (default when omitted) | `"notification"` | `"indication"`; the answer's `actualMode`
  is what the platform chose, and `null` when it did not report one.
- The value lane is registered **with** the submission, so a value the peer sent while
  `waitUntilEnabled` was pending is already readable.
- `nextEvent` needs the confirmed subscription: call `waitUntilEnabled` first. Pulling or
  disabling before that is a caller bug, rejected as `subscription_not_enabled`.
- `status()` excludes subscriptions whose native session ended, even before their buffered values
  are read. Up to 64 ended subscription lanes are kept across links for draining; the oldest are
  evicted first. Detaching a live lane alone does not disable notifications.
- `nextEvents(maxValues, timeoutMs)` returns 1 to `maxValues` items (default 64, limit 256).
  The end counts as one item and follows all values. Reading it retires the host ID. An empty
  batch is a `bridge_failure`; a zero-byte value is valid. `nextEvent()` and `nextEvents()`
  share one cursor. Overlapping pulls reject with `delivery.pull_busy`.
- After `detach()` succeeds, a pending pull discards a late successful reply and rejects with
  `delivery.detached`. A failed detach does not invalidate that reply.
- Native backlog overflow rejects a pull with `delivery.value_overflow` or `delivery.byte_overflow`.
  This ends observation without disabling a live subscription.

## GATT, MTU and bonds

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

const rssi = await (await bleng.beginReadRssi(connection)).wait(5_000);   // 0 and negative are real
```

- A write receipt is **not** a read-back, and neither write type promises the peer applied it.
- The API does not chunk: a payload longer than the negotiated limit must be split by the app.
- `beginRequestMtu` is refused on Apple (`not_supported`); `beginQueryMtu` reports only the
  maximum write lengths there.
- `beginQueryPhy` and `beginRequestPhy` are refused on Apple (`not_supported`) because CoreBluetooth
  does not expose connection PHY readback or negotiation; on Android they serialize on the link I/O
  lane and return the active TX/RX `PhyInfo` reported by the platform.
- Each successful discovery returns a new session id. Use the exact `connection` and `gatt.session`
  from that discovery. Discard its attribute ids when it expires and rediscover on a live link.

`awaitGattInvalidated(connection: string, session: string, timeoutMs?: number): Promise<void>`
resolves on a native service change, a newer database commit, a successful GATT cache refresh,
or loss of the link or owner. No notification subscription is needed. The wait leaves queued
notifications untouched and also works when the database expired before `discovery.wait()` returned.

```ts
await bleng.awaitGattInvalidated(connection, gatt.session, 30_000);
```

The default is 10 seconds. Pass an integer from 1 to 86,400,000 ms. `bleng.timeout` ends only this
wait. Retry with the same pair. The host retains the latest discovery per live link and up to 32
past discoveries across links. A retained revocation stays readable after shutdown until the
owner reopens and clears that history. An unknown connection rejects with `unknown_connection`.
A mismatched or evicted session on a known link rejects with
`bleng.not_ready.gatt_not_ready`. Custom ACLs can grant `bleng:allow-gatt-invalidated`.
The `default`, `read-only` and `admin` presets include it.

```ts
const bond = await bleng.beginBond(connection, "123456");   // pin is Android-only, never logged
for (;;) {
  const step = await bond.nextState(60_000);               // { kind: "state", state, ended } | { kind: "ended" }
  if (step.kind === "ended" || step.ended) break;
}
const { state } = await bond.wait(60_000);                 // 'bonded'
```

- `nextState` is observation only; the terminal receipt stays on `wait`. Normal completion returns
  `{ kind: "ended" }`; abnormal lane ends reject with a typed failure (`delivery.start_failed`,
  `bond_progress.overflow`, `bond_progress.owner_retired`, or `ble`) and the caller stops pulling.
- `beginRemoveBond` reports the platform's `none` state.
- Apple has no public API to initiate bonding, so both directions are refused there.

## Inventory, companion, adapter

```ts
const devices = await (await bleng.beginDeviceQuery("connected", [HEART_RATE])).wait(5_000);
const { peripheral } = await bleng.adoptPeripheral(devices[0].key);
```

- An inventory record is data, not a capability; adoption is explicit, and nothing is connected
  until `beginConnect`.
- `kind` is `"connected" | "bonded" | "companion"`. Android supports all three; Apple supports
  `connected` only.
- `beginCompanionPresence` opens an edge-triggered lane over opted-in companion associations.
  Opening a new lane replaces the previous one. Use `lane.detach()` for cleanup: an old handle
  cannot detach its replacement, and its `nextEvent()` rejects with `delivery.detached`.
  The top-level `companionPresenceNext()` and `detachCompanionPresence()` target the current lane.
- Adapter power state is read-only (`adapter_next` / `watchAdapter`): neither Apple nor modern
  Android exposes a public API for apps to toggle system Bluetooth power.

## Failures, bounds and lifecycle

When the Rust host calls `reopen()` within one plugin instance, scan, connection, GATT session
and subscription IDs are never reused. Discard old handles and rediscover peripherals after
reopen: peripheral keys belong to the backend and are not persistent device identities.

A rejected promise is a `Failure` with the same fields as the React Native projection:

```ts
interface Failure {
  domain: "input" | "submission" | "operation" | "observation" | "delivery" | "lifecycle";
  code: string;      // branch on this
  message: string;    // display only
  platform?: PlatformErrorDetails;   // the platform's own status / ATT code, when it reported one
}
```

- The projection is the **same table** the React Native bridge renders (`bleng_core::OperationFailure`,
  built by `bleng::failure`), so a code cannot mean one thing here and another there:
  `bleng.timeout`, `bleng.cancelled`, `bleng.dispatch_rejected.not_supported`,
  `delivery.pull_busy`, `central.busy` are shared words.
- `domain` names the boundary; `code` is stable. `platform` carries `{ platform, code?, name?,
  message?, status?, attCode? }` — diagnostics for logs, never for control flow.
- Window bookkeeping has its own codes, because React Native holds objects where this surface
  holds ids: `unknown_operation`, `wrong_operation`, `unknown_connection`, `no_scan`,
  `no_subscription`, `scan_active`.
- Commands wrap serialized failures in `BlengError` (`extends Error implements Failure`), as does
  input validation. `isBlengError` checks the instance; `isFailure` and `isBlengTimeout` (alias
  `isIdle`) also accept plain failure objects. `run(capability, { timeoutMs, signal })` forwards
  an `AbortSignal` to `cancel()`.
- Every wait takes an explicit `timeoutMs` (defaulting to `DEFAULT_OPERATION_TIMEOUT_MS = 10_000` when omitted); there is no global deadline and no implicit retry.
- **The terminal result is one-shot.** A caller deadline (`bleng.timeout`) ends only that wait.
  You can wait again on the same operation or request cancellation. Reading the terminal result
  (including `bleng.cancelled`) spends the id (`unknown_operation` afterwards).
  A refusal of the wrong kind (`wrong_operation`) spends nothing.
- The host keeps up to 256 submissions. At capacity it can prune idle, unclaimed connection
  and subscription attempts after five minutes if failure or native retirement is confirmed.
  A scan that has ended may be pruned earlier. An idle timeout alone cannot release a live
  or pending resource. Claim results or shut down the owner; new work may otherwise be refused.
- A resource wait that has already started can still publish a successful handle after its IPC
  caller goes away. Use `status()` to recover control. Detach and observation overflow do not
  prove a scan stopped or a remote subscription was disabled.
- At most one pending pull per lane. A second pull is a contract violation, not a queue.
- `close()` (the `shutdown` command) retires the owner; it is not a substitute for
  `beginDisconnect` or `beginDisable`, and it proves nothing about native resources beyond the
  snapshot it returns.
- Process death is not resource-zero. Nothing here promises recovery across a cold start.

### Under the hood: `Capability<T>`, `run()`, `BlengError` & object shapes

Because Tauri `invoke` already returns a rejecting `Promise`, `@blengine/tauri` shares the exact same
direct-return + throwing mental model as `@blengine/react-native` and `flutter_bleng`. Every one-shot `begin*()` command wraps the
numeric Rust operation id into one plain `Capability<T>` object. `run()` validates the budget before
handling even an already-aborted signal. Invalid budgets neither wait nor cancel. Once the wait
settles, including on a caller deadline, a later abort cannot cancel a retry.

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

| Object | Shape & fields |
|---|---|
| `Capability<T>` | `{ operation: number, wait(timeoutMs?): Promise<T>, cancel(): Promise<CancelOutcome> }` (default `timeoutMs = 10_000`) |
| `wait()` / `run()` resolved `T` | `beginConnect` / `beginAutoConnect` → `{ connection: string }`; `beginDiscoverGatt` → `{ session: string, services: GattService[] }`; `beginReadCharacteristic` / `beginReadDescriptor` → `Uint8Array`; `beginReadRssi` → `number`; `beginQueryMtu` / `beginRequestMtu` → `MtuInfo`; `beginQueryPhy` / `beginRequestPhy` → `PhyInfo`; `beginBond` / `beginRemoveBond` → `{ state: BondState }` (`nextState()` yields `BondProgress`: `{ kind: "state", state, ended } \| { kind: "ended" }`); `beginDeviceQuery` → `DeviceRecord[]`; `beginAdoptPlatform` → `{ peripheral: string }`; writes / stop / disconnect / priority / cache refresh / disable → `void` |
| `CancelOutcome` | `"requested" \| "alreadyTerminal" \| "notInFlight" \| "notCancellable" \| "ownerUnavailable"` |
| `BlengError` (thrown on failure) | `extends Error implements Failure` with `.domain`, `.code` (branch on this), `.message` (display only), `.isTimeout`, `.platform?` |

### Platform notes

- iOS: the app needs `NSBluetoothAlwaysUsageDescription`; a background subscription needs
  `UIBackgroundModes: bluetooth-central`.
- Android (`minSdk = 31`): requires `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT` (API 31+); a background
  subscription needs a `connectedDevice` foreground service.
- `checkPermissions()` reads the current OS runtime authorization without prompting, and
  `requestPermissions()` raises Android's runtime permission dialog on demand; permission rationale
  UI and manifest declarations remain host-owned.
