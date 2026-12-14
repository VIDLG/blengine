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

Adapter loss ends scans and links. A transition below `PoweredOff` invalidates cached peripherals
and their IDs. Every retired link, including an idle one, leaves its peer identifier quarantined.
Within a manager generation, only `didDisconnect` or `didFailToConnect` clears this quarantine.
Waiting or retrieving the same peer again cannot unlock it.

After a usable adapter reports `PoweredOff` or `Resetting` and returns to authorized `PoweredOn`
with missing link terminals, the backend attempts one native manager replacement inside the same
owner. The serial queue rechecks for late terminals, active work and iOS-restored peers or scans.
These prevent replacement. The backend invalidates cached peripheral IDs before releasing the old
manager. If the OS still retains it, the backend reattaches it and keeps quarantine in force.
This prevents reuse of a live restoration identifier. A new manager has its own delegate, so queued
callbacks from the old one cannot modify the new generation.

During the transition new work returns `BackendUnavailable`. A replacement that misses its first
state update within the configured watchdog interval reports one `Timeout` backend error. Admission
still requires an actual state update. Once available, retrieve or discover the peer again and
explicitly connect, discover GATT and subscribe. No operations are replayed. If a valid handle
still returns `InvalidState` because the original manager lacks a terminal, other peers remain
usable. Dispose the owner and start fresh if necessary. Never reuse handles across owners.

## Serialized I/O and watchdogs

Each link owns an [`OperationLane`](../../crates/bleng-backend-kit/src/lane.rs) and a
[`WatchdogSlot`](../../crates/bleng-backend-kit/src/timer.rs). Commands only enqueue; the lane is driven
after enqueue and after each native callback. Cancellation withdraws queued operations
(`CancelOutcome::Requested`) and reports `NotCancellable` for active ATT/disconnect/discovery
operations. Cancelling a pending connect parks a same-peer retry until the native terminal arrives.
If the drain times out (at most 2 s), that retry fails with `Timeout`.

Each connection admits up to 1,024 active and queued I/O operations combined, including subscription
transitions. At capacity, the backend rejects new I/O with `ResourceExhausted` before acceptance
and emits no event. Cancelling a queued operation frees its slot immediately.

On a single characteristic, queued and active reads exclude subscription changes. Reads during
an enable, active subscription or disable, duplicate enables and disables without a matching active
owner return `InvalidState` synchronously with no events. Writes remain available. CoreBluetooth
shares one callback for reads and notifications. After a successful disable, the backend drops
unrouted values and rejects reads on that native object for the rest of the link, including
rediscoveries that reuse it. A different object with the same UUID can be read if CoreBluetooth
has stopped notifying. Re-enabling the same subscription target remains possible. If rediscovery
keeps returning the protected object, explicitly reconnect and discover again before reading.
Weak identities are bounded to 1,024 live sources per connection. At capacity a new notification
source returns `ResourceExhausted`. Existing sources and other connections remain independent.

RSSI can queue behind a live discovery. The discovery retains its native slot and watchdog,
and an orphaned discovery blocks new requests until its callback drains or the link retires.

Rediscovery requires all subscriptions to be disabled. Cancelling a queued disable leaves the
subscription active. Discovery owns the link's I/O lane while it builds a replacement database.
The previous session and attribute handles stay committed until discovery succeeds or CoreBluetooth
explicitly invalidates the services. `didModifyServices:` retires the session's discovery and I/O
with their own terminals, ends every subscription, then publishes one `GattInvalidated` (only for a
committed session); the link stays up. A read/write CoreBluetooth was still executing is kept as
the lane's fenced orphan, so its late reply is absorbed rather than taken for the next operation's.
An invalidated discovery still blocks new I/O, including RSSI, with `InvalidState` until its late
callback drains or the watchdog retires the link.


Every active operation, write-capacity wait, discovery and orphan fence arms a 30 s watchdog
(`with_io_timeout` changes it). Disarming removes the deadline immediately from the timer thread.
Expiry of a request CoreBluetooth accepted is fail-closed (`Timeout` on active, `OperationAborted`
on queued, link retired, native cancel); a write parked for capacity was never sent, so its expiry
fails only that write. An orphaned discovery or I/O timeout also retires the link. After a cancel-drain
or disconnect timeout the peripheral identifier stays quarantined until `didFailToConnect` or
`didDisconnect` arrives or the manager generation ends. Active and quarantined peers share a bounded
budget: exhaustion rejects new links rather than evicting an undrained identifier.

## Real-controller and real-fixture tests

The macOS recovery tests inject link loss while leaving the radio on. With DK-A advertising and
Bluetooth access granted, they exercise real manager replacement, rediscovery and GATT readback,
plus the fallback when the old manager remains retained. Run them serially under the process lease.

```sh
pixi run cargo test -p bleng-backend-apple --lib recovery_rf_tests -- --ignored --test-threads=1
```

```sh
pixi run cargo test -p bleng-backend-apple --test rf_scan -- --ignored --nocapture
pixi run cargo test -p bleng-backend-apple --test rf_gatt -- --ignored --nocapture
pixi run just peripheral::apple-watchdog
```

All three are `#[ignore]` integration tests requiring the Mac Bluetooth controller and are outside `just verify`. The GATT test needs an advertising fixture. `peripheral::apple-watchdog` owns a fresh, attested DK-A session. Run it with DK-A idle and Bluetooth permission granted to the test binary. It arms the read only after GATT discovery, requires the firmware to confirm HELD, checks the production 30 s watchdog and verifies link retirement and resource cleanup. Evidence stays in `.work/desktop-radio/watchdog-<uuid>/`. CoreBluetooth may end the link near the same 30 s ATT deadline. A `Connection` terminal fails the watchdog test. The separate `pixi run just peripheral::apple-watchdog control` run uses 5 s to exercise backend retirement ahead of that race. Both require the native link to end and the same ticket to retire before disposal.
