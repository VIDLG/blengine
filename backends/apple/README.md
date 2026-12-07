# `bleng-backend-apple` — the Rust CoreBluetooth backend

[English](README.md) · [简体中文](README.zh-CN.md)

`bleng-core` owns the canonical contract; this crate is the single implementation of
[`bleng_core::BleBackend`](../../crates/bleng-core/src/backend.rs) for `target_vendor = "apple"` (macOS and
iOS). Every shipped Apple surface (the desktop host, the Tauri plugin, the React Native iOS image,
and the Flutter iOS/macOS plugin) assembles this backend.

The crate is a **platform backend**, not a portable library: it compiles only on Apple targets and
pulls in `objc2`, `objc2-foundation`, `objc2-core-bluetooth` and `dispatch2`. On any other host the
crate is empty.

## Shape

| Module | Responsibility |
| --- | --- |
| `native` | Retained Objective-C handles and the serial dispatch queue, with the `Send`/`Sync` wrappers their access discipline requires |
| `lease` | One CoreBluetooth controller owner per process (backed by `bleng_backend_kit::lease::ProcessLease`) |
| `mapper` | CoreBluetooth values → canonical values (UUIDs, advertisement fields, properties, error categories) |
| `model` | Identity indexes, link lifecycles, `OperationLane`, `WatchdogSlot`, and `ScanTracker` state |
| `shared` | `Shared<State>` wrapper, watchdog expiry, and scan option matching |
| `connection` | Adapter availability transitions, connect/disconnect lifecycle, and `didModifyServices:` invalidation |
| `discovery` | Step-by-step CoreBluetooth GATT discovery state machine |
| `gatt` | Serialized per-link GATT I/O driver, callbacks, and cancellation |
| `delegate` | Objective-C `CBCentralManagerDelegate` and `CBPeripheralDelegate` bridge |
| `restore` | iOS `UIBackgroundModes` (`bluetooth-central`) state-restoration rule |
| `backend` | `BleBackend` dispatch, resource accounting, and shutdown |

Threading rule: CoreBluetooth callbacks arrive on the crate's own serial dispatch queue, commands
may arrive from any thread, watchdog expiries run on the timer thread, and all three take the same
mutex. Every message to a CoreBluetooth object is sent while that mutex is held (dispose and
watchdog teardown included); only retain/release happens outside it. Events are collected under
the lock and delivered after it is released, because the sink is caller-owned and must never be
called back into synchronously. A panic in a delegate method is contained before it reaches
Objective-C: it is logged, published as `BackendError`, and a connected link the callback named is
retired like a watchdog expiry.

```mermaid
sequenceDiagram
    participant Caller as Caller Thread
    participant Lock as Shared State Mutex
    participant CB as CoreBluetooth Queue (objc2)
    participant Timer as WatchdogSlot Thread
    participant Sink as Engine Event Ingress

    Caller->>Lock: lock + enqueue on OperationLane
    Lock->>CB: send Objective-C msg + arm 30s Watchdog
    Lock-->>Caller: unlock
    CB->>Lock: delegate callback (catch_unwind)
    Lock->>Timer: immediate disarm + collect BleEvents
    Lock-->>CB: unlock
    CB->>Sink: deliver BleEvents outside lock
```

## Capabilities

Implemented: capabilities, adapter snapshot/availability, scan start/stop with the canonical
filter, connect/disconnect, GATT discovery, characteristic read/write (with and without response,
including CoreBluetooth's write-capacity gate), notification enable/disable, descriptor read/write
(a direct 0x2902 write is refused, as CoreBluetooth asserts on it), RSSI, MTU query, connected-device
inventory, platform-identity adoption, and iOS state restoration request + peer retention (restored
peers are retained, pinned and delegated; a restored scan is stopped; a restored link is not
represented as a connection until the host `connect`s it).

Refused as `NotSupported`: radio power control, explicit MTU requests, connection priority,
bonding, GATT-cache invalidation, and companion associations.

## Serialized I/O and watchdogs

Each link owns an [`OperationLane`](../../crates/bleng-backend-kit/src/lane.rs) and a
[`WatchdogSlot`](../../crates/bleng-backend-kit/src/timer.rs). Commands only enqueue; the lane is driven
after enqueue and after each native callback. Cancellation withdraws queued operations
(`CancelOutcome::Requested`) and reports `NotCancellable` for active ATT/connect/disconnect/discovery
operations.

Discovery owns its link's I/O lane while it builds a replacement database. The previous session,
attribute handles and subscriptions stay committed until discovery succeeds or CoreBluetooth
explicitly invalidates the services. `didModifyServices:` retires the session's discovery and I/O
with their own terminals, ends every subscription, then publishes one `GattInvalidated` (only for a
committed session); the link stays up. A read/write CoreBluetooth was still executing is kept as
the lane's fenced orphan, so its late reply is absorbed rather than taken for the next operation's.

A read on a characteristic that is also notifying is allowed; CoreBluetooth reports both through
`didUpdateValue`, so the first update after the read is attributed to the read (see `gatt.rs`).

Every active operation, write-capacity wait, discovery and orphan fence arms a 30 s watchdog
(`with_io_timeout` changes it). Disarming removes the deadline immediately from the timer thread.
Expiry of a request CoreBluetooth accepted is fail-closed (`Timeout` on active, `OperationAborted`
on queued, link retired, native cancel); a write parked for capacity was never sent, so its expiry
fails only that write, and an orphan fence's expiry only lifts the fence.

## Real-controller and real-fixture tests

```sh
pixi run cargo test -p bleng-backend-apple --test rf_scan -- --ignored --nocapture
pixi run cargo test -p bleng-backend-apple --test rf_gatt -- --ignored --nocapture
pixi run cargo test -p bleng-backend-apple --test rf_timeout -- --ignored --nocapture
```

All three are `#[ignore]` integration tests requiring the Mac Bluetooth controller (and the
nRF52840 multifunction fixture for `gatt`/`watchdog`) and are never part of `just verify`.
