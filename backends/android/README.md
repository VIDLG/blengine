# `bleng-backend-android` — the Rust Android backend

[English](README.md) · [简体中文](README.zh-CN.md)

`backends/android` implements `bleng_core::BleBackend` for Android behind a **thin Java seam**.
Android exposes BLE only through Java framework classes (`BluetoothManager`, `BluetoothAdapter`,
`BluetoothLeScanner`, `BluetoothGatt`, …), so the seam is not removable; everything else is Rust.

| Layer | Owns |
|---|---|
| `src/backend.rs` | `BleBackend` dispatch, process lease, `Drop`/disposal, resource accounting, and out-of-lock JNI orchestration |
| `src/link.rs` | Per-link lifecycle (`Connecting` / `Connected` / `Disconnecting`), discovery commit, Service Changed invalidation, and connection callbacks |
| `src/topology.rs` | Discovered GATT topology tree and descriptor addressing |
| `src/io.rs` | Per-link `OperationLane`, out-of-lock `NativeAction`/`IoDispatch` planning, ATT callbacks, and cancellation |
| `src/bond.rs` | Pending bond tracking and `ACTION_BOND_STATE_CHANGED` terminal classification |
| `src/companion.rs` | Companion-device presence publication onto the shared identity index |
| `src/model.rs` | Shared state (`State`, `ScanTracker`, `IdentityIndex`, `WatchdogSlot` expiry) |
| `src/scan.rs` | Scan start/settle around the framework call, `onScanFailed`, and the 5-starts-per-30 s throttle |
| `src/jni_bridge.rs` | JVM/`Context` registry, out-of-lock `execute_actions`/`drive_io_loop`, bond-receiver reconciliation, and panic-contained JNI callback entries |
| `src/mapper.rs` | Pure value/blob decoding and ATT vs HCI/GATT status mapping (unit-tested on host) |
| `java/dev/blengine/bleng/rust/BlengSeam.java` | Thread-safe mechanical Java seam with API 33+ overloads and characteristic lookup cache |
| `java/dev/blengine/bleng/rust/CompanionDeviceService.java` | Platform-bound companion presence receiver (API 31-32 address overloads, API 33+ `AssociationInfo`, API 36 presence events) |

## Threading and locking discipline

Commands and Java callbacks share one `bleng_backend_kit::shared::Shared<State>` mutex. State
transitions under the lock never call JNI directly: they collect `Vec<BleEvent>` and
`Vec<NativeAction>` (or `IoDispatch`), release the mutex, push events to the ingress, and execute
JNI calls outside the lock. That prevents Binder re-entrancy deadlocks and makes every state
machine path host-testable on macOS without a JVM.

