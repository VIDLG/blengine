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
