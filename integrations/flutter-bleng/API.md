# `flutter_bleng` API Reference

[English](API.md) · [简体中文](API.zh.md)

Idiomatic Dart 3 API for BLEngine across **Android (API 31+)**, **iOS**, and **macOS**, built
directly over `crates/bleng-ffi` via `dart:ffi`.

> **TL;DR:** Call `await createBlengCentral()` once to assemble and start one native `BlengCentral`
> owner. Every `begin*` submits work synchronously and returns a generic `BlengOperation<T>` (`.wait([Duration])`
> / `.cancel()`) or a bounded pull lane (`.nextEvent([Duration])` + `.events()` Dart `Stream`).
> All failures throw `BlengOperationException` carrying structured `BlengFailureInfo` — branch
> exclusively on `failure.code`, never on `failure.message`, and call `await central.close()` on exit.

## Contents

- [5-step quickstart](#5-step-quickstart)
- [Core execution model](#core-execution-model)
- [Public capabilities](#public-capabilities)
  - [1. Session lifecycle (`createBlengCentral` & `BlengCentral`)](#1-session-lifecycle-createblengcentral--blengcentral)
  - [2. Scanning (`BlengScan` & `BlengScanOptions`)](#2-scanning-blengscan--blengscanoptions)
  - [3. Peripherals, connections & link controls](#3-peripherals-connections--link-controls)
  - [4. GATT topology, characteristic/descriptor I/O & subscriptions](#4-gatt-topology-characteristicdescriptor-io--subscriptions)
  - [5. Adapter observation, device inventories & companion presence](#5-adapter-observation-device-inventories--companion-presence)
- [Common tasks](#common-tasks)
- [Failure `domain` & `code` branching cheat-sheet](#failure-domain--code-branching-cheat-sheet)
- [Platform permissions & configuration checklist](#platform-permissions--configuration-checklist)

## 5-step quickstart

```dart
import 'dart:typed_data';
import 'package:flutter_bleng/flutter_bleng.dart';

Future<void> runSample() async {
  // 1. Assemble, hold, and start one platform Central owner.
  final central = await createBlengCentral();

  try {
    // 2. Start an unfiltered (or filtered) scan and await its start confirmation.
    final scan = central.beginScan();
    await scan.waitUntilStarted(const Duration(seconds: 5));

    // 3. Pull one sealed event from the bounded scan cursor, then stop scanning.
    final event = await scan.nextEvent(const Duration(seconds: 5));
    await scan.beginStop().wait(const Duration(seconds: 5));

    final BlengScanAdvertisement ad;
    switch (event) {
      case BlengScanAdvertisement():
        ad = event;
      case BlengScanEnded():
        return;
    }

    // 4. Connect, discover GATT topology, and read a characteristic.
    final connection = await ad.peripheral
        .beginConnect()
        .wait(const Duration(seconds: 10));

    final session = await connection
        .beginDiscoverGatt()
        .wait(const Duration(seconds: 10));

    for (final service in session.services) {
      for (final ch in service.characteristics) {
        if (ch.properties.readable) {
          final Uint8List bytes = await ch
              .beginRead()
              .wait(const Duration(seconds: 5));
          // Handle read bytes...
        }
      }
    }

    await connection.beginDisconnect().wait(const Duration(seconds: 5));
  } on BlengOperationException catch (error) {
    // Branch on error.failure.code (never error.failure.message).
    print('BLE failed: ${error.failure}');
  } finally {
    // 5. Explicitly close the owner and verify resource retirement.
    await central.close();
  }
}
```

## Core execution model

```mermaid
flowchart LR
    Create["createBlengCentral()"] --> Central["BlengCentral"]
    Central -->|"beginScan"| Scan["BlengScan"]
    Scan -->|"nextEvent / events()"| Periph["BlengPeripheral"]
    Central -->|"adopt*"| Periph
    Periph -->|"beginConnect + wait"| Conn["BlengConnection"]
    Conn -->|"beginDiscoverGatt"| Gatt["BlengGattSession"]
    Gatt -->|"services"| Svc["BlengGattService"]
    Svc -->|"characteristics"| Char["BlengGattCharacteristic"]
    Char -->|"beginRead / Write"| IO["BlengOperation"]
    Char -->|"beginSubscription"| Sub["BlengSubscription"]
    Char -->|"descriptors"| Desc["BlengGattDescriptor"]
```

| Shape | Examples | How to observe / settle |
|---|---|---|
| **Operation (`BlengOperation<T>`)** | `beginConnect`, `beginDiscoverGatt`, `beginRead`, `beginWrite`, `beginReadRssi`, `beginQueryMtu`, `beginRequestMtu`, `beginQueryPhy`, `beginRequestPhy`, `beginBond`, `beginDeviceQuery`, `beginStop`, `beginDisable` | `.wait([Duration])` consumes one terminal result; wait again on the same operation after `bleng.timeout`. Call `.cancel()` independently to receive `Future<CancelOutcome>` |
| **Bounded Pull Lane + `Stream<T>`** | `BlengScan`, `BlengSubscription`, `BlengAdapterObservation`, `BlengCompanionPresence` | Pull one sealed event via `.nextEvent([Duration])` or subscribe to `.events()`; cancelling a stream subscription calls `.detach()` only and **never** stops the underlying radio scan or remote notification |
| **Retained End** | `connection.awaitEnd([Duration])`, `session.awaitInvalidated([Duration])`, `bond.nextState([Duration])` | Late or repeated calls can observe the link-end reason, GATT session invalidation, or the end of bond progress. |

1. **Submission (`begin*`) ≠ BLE completion (`wait`)**: `begin*` validates inputs and submits a
   command to the Rust `Bleng` actor, returning a `BlengOperation<T>` or a bounded observation lane.
   Always await `.wait([Duration])` (or `.waitUntilStarted` / `.waitUntilEnabled`) for the actual BLE outcome.
2. **Uniform structured exceptions (`BlengOperationException`)**: every refused submission,
   operation failure, or lifecycle error throws `BlengOperationException` carrying `BlengFailureInfo`
   (`domain`, `code`, `message`, optional `platform`). Branch strictly on `failure.code` (for example
   `error.isTimeout` / `'bleng.timeout'`, `'bleng.cancelled'`, or `code.endsWith('.not_supported')`).
3. **Bounded pull cursors & Dart `Stream` views**: `BlengScan` and `BlengSubscription` drain up to
   64 ready items per FFI crossing and deliver Dart 3 `sealed class` events. `.events()` retries
   idle `bleng.timeout` pulls automatically and closes on terminal events. If a consumer stops
   pulling and the Rust backlog fills up, the lane terminates fail-closed with
   `BlengEndReason.overflowed`.
4. **Cancellation is a request receipt, never rollback**: `cancel()` returns `Future<CancelOutcome>`
   (`requested`, `alreadyTerminal`, `notInFlight`, `notCancellable`, `ownerUnavailable`). Await the
   operation's own `wait` to observe its settled terminal.

### Under the hood: `BlengOperation<T>`, `BlengOperationException` & `BlengEnd`

Because Dart natively combines `Future<T>` with typed `try / on BlengOperationException`, `flutter_bleng`
uses the same direct-return + throwing mental model as React Native and Tauri — no wrapper or unwrapper
helpers are needed. Every one-shot `begin*()`
returns a thin `BlengOperation<T>` holding only the native `wait` and `cancel` closures (`lib/src/facade/errors.dart`):

```dart
class BlengOperation<T> {
  Future<T> wait([Duration timeout = const Duration(seconds: 10)]) async {
    final timeoutMs = durationToTimeoutMs(timeout); // validates 1 ms..24 h
    return await _wait(timeoutMs); // resolves T or throws BlengOperationException
  }

  Future<CancelOutcome> cancel() async => await _cancel();
}

class BlengOperationException implements Exception {
  final BlengFailureInfo failure; // { domain, code, message, platform? }
  bool get isTimeout => failure.isTimeout;
}

class BlengEnd {
  final BlengEndReason reason; // requested | unrequested | systemSuspended | failed | ownerClosed | overflowed | connectionClosed | gattInvalidated | detached
  final BlengFailureInfo? failure; // present when OS reported an underlying error
}
```

On all four pull lanes, `.events(pollTimeout: ...)` retries idle timeouts (`bleng.timeout`) and
closes after the terminal `*Ended` event. Pausing the Dart `StreamSubscription` stops new
`nextEvent` calls, including retries. An in-flight pull may finish; its event waits for resume.
Resuming never starts a second concurrent pull. The native queue remains bounded and can overflow
during a long pause. Cancelling early calls `detach()` once and ignores late results and errors.
The stream delivers its terminal event once. A `delivery.detached` failure closes it quietly.
Neither path detaches again. A competing stream reports `delivery.pull_busy` without detaching
the pending pull.

## Public capabilities

### 1. Session lifecycle (`createBlengCentral` & `BlengCentral`)

| API | Return type | Behavior |
|---|---|---|
| `createBlengCentral({lifecycle})` | `Future<BlengCentral>` | Bootstraps the native plugin (`ensureReady`), builds `Central.nativeAndroid()` or `Central.nativeApple()`, registers the retention token (`hold`) **before** startup, and starts the owner. Throws `BlengOperationException` (or `BlengStartupCleanupException` if cleanup remained incomplete). |
| `central.adapter` / `central.isClosed` | `AdapterSnapshot` / `bool` | Point-in-time startup `AdapterSnapshot` (`state`, `scanAuthorization`, `connectionAuthorization`, `name`) and retirement state. |
| `central.close()` | `Future<void>` | Idempotently drains the Rust owner, retires the native retention token, and throws `BlengOperationException` if cleanup or resource-zero verification fails. |

### 2. Scanning (`BlengScan` & `BlengScanOptions`)

| API | Return type | Behavior |
|---|---|---|
| `central.beginScan([BlengScanOptions options])` | `BlengScan` | Submits a filtered or unfiltered scan (`serviceUuids: List<String>`, `allowDuplicates`, `namePrefix`, `exactName`, `companyId`, `minRssi`, `manufacturerData`, `android`). |
| `scan.waitUntilStarted([Duration timeout])` | `Future<void>` | Single-consumer confirmation that the OS radio scanner started. |
| `scan.cancelStart()` | `Future<CancelOutcome>` | Requests cancellation of an in-flight scan startup. |
| `scan.nextEvent([Duration timeout])` | `Future<BlengScanEvent>` | Delivers one `BlengScanAdvertisement` or `BlengScanEnded` from a batch of up to 64 items. An overlapping pull fails with `delivery.pull_busy` and leaves the first pull intact. |
| `scan.events({Duration pollTimeout})` | `Stream<BlengScanEvent>` | Dart `Stream` over `nextEvent`; cancelling the subscription calls `detach()` only. |
| `scan.beginStop()` | `BlengOperation<void>` | Submits radio scan stop; await `.wait([Duration])` or call `.cancel()`. |
| `scan.isScanning` | `bool` | Getter reporting whether the scan cursor currently observes an active scan. |
| `scan.detach()` | `void` | Discards unread items and late batches without stopping the OS radio scan. Use `beginStop()` to stop it. |

On Android, `android.reportDelayMs` accepts integers from `0` to `4294967295` milliseconds. Omit it
or set it to `0` for immediate delivery. BLEngine forwards positive values unchanged. Android batches
results for the longer of the requested delay and 5,000 ms, but may deliver them sooner if its buffers fill.

### 3. Peripherals, connections & link controls

| API | Return type | Behavior |
|---|---|---|
| `peripheral.key` / `localName` / `samePeripheral(other)` | `String` / `String?` / `bool` | Owner-scoped peripheral identity and latest advertised name. |
| `peripheral.beginConnect()` / `beginAutoConnect()` | `BlengOperation<BlengConnection>` | Direct one-shot connect or standing background auto-connect. |
| `connection.localName` / `isConnected` / `sameConnection(other)` | `String?` / `bool` / `bool` | Synchronous link metadata on an active `BlengConnection`. |
| `connection.awaitEnd([Duration timeout])` | `Future<BlengEnd>` | Retained link-end fact (`requested`, `unrequested`, `ownerClosed`); re-readable even after disconnect. |
| `connection.beginDisconnect()` | `BlengOperation<void>` | Initiates explicit disconnect. |
| `connection.beginDiscoverGatt()` | `BlengOperation<BlengGattSession>` | Discovers services/characteristics/descriptors in a fresh session generation. |
| `connection.beginReadRssi()` | `BlengOperation<int>` | Reads live link RSSI in dBm (`0` and negative values are valid readings). |
| `connection.beginQueryMtu()` / `beginRequestMtu(int mtu)` | `BlengOperation<MtuInfo>` | Queries current ATT MTU or requests negotiation (`23..517`; throws `*.not_supported` on Apple). |
| `connection.beginQueryPhy()` / `beginRequestPhy(PhyPreference preference)` | `BlengOperation<PhyInfo>` | Queries active TX/RX PHY or requests preferred PHY negotiation on Android (throws `*.not_supported` on Apple; empty TX/RX masks throw `input` / `invalid_phy`). |
| `connection.beginSetConnectionPriority(priority)` | `BlengOperation<void>` | Requests Android connection interval priority (`balanced`, `high`, `lowPower`). |
| `connection.beginGattCacheRefresh()` | `BlengOperation<void>` | Requests Android GATT cache refresh (throws `*.not_supported` on Apple). |
| `connection.beginBond({pin})` / `beginRemoveBond()` | `BlengBond` (`extends BlengOperation<BondState>`) | Initiates or removes system bond; await `.wait([Duration])` and observe sealed `BlengBondProgress` (`BlengBondStateProgress` / `BlengBondEndedProgress`) via `.nextState([Duration])`. |

### 4. GATT topology, characteristic/descriptor I/O & subscriptions

| API | Return type | Behavior |
|---|---|---|
| `session.services` / `sameSession(other)` | `List<BlengGattService>` / `bool` | Returns the service snapshot or compares discovery generations. I/O using a superseded session fails with `bleng.not_ready.gatt_not_ready`. |
| `session.awaitInvalidated([Duration timeout])` | `Future<void>` | Completes when this discovery generation becomes invalid. Late and repeated calls complete immediately after invalidation. |
| `service.uuid` / `kind` / `characteristics` | `String` / `BlengServiceKind` / `List<BlengGattCharacteristic>` | Service UUID, `primary \| secondary` kind, and child characteristics. |
| `characteristic.uuid` / `properties` / `descriptors` | `String` / `CharacteristicProperties` / `List<BlengGattDescriptor>` | Characteristic UUID, property flags, and descriptors. |
| `characteristic.beginRead()` | `BlengOperation<Uint8List>` | Reads characteristic value (zero-length `Uint8List(0)` is a valid empty read). |
| `characteristic.beginWrite(Uint8List value, WriteType type)` | `BlengOperation<void>` | Writes `withResponse` or `withoutResponse`. |
| `characteristic.beginSubscription([mode])` | `BlengSubscription` | Registers a bounded native lane (512 values or 128 KiB, whichever fills first) before submitting CCCD enable (`platformDefault`, `requireNotification`, `requireIndication`). |
| `subscription.waitUntilEnabled([Duration timeout])` / `cancelEnable()` | `Future<NotificationMode?>` / `Future<CancelOutcome>` | Resolves with actual negotiated mode, or requests cancellation of an in-flight enable. |
| `subscription.nextEvent([Duration timeout])` / `events()` | `Future<BlengSubscriptionEvent>` / `Stream<BlengSubscriptionEvent>` | Pulls or streams sealed `BlengSubscriptionValue` / `BlengSubscriptionEnded` events. |
| `subscription.beginDisable()` / `detach()` | `BlengOperation<void>` / `void` | Disables remote CCCD or detaches local Dart observation. |
| `descriptor.uuid` / `beginRead()` / `beginWrite(value)` | `String` / `BlengOperation<Uint8List>` / `BlengOperation<void>` | Reads or writes non-CCCD descriptors (direct writes to CCCD `0x2902` are refused; use `beginSubscription`). |

A `Service Changed` event, successful rediscovery or cache refresh, disconnect, or owner shutdown
invalidates the session. The link can stay connected. Discard the old handles and use the new
session, calling `connection.beginDiscoverGatt().wait()` if you need a fresh one.

Like `connection.awaitEnd()`, `session.awaitInvalidated()` defaults to 10 seconds and accepts
whole milliseconds from 1 ms through 24 hours. A `BlengOperationException` with `bleng.timeout`
ends only that wait. You can wait again on the same session.

**Reads and notifications on the same characteristic.** Once notifications are enabled, only
Android API 33+ supports reading that characteristic while subscribed. On older Android versions
and Apple platforms, disable notifications before reading. While enable or disable is pending,
writes to that characteristic queue and reads are rejected on all platforms. On Apple, rediscovery
after disable can return the same native object, which remains protected from reads. If so,
reconnect and discover again before reading. Explicit resubscription remains available.

A notification pull fetches up to 64 items from FFI. `nextEvent()` delivers independent byte copies
in order, then the end. Overlapping pulls fail with `delivery.pull_busy`. `detach()` drops unread
items and late batches without disabling notifications. Native overflow ends observation with
`BlengEndReason.overflowed`.

### 5. Adapter observation, device inventories & companion presence

| API | Return type | Behavior |
|---|---|---|
| `central.beginAdapterObservation()` | `BlengAdapterObservation` | Pull cursor + `.events()` stream of sealed `BlengAdapterSnapshotEvent` / `BlengAdapterEnded`. |
| `central.beginDeviceQuery(kind, [serviceUuids])` | `BlengOperation<List<DeviceRecord>>` | Queries `connected`, `bonded`, or `companion` inventories. |
| `central.adoptPeripheral(String key)` | `BlengPeripheral` | Synchronously adopts an owner-known `key` into a connectable `BlengPeripheral` without scanning. |
| `central.beginAdoptPlatform(String platformId)` | `BlengOperation<BlengPeripheral>` | Adopts an Apple `CBPeripheral` UUID or Android MAC address without scanning. |
| `central.beginCompanionPresence()` | `BlengCompanionPresence` | Pull cursor + `.events()` stream of sealed `BlengCompanionPresenceChanged` / `BlengCompanionPresenceEnded`. |

## Common tasks

### Streaming notifications with exhaustive `switch`

```dart
final sub = characteristic.beginSubscription();
await sub.waitUntilEnabled(const Duration(seconds: 5));

await for (final event in sub.events()) {
  switch (event) {
    case BlengSubscriptionValue(:final value):
      onPayload(value);
    case BlengSubscriptionEnded(:final end):
      // Terminal: requested, connectionClosed, gattInvalidated, overflowed, or ownerClosed.
      print('subscription ended: ${end.reason.name}');
  }
}
```

### Deduplicating repeated scan advertisements (`peripheral.key`)

Even with the default `BlengScanOptions(allowDuplicates: false)`, `scan.nextEvent()` / `scan.events()`
may legitimately emit multiple `BlengScanAdvertisement` events for the same physical device: the Rust
backend coalesces identical, RSSI-only, and subset repeats (up to 4,096 peers per session) while
still letting `SCAN_RSP` enrichments (such as `localName`, `serviceData`, or `manufacturerData`),
dynamic beacon updates, or fresh scan sessions through. Setting `allowDuplicates: true` forwards
every radio packet (for live RSSI meters or dynamic beacons).

Key your discovered-device map strictly by `ad.peripheral.key` (stable for the lifetime of one
`BlengCentral`), merge optional fields non-destructively, and stop scanning before submitting
`beginConnect()` so a follow-up `SCAN_RSP` packet never triggers a duplicate connect:

```dart
final seen = <String, BlengScanAdvertisement>{};

await for (final event in scan.events(pollTimeout: const Duration(seconds: 2))) {
  switch (event) {
    case BlengScanAdvertisement():
      final key = event.peripheral.key;
      final prev = seen[key];
      seen[key] = BlengScanAdvertisement(
        peripheral: event.peripheral,
        localName: event.localName ?? prev?.localName,
        advertisedServices: event.advertisedServices.isNotEmpty
            ? event.advertisedServices
            : (prev?.advertisedServices ?? const <String>[]),
        manufacturerData: event.manufacturerData.isNotEmpty
            ? event.manufacturerData
            : (prev?.manufacturerData ?? const <ManufacturerData>[]),
        serviceData: event.serviceData.isNotEmpty
            ? event.serviceData
            : (prev?.serviceData ?? const <BlengServiceData>[]),
        rssi: event.rssi ?? prev?.rssi,
        connectable: event.connectable ?? prev?.connectable,
      );
    case BlengScanEnded():
      break;
  }
}
```

### Observing passive peer disconnects (`awaitEnd`)

Every `BlengConnection` registers a retained connection-end lane at link establishment. Even if you
call `awaitEnd` after the link has already dropped, you still receive the exact `BlengEndReason`:

- `BlengEndReason.requested` — ended by a `beginDisconnect()` submitted on this connection;
- `BlengEndReason.unrequested` — peer disconnect, link supervision timeout, or radio toggle;
- `BlengEndReason.ownerClosed` — local `central.close()` retired observation.

### Handling unstable signal (out of range & back) and peer power-off

At the BLE Link Layer, walking out of range and sudden hard power-off behave identically: the OS
waits until the negotiated **Link Supervision Timeout** (typically a few seconds) expires before
reporting the drop. A graceful software power-off sends `LL_TERMINATE_IND` and drops within
milliseconds. In all cases, BLEngine reacts consistently across three surfaces:

1. **`connection.awaitEnd()`** returns `BlengEndReason.unrequested` (retained even for late callers;
   `end.failure?.platform` carries diagnostic OS status/error codes — branch only on `end.reason`).
2. **Every active `BlengSubscription`** terminates with `BlengEndReason.connectionClosed`.
3. **In-flight GATT reads, writes, or discoveries** throw `BlengOperationException` instead of
   hanging, and the old `BlengConnection` and `BlengGattSession` become permanently obsolete.

Do not confuse a `bleng.timeout` on `nextEvent()` with a broken link — it only means no new packets
arrived during the poll window (`.events()` retries idle timeouts automatically). Poll
`connection.beginReadRssi()` explicitly if your UI needs early weak-signal warnings.

Because `beginAutoConnect()` waits for peer availability only *before* link establishment and never
silently reconnects *after* a link ends, run a single-flight loop with exponential backoff and
re-discover GATT + re-subscribe on every new connection:

```dart
Future<void> maintainLink(
  BlengPeripheral peripheral, {
  required bool Function() isCancelled,
}) async {
  var backoff = const Duration(seconds: 1);
  while (!isCancelled()) {
    // 1. Let the OS wait in low power until the peer returns in range or powers back on.
    //    Keep `connectOp` if your UI needs a Cancel button calling `connectOp.cancel()`.
    final connectOp = peripheral.beginAutoConnect();
    final connection = await connectOp.wait(const Duration(seconds: 60));
    backoff = const Duration(seconds: 1);

    // 2. Always discover a fresh GATT topology and re-enable subscriptions on the new link.
    final session = await connection
        .beginDiscoverGatt()
        .wait(const Duration(seconds: 10));
    final sub = session.services.first.characteristics.first.beginSubscription();
    await sub.waitUntilEnabled(const Duration(seconds: 5));

    // 3. Wait until the link ends (supervision timeout, power-off, or local disconnect).
    final end = await connection.awaitEnd(const Duration(minutes: 5));
    if (end.reason != BlengEndReason.unrequested) {
      return; // explicit disconnect or ownerClosed
    }

    // 4. Exponential backoff prevents reconnect thrashing at the edge of radio range.
    await Future<void>.delayed(backoff);
    final nextSec = (backoff.inSeconds * 2).clamp(1, 30);
    backoff = Duration(seconds: nextSec);
  }
}
```

When a peer is powered off directly, `awaitEnd` reports `BlengEndReason.unrequested` and active
subscriptions emit `connectionClosed`. Either let `beginAutoConnect()` stay pending for the next
power-on (with a UI button calling `connectOp.cancel()`), or cap the wait (such as `60s` above) and
catch `BlengOperationException` (`error.failure.code == 'bleng.timeout'`) to fall back to manual
reconnect.

## Failure `domain` & `code` branching cheat-sheet

Always branch on `failure.code` (never parse `failure.message`, which is display-only):

| `domain` | `code` pattern | Meaning & recommended caller action |
|---|---|---|
| `input` | `invalid_timeout`, `invalid_mtu`, `invalid_phy`, `invalid_scan_options` | Rejected in Dart before FFI submission. Use a whole number of milliseconds in `1ms..24h` for `Duration` (fractional milliseconds are rejected, not truncated), `23..517` for `mtu`, and non-empty TX/RX masks for `PhyPreference`. |
| `observation` / `operation` | `bleng.timeout` | The caller's deadline elapsed. Retry `awaitInvalidated`, `awaitEnd`, `wait`, or `nextEvent` on the same handle. `.events()` retries idle pulls automatically. |
| `operation` | `bleng.cancelled` | Operation settled after an explicit `.cancel()` request. |
| `operation` | `bleng.operation_result_consumed` | The native result was already claimed. Do not repeat the command just to read its result. |
| `operation` / `submission` | `not_supported`, `*.not_supported` | Platform deliberately does not expose this capability (e.g. `beginRequestMtu` or `beginBond` on iOS/macOS); degrade gracefully. |
| `submission` | `bleng.not_ready.gatt_not_ready` | Addressed a superseded `BlengGattSession` after a newer `beginDiscoverGatt()` or `Service Changed` invalidation; re-discover GATT. |
| `delivery` | `delivery.detached`, `delivery.pull_busy` | Cursor was detached locally or a second concurrent `nextEvent` was issued on the same cursor. |
| `lifecycle` | `central.closed`, `central.busy` | Owner is closing/closed or another lifecycle transition is already in progress. |

## Platform permissions & configuration checklist

| Platform | Required app manifest / plist / entitlement declarations |
|---|---|
| **Android** (API 31+) | `BLUETOOTH_SCAN` (`android:usesPermissionFlags="neverForLocation"`) and `BLUETOOTH_CONNECT` (merged automatically from `flutter_bleng/android/src/main/AndroidManifest.xml`; request runtime grant before scanning/connecting). |
| **iOS** | `NSBluetoothAlwaysUsageDescription` in `ios/Runner/Info.plist`; add `UIBackgroundModes: [bluetooth-central]` if links/subscriptions must survive backgrounding or use CoreBluetooth state restoration. |
| **macOS** | `NSBluetoothAlwaysUsageDescription` in `macos/Runner/Info.plist` and `<key>com.apple.security.device.bluetooth</key><true/>` in `DebugProfile.entitlements` / `Release.entitlements`. |