Two gates serialize what must not interleave *across* a framework call, and neither is ever held
with the state lock nor taken by a framework callback: the scan gate (start, stop and disposal, so a
stop cannot slip between a start's registration and its framework call and orphan a platform scan)
and the bond-receiver gate (the receiver is reconciled against the pending-bond set, so a completion
that empties the set cannot unregister it after a new request registered it).

While the adapter is powered on, an observed loss of SCAN permission ends scanning only; loss of
CONNECT retires links and pending bonds. Radio loss retires both. Restoring access does not restart
any work. These transitions require a live process and an observed snapshot, not just an OS setting.

For an established link, synchronous disconnect refusal ends the command immediately.
`SecurityException` maps to `Permission`, and `IllegalStateException` or a missing client maps
to `InvalidState`. Accepted requests still wait for the callback or watchdog. Cleanup is best
effort and always attempts `close()` even if `disconnect()` throws. Rebuild Java and Rust
together because the private `disconnectGatt` JNI descriptor changed from `(J)V` to `(J)I`.

Each scan uses a process-unique callback ID for results, failures and stop requests. A scan-manager
failure unregisters the original callback before reporting the error. When service invalidation
leaves discovery or I/O awaiting a native reply, expiry of the orphan watchdog closes that GATT
client; a retry requires a new connection.

Each connection admits up to 1,024 active and queued I/O operations combined, including subscription
transitions. At capacity, the backend rejects new I/O with `ResourceExhausted` before acceptance
and emits no event. Cancelling a queued operation frees its slot immediately.

A queued or active read excludes a subscription change on the same characteristic in either order.
On API 33+ the read and notification callbacks supply independent byte arrays, so a stable
subscription permits an explicit read. Older callbacks use the characteristic's mutable value and
require exclusive access. Conflicts, duplicate enables and disables without a matching owner return
`InvalidState` before JNI submission and emit no events. Writes can queue during a transition.
RSSI and MTU negotiation can queue behind live discovery. A pending orphan callback still blocks
admission until it drains. The discovery request retains its own watchdog and native slot.

Disable all subscriptions before rediscovery. Cancelling a queued disable keeps the subscription
active. Failed discovery preserves the previous session unless the platform invalidated it. Repeated
UUIDs are valid; duplicate characteristic instance IDs cannot identify callbacks and are rejected.

JNI calls attach Rust-owned threads permanently and run inside a local reference frame; no error
path leaves a Java exception pending; every `extern "system"` entry contains panics.

```mermaid
sequenceDiagram
    participant Caller as Rust Command / Binder Callback
    participant Lock as Shared State Mutex
    participant Sink as Engine Event Ingress
    participant JNI as BlengSeam.java (JNI)

    Caller->>Lock: lock + transition pure Rust state
    Lock-->>Caller: unlock with BleEvents + NativeActions
    Note over Lock,JNI: Zero JNI calls while holding State lock (prevents Binder deadlocks)
    Caller->>Sink: push collected BleEvents
    Caller->>JNI: execute NativeActions outside lock
```

## How the app wires it

1. `BlengSeam.initialize(applicationContext)` — one call per process, before any backend.
2. `bleng_backend_android::AndroidBackend::new()` — fails at assembly if that call never happened, and
   refuses a second backend in the same process via `bleng_backend_kit::lease::ProcessLease`.

The seam class belongs to this crate, not to a host App. The Tauri plugin's Android module and the
`dev.blengine:bleng` AAR (consumed by both React Native and Flutter) compile directly from `java/`.

## Capabilities

Implemented: adapter snapshot and live permission refresh, filtered LE scanning (service UUIDs,
name/RSSI/manufacturer/service-data, `allow_duplicates`, `connectable` true/false/unknown, scanner
tuning, `onScanFailed` error reporting, and a typed `ResourceExhausted` refusal of a sixth start
inside Android's 30 s window, which the platform would otherwise silently degrade), direct and
standing `auto_connect` connections, GATT discovery, Service Changed (`onServiceChanged`, API 31+:
the session's discovery and attribute I/O retire with terminals, its subscriptions end, then
`GattInvalidated`), characteristic read/write (property-validated, API 33+ value-carrying
overloads), descriptor read/write (direct 0x2902 refused), notifications and indications (with
enable rollback and disable rejection preservation), RSSI, MTU query/request (a peer-initiated MTU
change refreshes the cached MTU and completes nothing), connection priority, GATT cache
invalidation, connected/bonded inventories, `adopt_platform`, create/remove bond, and platform
companion presence.

Not yet implemented (returns typed `NotSupported`): radio power control, programmatic bonding PIN
entry, companion-device association, and companion inventory.

## Checks

```sh
pixi run cargo test -p bleng-backend-android
pixi run cargo clippy -p bleng-backend-android --all-targets -- -D warnings
pixi run -e android cargo check -p bleng-backend-android --target aarch64-linux-android
```

For the offline disconnect probe on macOS, run from the repository root with a JDK on PATH
and pass the installed SDK platform jar to `python3 backends/android/tests/jni/run.py`.
It compiles the production seam before loading test doubles for the Android framework.
The test-only native entry point is absent from production builds.
