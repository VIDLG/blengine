# `@blengine/tauri-bleng` — API

[English](API.md) · [简体中文](API.zh.md)

Typed BLE Central for a Tauri webview. One Rust engine owns every operation; this package is the
plugin's JavaScript face, and every command lands on `bleng::Bleng` — the same unified engine
the desktop sample (`bleng-desktop`, the CLI and its `serve` mode) uses.

> This is the English mirror of [`API.zh.md`](API.zh.md). Both files are pinned by
> `tools/tests/tauri/test_api_docs.py`: every command in [`commands.txt`](commands.txt) must
> appear in both copies, and the section shape must match, so neither can rot silently.

**TL;DR** — the same three shapes as `@blengine/react-native-bleng`: a **capability**
(`begin*()` → `{ wait, cancel }`), a **cursor** (a lane you pull with `nextEvent`), and a
**retained pull** (the adapter snapshot with its version, and a link's retained end). One
difference, and only one: a webview cannot hold a Rust handle across an `invoke`, so a capability
travels as `{ operation }` and the guest wrappers below turn it back into `{ wait, cancel }`.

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

Six steps, no hidden state. The same flow, verbs and word order as the React Native package.

```ts
import * as bleng from "@blengine/tauri-bleng";

// 1. An owner exists and its adapter snapshot is known. A radio that is off or denied still
//    resolves: read the snapshot, do not assume.
const start = await bleng.initialize();

// 2. Watch the adapter. A link's end is read per link (see Connect).
const stopAdapter = await bleng.watchAdapter((adapter) => console.log(adapter.state));

// 3. Scan. `beginScan` submits; `waitUntilStarted` is the receipt and hands back the cursor.
const scan = await bleng.beginScan({ millis: 5_000, filters: { name_prefix: "BleHub" } });
await scan.waitUntilStarted(5_000);
let found;
for (;;) {
  const event = await scan.nextEvent(10_000);   // one item; a quiet radio is `bleng.timeout`
  if (event.kind === "advertisement") { found = event; break; }
  if (event.kind === "ended") throw new Error("the scan ended with nothing");
}

// 4. Connect. Submission is cheap; `wait` is the answer.
const connect = await bleng.beginConnect(found.peripheral);
const { connection } = await connect.wait(10_000);

// 5. Discover and read. A discovery is a fresh topology every call.
const discovery = await bleng.beginDiscoverGatt(connection);
const gatt = await discovery.wait(10_000);
const where = {
  connection,
  session: gatt.session,
  characteristic: gatt.services[0].characteristics[0].id,
};
const read = await bleng.beginReadCharacteristic(where);
const value = await read.wait(5_000);            // Uint8Array (decoded from IPC base64)

// 6. Subscribe and pull values; `beginDisable` is the terminal.
const subscription = await bleng.beginSubscription(where, "platformDefault");
await subscription.waitUntilEnabled(5_000);
for (;;) {
  const item = await subscription.nextEvent(10_000);
  if (item.kind === "value") console.log(item.value);   // Uint8Array
  if (item.kind === "ended") break;
}
const disable = await subscription.beginDisable();
await disable.wait(5_000);
```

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
| **capability** | `beginConnect`, `beginReadCharacteristic`, `beginBond` | `wait(ms)` once, `cancel()` any time |
| **cursor** (lane) | `beginScan`, `beginSubscription`, `adapterNext`, `connectionEnd` | `nextEvent(ms)` / the pull itself, one pull at a time |
| **retained** | `connectionEnd`, `bondNext` | re-readable; the fact does not disappear |

Every `begin*()` **submits** and resolves with `{ operation }` (or with a lane that carries the
same `operation`). It never waits, and it never means the BLE operation succeeded:

```ts
const submission = await bleng.beginReadCharacteristic(where);
const value = await submission.wait(5_000);   // the terminal
// submission.cancel() is still available until the terminal
```

Why an id instead of an object: a Tauri command is one `invoke`, so the plugin keeps the
submission and hands the window a per-window number. Guest wrappers (`Capability<T>`) turn it back
into `{ wait, cancel }`, so application code reads exactly like the React Native surface. The
number is meaningless after a webview reload, exactly like an RN native handle after a JS runtime
restart.

**Cancellation is a request, not a rollback.** `cancel()` resolves with an `outcome`; only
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
- `begin_scan_stop` — stop the live scan; the lane's `ended` is still a pull
- `detach_scan` — detach the window's local scan observation lane without stopping native scanning

**Connect**

- `begin_connect`, `begin_auto_connect` → `wait_connect`
- `connection_end` — the retained end of one link
- `begin_disconnect`

**GATT**

- `begin_discover_gatt`
- `begin_read_characteristic`, `begin_write_characteristic`
- `begin_read_descriptor`, `begin_write_descriptor`
- `begin_read_rssi`, `begin_query_mtu`, `begin_request_mtu`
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
  if (item.kind === "ended") break;          // 'requested' | 'connectionClosed' | 'ownerClosed'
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

**Deduplicating repeated scan advertisements.** Even with `allow_duplicates: false` (default), the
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

- The filters reach the platform's scan predicate, so a peer the radio excludes is never
  delivered; an unusable filter rejects with `invalid_filter` and nothing is submitted.
- `isScanning` is this **lane's own** knowledge: `true` only between the start it confirmed and a
  terminal it observed. The `beginScanStop` receipt does not clear it — the lane's `ended` item
  does, exactly as `scan.isScanning` behaves in React Native and Flutter.
- `for await (const event of scan.events())` transparently skips `bleng.timeout` and calls
  `detach()` on early exit (without stopping the radio scan).
- A second `nextEvent` while one is outstanding rejects with `delivery.pull_busy` in the
  `delivery` domain; it leaves the pending pull and the native scan untouched.
- A `bleng.timeout` is your own idle bound. It never stops native scanning.
- Scan lanes are bounded (64 events); a consumer that stops pulling makes the next pull reject
  with `delivery.advertisement_overflow` (or `delivery.byte_overflow`), so the lane fails closed
  instead of losing advertisements silently. `ended.reason` is `"requested" | "systemSuspended" |
  "failed"`.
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

```ts
const lane = await bleng.beginSubscription(where, "indication");
const { actualMode } = await lane.waitUntilEnabled(5_000);   // 'notification' | 'indication' | null
const item = await lane.nextEvent(5_000);                     // { kind: "value" } | { kind: "ended" }
const disable = await lane.beginDisable();
await disable.wait(5_000);                                    // also the lane's terminal
```

- The request mode is `"platformDefault"` (default when omitted) | `"notification"` | `"indication"`; the answer's `actualMode`
  is what the platform chose, and `null` when it did not report one.
- The value lane is registered **with** the submission, so a value the peer sent while
  `waitUntilEnabled` was pending is already readable.
- `nextEvent` needs the confirmed subscription: call `waitUntilEnabled` first. Pulling or
  disabling before that is a caller bug, rejected as `subscription_not_enabled`.
- An end is retained until `beginDisable` retires the subscription. A consumer that stops pulling
  makes the next pull reject with `delivery.value_overflow` (or `delivery.byte_overflow`); the
  native subscription keeps running.

## GATT, MTU and bonds

```ts
const gatt = await (await bleng.beginDiscoverGatt(connection)).wait(10_000);
const value = await (await bleng.beginReadCharacteristic(where)).wait(5_000);
await (await bleng.beginWriteCharacteristic(where, bytes, "withResponse")).wait(5_000);

const mtu = await (await bleng.beginQueryMtu(connection)).wait(5_000);
await (await bleng.beginRequestMtu(connection, 247)).wait(5_000);

const rssi = await (await bleng.beginReadRssi(connection)).wait(5_000);   // 0 and negative are real
```

- A write receipt is **not** a read-back, and neither write type promises the peer applied it.
- The API does not chunk: a payload longer than the negotiated limit must be split by the app.
- `beginRequestMtu` is refused on Apple (`not_supported`); `beginQueryMtu` reports only the
  maximum write lengths there.
- A discovery's session id is new every time (and after `beginGattCacheRefresh`), so never reuse a
  characteristic id across sessions.

```ts
const bond = await bleng.beginBond(connection, "123456");   // pin is Android-only, never logged
for (;;) {
  const step = await bond.nextState(60_000);               // { state, ended }
  if (step.ended) break;
}
const { state } = await bond.wait(60_000);                 // 'bonded'
```

- `nextState` is observation only; the terminal receipt stays on `wait`. A lane that ends or fails
  is a typed failure (`bond.ended` / `bond.failed`) and the caller stops pulling.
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
- `beginCompanionPresence` is the edge-triggered lane over opted-in companion associations; call
  `detachCompanionPresence` when the window no longer observes it.
- Adapter power state is read-only (`adapter_next` / `watchAdapter`): neither Apple nor modern
  Android exposes a public API for apps to toggle system Bluetooth power.

## Failures, bounds and lifecycle

A rejected promise is a `Failure` with the same fields as the React Native projection:

```ts
interface Failure {
  domain: "input" | "submission" | "operation" | "observation" | "delivery" | "lifecycle";
  code: string;      // branch on this
  message: string;    // display only
  platform?: PlatformErrorDetails;   // the platform's own status / ATT code, when it reported one
}
```

- The projection is the **same table** the React Native bridge renders (`bleng_host::OperationFailure`,
  built by `bleng::failure`), so a code cannot mean one thing here and another there:
  `bleng.timeout`, `bleng.cancelled`, `bleng.dispatch_rejected.not_supported`,
  `delivery.pull_busy`, `central.busy` are shared words.
- `domain` names the boundary; `code` is stable. `platform` carries `{ platform, code?, name?,
  message?, status?, att_code? }` — diagnostics for logs, never for control flow.
- Window bookkeeping has its own codes, because React Native holds objects where this surface
  holds ids: `unknown_operation`, `wrong_operation`, `unknown_connection`, `no_scan`,
  `no_subscription`, `scan_active`.
- `BlengError` (`extends Error implements Failure`) is thrown by commands and input validation (with `error.isTimeout`); `isBlengError(error)` / `isBlengTimeout(error)` (plus aliases `isFailure` / `isIdle`) narrow a caught rejection, and `run(capability, { timeoutMs, signal })` forwards an `AbortSignal` to `cancel()`.
- Every wait takes an explicit `timeoutMs` (defaulting to `DEFAULT_OPERATION_TIMEOUT_MS = 10_000` when omitted); there is no global deadline and no implicit retry.
- **A wait is one-shot; a deadline is not a terminal.** A timeout ends that wait, but the operation
  is still in flight: `cancel_operation` can still withdraw it, a retry answers
  `bleng.operation_result_consumed`, and a real terminal spends the id
  (`unknown_operation` afterwards). A refusal of the wrong kind (`wrong_operation`) spends nothing.
- At most one pending pull per lane. A second pull is a contract violation, not a queue.
- `close()` (the `shutdown` command) retires the owner; it is not a substitute for
  `beginDisconnect` or `beginDisable`, and it proves nothing about native resources beyond the
  snapshot it returns.
- Process death is not resource-zero. Nothing here promises recovery across a cold start.

### Under the hood: `Capability<T>`, `run()`, `BlengError` & object shapes

Because Tauri `invoke` already returns a rejecting `Promise`, `@blengine/tauri-bleng` shares the exact same
direct-return + throwing mental model as `@blengine/react-native-bleng` and `flutter_bleng`. Every one-shot `begin*()` command wraps the
numeric Rust operation id into one plain `Capability<T>` object, and `run()` is just a 15-line
`AbortSignal` adapter over `capability.wait()` / `capability.cancel()` (`guest-js/index.ts`):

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

export function isBlengError(error: unknown): error is Failure {
  return typeof error === "object" && error !== null
    && typeof (error as Failure).code === "string"
    && typeof (error as Failure).domain === "string"
    && typeof (error as Failure).message === "string";
}

export function isBlengTimeout(error: unknown): boolean {
  return isBlengError(error) && error.code === "bleng.timeout";
}

export const isFailure = isBlengError;
export const isIdle = isBlengTimeout;
```

| Object | Shape & fields |
|---|---|
| `Capability<T>` | `{ operation: number, wait(timeoutMs?): Promise<T>, cancel(): Promise<CancelOutcome> }` (default `timeoutMs = 10_000`) |
| `wait()` / `run()` resolved `T` | `beginConnect` / `beginAutoConnect` → `{ connection: string }`; `beginDiscoverGatt` → `{ session: string, services: GattService[] }`; `beginReadCharacteristic` / `beginReadDescriptor` → `Uint8Array`; `beginReadRssi` → `number`; `beginQueryMtu` / `beginRequestMtu` → `MtuInfo`; `beginBond` / `beginRemoveBond` → `{ state: BondState }` (`nextState()` yields `BondProgress`: `{ kind: "state", state, ended } \| { kind: "ended" }`); `beginDeviceQuery` → `DeviceRecord[]`; `beginAdoptPlatform` → `{ peripheral: string }`; writes / stop / disconnect / priority / cache refresh / disable → `void` |
| `CancelOutcome` | `"requested" \| "alreadyTerminal" \| "notInFlight" \| "notCancellable" \| "ownerUnavailable"` |
| `BlengError` (thrown on failure) | `extends Error implements Failure` with `.domain`, `.code` (branch on this), `.message` (display only), `.isTimeout`, `.platform?` |

### Platform notes

- iOS: the app needs `NSBluetoothAlwaysUsageDescription`; a background subscription needs
  `UIBackgroundModes: bluetooth-central`.
- Android: `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT` (API 31+) or location permission on older
  releases; a background subscription needs a `connectedDevice` foreground service.
- This plugin shows no permission UI and asks for no permission: the host app declares, requests
  and explains them.
