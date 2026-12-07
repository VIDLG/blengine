# `flutter_bleng` API Reference

[English](API.md) · [简体中文](API.zh.md)

Typed Dart API for BLEngine across **Android (API 31+)**, **iOS**, and **macOS**, built directly
over `crates/bleng-ffi` via `dart:ffi`.

> **TL;DR:** Call `await createBlengCentral()` once to assemble and start one native `BlengCentral`
> owner. Every `begin*` submits work synchronously and settles asynchronously through `.wait(timeoutMs)`
> (one-shot operations) or `.nextEvent(timeoutMs)` (bounded pull cursors). Branch exclusively on
> `failure.code`, never on `failure.message`, and call `await central.close()` for explicit teardown.

## Contents

- [5-step quickstart](#5-step-quickstart)
- [Core execution model](#core-execution-model)
- [Public capabilities](#public-capabilities)
  - [1. Session lifecycle (`createBlengCentral` & `BlengCentral`)](#1-session-lifecycle-createblengcentral--blengcentral)
  - [2. Scanning (`BlengScan` & `BlengScanStop`)](#2-scanning-blengscan--blengscanstop)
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
    // 2. Start a filtered or unfiltered scan and await its start receipt.
    final scan = central.beginScan(
      const ScanOptions(
        serviceUuids: <BluetoothUuid>[],
        allowDuplicates: false,
      ),
    );
    final started = await scan.waitUntilStarted(5000);
    if (started.failure != null) return;

    // 3. Pull one advertisement from the bounded scan cursor, then stop scanning.
    final next = await scan.nextEvent(5000);
    final stop = scan.beginStop().stop;
    if (stop != null) await stop.wait(5000);

    final ad = next.advertisement;
    if (ad == null) return;

    // 4. Connect, discover GATT topology, and read a characteristic.
    final connect = ad.peripheral.beginConnect().connect;
    if (connect == null) return;
    final linked = await connect.wait(10000);
    final connection = linked.connection;
    if (connection == null) return;

    final discovery = connection.beginDiscoverGatt().discovery;
    final discovered = await discovery?.wait(10000);
    final session = discovered?.session;
    if (session != null) {
      for (final service in session.services()) {
        for (final ch in service.characteristics()) {
          if (ch.properties().read) {
            final readResult = await ch.beginRead().read?.wait(5000);
            final Uint8List? bytes = readResult?.value;
            if (bytes != null) {
              // Handle read bytes...
            }
          }
        }
      }
    }

    await connection.beginDisconnect().disconnect?.wait(5000);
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
    Scan -->|"nextEvent"| Periph["BlengPeripheral"]
    Central -->|"adopt*"| Periph
    Periph -->|"beginConnect + wait"| Conn["BlengConnection"]
    Conn -->|"beginDiscoverGatt"| Gatt["BlengGattSession"]
    Gatt -->|"services()"| Svc["BlengGattService"]
    Svc -->|"characteristics()"| Char["BlengGattCharacteristic"]
    Char -->|"beginRead / Write"| IO["Typed Operation"]
    Char -->|"beginSubscription"| Sub["BlengSubscription"]
    Char -->|"descriptors()"| Desc["BlengGattDescriptor"]
```

| Shape | Examples | How to observe / settle |
|---|---|---|
| **Operation** (one-shot) | `beginConnect`, `beginDiscoverGatt`, `beginRead`, `beginWrite`, `beginReadRssi`, `beginQueryMtu`, `beginRequestMtu`, `beginBond`, `beginDeviceQuery` | Await `.wait(timeoutMs)` once; call `.cancel()` independently at any time before settlement |
| **Bounded Pull Cursor** (lane) | `BlengScan`, `BlengSubscription`, `BlengAdapterObservation`, `BlengCompanionPresence` | Await `.nextEvent(timeoutMs)` (one pull in flight per cursor; up to 64 buffered items drained per FFI crossing); `.detach()` ends local observation |
| **Retained End** | `connection.awaitEnd(timeoutMs)`, `bond.nextState(timeoutMs)` | Re-readable; even a late caller still observes the exact terminal reason (`requested`, `unrequested`, `ownerClosed`) |

1. **Submission (`begin*`) ≠ BLE completion (`wait`)**: `begin*` validates inputs and submits a
   command to the Rust `Bleng` actor, returning an operation handle (with `.wait(timeoutMs)` and
   `.cancel()`) or a bounded pull cursor. Always await `.wait(timeoutMs)` (or `.waitUntilStarted` /
   `.waitUntilEnabled`) for the actual BLE outcome.
2. **Failures are structured data (`BlengFailureInfo`)**: after `createBlengCentral()` / `beginScan`,
   operation results carry an optional `BlengFailureInfo? failure` (`domain`, `code`, `message`,
   optional `platform`). Branch strictly on `failure.code` (for example `'bleng.timeout'`,
   `'bleng.cancelled'`, or `code.endsWith('.not_supported')`), never on `message`.
3. **Bounded pull cursors (`nextEvent`)**: streams (`BlengScan`, `BlengSubscription`,
   `BlengAdapterObservation`, `BlengCompanionPresence`) pull at most one pending call at a time.
   Under the hood, `BlengScan` and `BlengSubscription` drain up to 64 already-queued items per FFI
   crossing and buffer them in Dart so UI isolate frame work does not overflow the Rust lane. If a
   consumer stops pulling altogether and the Rust backlog fills up, the stream terminates fail-closed
   with `ended.reason == BlengEndReason.overflowed`.
4. **Cancellation is a request receipt, never rollback**: `cancel()` returns a `BlengReceipt` whose
   `outcome` (`CancelOutcome`) reports whether cancellation was `requested`, `notInFlight`, or
   `notCancellable`. Await the operation's own `wait` to observe its settled terminal.

## Public capabilities

### 1. Session lifecycle (`createBlengCentral` & `BlengCentral`)

| API | Return type | Behavior |
|---|---|---|
| `createBlengCentral({lifecycle, centralFactory})` | `Future<BlengCentral>` | Bootstraps the native plugin (`ensureReady`), builds `Central.nativeAndroid()` or `Central.nativeApple()`, registers the retention token (`hold`) **before** startup, and starts the owner. Throws `BlengOperationException` (or `BlengStartupCleanupException` if cleanup remained incomplete). |
| `central.adapter` / `central.initialize()` | `AdapterSnapshot` / `BlengStartResult` | Point-in-time startup `AdapterSnapshot` (`state`, `scanAuthorization`, `connectionAuthorization`, `name`), or `submissionUnavailable` once closed. |
| `central.close()` | `Future<BlengCloseResult>` | Idempotently drains the Rust owner, retires the native retention token, and reports `BlengCloseResult(closed: bool, failure: BlengFailureInfo?)`. |

### 2. Scanning (`BlengScan` & `BlengScanStop`)

| API | Return type | Behavior |
|---|---|---|
| `central.beginScan(ScanOptions options)` | `BlengScan` | Submits a filtered or unfiltered scan (`serviceUuids`, `allowDuplicates`, `manufacturerData`, `serviceData`, `namePrefix`). |
| `scan.waitUntilStarted(int timeoutMs)` | `Future<BlengReceipt>` | Single-consumer receipt confirming the OS radio scanner actually started. |
| `scan.cancelStart()` | `Future<BlengReceipt>` | Requests cancellation of an in-flight scan startup. |
| `scan.nextEvent(int timeoutMs)` | `Future<BlengScanNext>` | Pulls one `{ advertisement?, ended?, failure? }` item (draining up to 64 ready ads per FFI batch). |
| `scan.beginStop()` | `BlengScanStopSubmission` | Submits radio scan stop; await `stop?.wait(timeoutMs)` (or `stop?.cancel()`). |
| `scan.isScanning()` | `bool` | Reports whether the scan cursor currently considers the session active. |
| `scan.detach()` / `scan.dispose()` | `void` | Ends local Dart observation only; **does not stop** the underlying OS radio scan. |

### 3. Peripherals, connections & link controls

| API | Return type | Behavior |
|---|---|---|
| `peripheral.key()` / `localName()` / `samePeripheral(other)` | `String` / `String?` / `bool` | Owner-scoped peripheral identity and latest advertised name. |
| `peripheral.beginConnect()` / `beginAutoConnect()` | `BlengConnectSubmission` | Direct one-shot connect or standing background auto-connect; await `connect?.wait(timeoutMs)` → `BlengConnectResult({ connection?, failure? })` or call `connect?.cancel()`. |
| `connection.localName()` / `isConnected()` / `sameConnection(other)` | `String?` / `bool` / `bool` | Synchronous link metadata on an active `BlengConnection`. |
| `connection.awaitEnd(int timeoutMs)` | `Future<BlengConnectionNext>` | Retained link-end fact (`requested`, `unrequested`, `ownerClosed`); re-readable even after disconnect. |
| `connection.beginDisconnect()` | `BlengDisconnectSubmission` | Initiates explicit disconnect; await `disconnect?.wait(timeoutMs)`. |
| `connection.beginDiscoverGatt()` | `BlengGattDiscoverySubmission` | Discovers services/characteristics/descriptors; await `discovery?.wait(timeoutMs)` → `BlengGattSession`. |
| `connection.beginReadRssi()` | `BlengRssiSubmission` | Reads live link RSSI in dBm (`0` and negative values are valid readings). |
| `connection.beginQueryMtu()` / `beginRequestMtu(int mtu)` | `BlengMtuSubmission` | Queries current ATT MTU or requests negotiation (`23..517`; returns `*.not_supported` on Apple). |
| `connection.beginSetConnectionPriority(priority)` | `BlengPrioritySubmission` | Requests Android connection interval priority (`balanced`, `high`, `lowPower`). |
| `connection.beginGattCacheRefresh()` | `BlengCacheRefreshSubmission` | Requests Android GATT cache refresh (returns `*.not_supported` on Apple). |
| `connection.beginBond({pin})` / `beginRemoveBond()` | `BlengBondSubmission` | Initiates or removes system bond; await `bond?.wait(timeoutMs)` and observe progress via `bond?.nextState(timeoutMs)`. |

### 4. GATT topology, characteristic/descriptor I/O & subscriptions

| API | Return type | Behavior |
|---|---|---|
| `session.services()` / `sameSession(other)` | `List<BlengGattService>` / `bool` | Enumerates discovered services. Each `beginDiscoverGatt()` mints a new session generation; stale sessions fail closed with `bleng.not_ready.gatt_not_ready`. |
| `service.uuid()` / `kind()` / `characteristics()` | `String` / `BlengServiceKind` / `List<BlengGattCharacteristic>` | Service UUID, `'primary' \| 'secondary'` kind, and child characteristics. |
| `characteristic.uuid()` / `properties()` / `descriptors()` | `String` / `CharacteristicProperties` / `List<BlengGattDescriptor>` | Characteristic metadata, property flags (`read`, `write`, `writeWithoutResponse`, `notify`, `indicate`), and descriptors. |
| `characteristic.beginRead()` | `BlengReadSubmission` | Reads characteristic value; `read?.wait(timeoutMs)` yields `Uint8List? value` (zero-length `Uint8List(0)` is a valid empty read). |
| `characteristic.beginWrite(Uint8List value, WriteType type)` | `BlengWriteSubmission` | Writes `withResponse` or `withoutResponse`; `write?.wait(timeoutMs)` confirms local/ATT completion receipt. |
| `characteristic.beginSubscription([mode])` | `BlengSubscription` | Registers a 64-item / 16-KiB fail-closed lane before submitting CCCD enable (`platformDefault`, `notify`, or `indicate`). |
| `subscription.waitUntilEnabled(int timeoutMs)` | `Future<BlengSubscriptionResult>` | Resolves with actual negotiated `{ mode?, failure? }`. |
| `subscription.nextEvent(int timeoutMs)` | `Future<BlengSubscriptionNext>` | Pulls `{ value?, ended?, failure? }` (batched up to 64 payloads per FFI call). |
| `subscription.beginDisable()` / `detach()` | `BlengSubscriptionDisableSubmission` / `void` | Disables remote CCCD (`disable?.wait(timeoutMs)`) or detaches local Dart observation. |
| `descriptor.uuid()` / `beginRead()` / `beginWrite(value)` | `String` / `BlengReadSubmission` / `BlengWriteSubmission` | Reads or writes non-CCCD descriptors (direct writes to CCCD `0x2902` are refused; use `beginSubscription`). |

### 5. Adapter observation, device inventories & companion presence

| API | Return type | Behavior |
|---|---|---|
| `central.beginAdapterObservation()` | `BlengAdapterObservationSubmission` | Bounded pull cursor (`nextEvent(timeoutMs)`, `detach()`) for live radio power and permission transitions after startup. |
| `central.beginDeviceQuery(kind, [serviceUuids])` | `BlengDeviceQuerySubmission` | Queries `connected`, `bonded`, or `companion` inventories (`query?.wait(timeoutMs)` → `List<DeviceRecord>`). |
| `central.adoptPeripheral(String key)` | `BlengPeripheralAdoptSubmission` | Synchronously adopts an owner-known `key` into a connectable `BlengPeripheral` without scanning. |
| `central.adoptPlatform(String platformId)` | `BlengPlatformAdoptSubmission` | Adopts an Apple `CBPeripheral` UUID or Android MAC address (`adoption?.wait(timeoutMs)` → `BlengPeripheral`). |
| `central.beginCompanionPresence()` | `BlengCompanionPresenceSubmission` | Bounded pull cursor (`nextEvent(timeoutMs)`, `detach()`) for Android `CompanionDeviceService` appear/disappear events. |

## Common tasks

### Continuous notification loop with quiet-window handling

A `bleng.timeout` on `nextEvent(timeoutMs)` only means no packet arrived within `timeoutMs` — the
subscription is still active and you can pull again immediately:

```dart
while (true) {
  final step = await subscription.nextEvent(5000);
  if (step.value != null) {
    onPayload(step.value!);
    continue;
  }
  if (step.ended != null) {
    // Terminal: requested, connectionClosed, gattInvalidated, overflowed, or ownerClosed.
    break;
  }
  if (step.failure?.code == 'bleng.timeout') {
    continue;
  }
  throw BlengOperationException(step.failure!);
}
```

### Observing passive peer disconnects (`awaitEnd`)

Every `BlengConnection` registers a retained connection-end lane at link establishment. Even if you
call `awaitEnd` after the link has already dropped, you still receive the exact `BlengEndReason`:

- `BlengEndReason.requested` — ended by a `beginDisconnect()` submitted on this connection;
- `BlengEndReason.unrequested` — peer disconnect, link supervision timeout, or radio toggle;
- `BlengEndReason.ownerClosed` — local `central.close()` retired observation.

## Failure `domain` & `code` branching cheat-sheet

Always branch on `failure.code` (never parse `failure.message`, which is display-only):

| `domain` | `code` pattern | Meaning & recommended caller action |
|---|---|---|
| `input` | `invalid_timeout`, `invalid_mtu`, `invalid_scan_options` | Rejected in Dart before FFI submission; fix caller argument bounds (`timeoutMs` in `1..86400000`, `mtu` in `23..517`). |
| `observation` / `operation` | `bleng.timeout` | On `nextEvent`: quiet observation window (pull again). On `wait`: caller deadline elapsed (native work may still finish; cancel or close as needed). |
| `operation` | `bleng.cancelled` | Operation settled after an explicit `.cancel()` request. |
| `operation` / `submission` | `not_supported`, `*.not_supported` | Platform deliberately does not expose this capability (e.g. `beginRequestMtu` or `beginBond` on iOS/macOS); degrade gracefully. |
| `submission` | `bleng.not_ready.gatt_not_ready` | Addressed a superseded `BlengGattSession` after a newer `beginDiscoverGatt()` or `Service Changed` invalidation; re-discover GATT. |
| `delivery` | `delivery.detached`, `delivery.pull_busy` | Cursor was detached locally or a second concurrent `nextEvent` was issued on the same cursor. |
| `lifecycle` | `submissionUnavailable`, `central.closed`, `central.busy` | Owner is closing/closed or another lifecycle transition is already in progress. |

## Platform permissions & configuration checklist

| Platform | Required app manifest / plist / entitlement declarations |
|---|---|
| **Android** (API 31+) | `BLUETOOTH_SCAN` (`android:usesPermissionFlags="neverForLocation"`) and `BLUETOOTH_CONNECT` (merged automatically from `flutter_bleng/android/src/main/AndroidManifest.xml`; request runtime grant before scanning/connecting). |
| **iOS** | `NSBluetoothAlwaysUsageDescription` in `ios/Runner/Info.plist`; add `UIBackgroundModes: [bluetooth-central]` if links/subscriptions must survive backgrounding or use CoreBluetooth state restoration. |
| **macOS** | `NSBluetoothAlwaysUsageDescription` in `macos/Runner/Info.plist` and `<key>com.apple.security.device.bluetooth</key><true/>` in `DebugProfile.entitlements` / `Release.entitlements`. |
