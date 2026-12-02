# blehub-apple — the Rust CoreBluetooth backend

`blehub` owns the canonical contract; this crate is one implementation of
[`blehub::BleBackend`](../crates/blehub/src/backend.rs) for `target_vendor = "apple"`. It replaces
the Swift `BleHubApple` backend (still present at `platforms/apple` until the Rust one has passed
the same RF sequences) and, eventually, the Swift/UniFFI handoff that sits between a Rust host and
the platform.

The crate is a **platform backend**, not a portable library: it compiles only on Apple targets and
pulls in `objc2`, `objc2-foundation`, `objc2-core-bluetooth` and `dispatch2`. On any other host the
crate is empty.

## Shape

| Module | Responsibility |
| --- | --- |
| `native` | Retained Objective-C handles and the serial dispatch queue, with the `Send`/`Sync` wrappers their access discipline requires |
| `lease` | One CoreBluetooth controller owner per process |
| `mapper` | CoreBluetooth values → canonical values (UUIDs, advertisement fields, properties, error categories) |
| `model` | Identity indexes, link lifecycles, one GATT discovery in progress |
| `shared` | The mutex-guarded state plus the `CBCentralManager`/`CBPeripheral` delegate |
| `backend` | `BleBackend` dispatch and shutdown |

Threading rule: CoreBluetooth callbacks arrive on the crate's own serial dispatch queue, commands
may arrive from any thread, and both take the same mutex. Events are collected under the lock and
delivered after it is released, because the sink is caller-owned and must never be called back into
synchronously.

## What this first milestone covers

Implemented against macOS: capabilities, adapter snapshot/availability, scan start/stop with the
canonical filter, connect/disconnect, GATT discovery, characteristic read/write (with and without
response, including CoreBluetooth's write-capacity gate), notification enable/disable, descriptor
read/write (a direct 0x2902 write is refused, as CoreBluetooth asserts on it), RSSI, MTU query,
connected-device inventory and platform-identity adoption.

Refused as `NotSupported`, matching the Swift backend: radio power control, explicit MTU requests,
connection priority, bonding, GATT-cache invalidation and companion associations.

Deliberately not yet implemented (next milestones): iOS background state restoration beyond
retaining restored peers, and the parity harness that replays `tests/scenes/*.json` through both
backends.

## Serialized I/O and watchdogs

Each link owns a queue of accepted operations and at most one active operation. Commands only
enqueue; the lane is driven after enqueue and after each native callback. This is what makes
cancellation meaningful (a queued operation can be withdrawn and answers `CancelOutcome::Requested`,
while a submitted ATT request answers `NotCancellable`) and what keeps a write-without-response
behind CoreBluetooth's `canSendWriteWithoutResponse` gate.

Every active operation and every discovery arms a 30 s watchdog (`with_io_timeout` changes it). A
lost callback therefore becomes a typed timeout instead of a caller that waits forever. Expiry is
fail-closed, mirroring the Swift orchestration: the active operation reports `Timeout`, queued work
reports `OperationAborted`, subscriptions are dropped and CoreBluetooth is asked to cancel the link.
A late native callback can never complete a new operation, because the link's lane is already empty
and the connection is marked as being retired.

The watchdogs run on one OS thread (`timers`), not on the CoreBluetooth queue. `tests/shutdown.rs`
asserts that disposing the hub does not block on that thread; the first version of this service
did hang there, because the sender was kept alive through the join.

One more gap: the timeout path is structurally complete but has no real-RF run yet. Exercising it
needs the fixture's read-hold image under an attested session, which is the next RF fixture step.

## Real-controller smoke test

```sh
pixi run just apple rust-backend-smoke
```

It assembles `BleHub` around `AppleBackend`, waits for the adapter snapshot, scans for five seconds
and asserts at least one advertisement. It needs the Mac's Bluetooth controller and a one-time
privacy grant for the test binary; it is never part of `just verify`.

Measured 2026-11-30 on macOS: `adapter=PoweredOn`, `scan_authorization=Authorized`, 130
advertisements in 5 s.

## Real-fixture GATT sequence

```sh
pixi run just apple rust-backend-gatt a
```

It mints a persistent fixture session for DK slot `a`, starts the provider-owned fixture with the
notification handshake, runs `tests/rf_gatt.rs`, and releases the fixture. The sequence covers
scan-by-name, connect, GATT discovery, read (`BleHub`), write plus read-back, subscribe, a real
peer-written notification (`ef`, with the fixture's `value-applied` receipt), RSSI, MTU, the
connected inventory and disconnect. It is physical control and never part of a gate.

Both recipes need the DK powered; `just peripheral::nrf52840-inventory` is the read-only check that
it is enumerated.
