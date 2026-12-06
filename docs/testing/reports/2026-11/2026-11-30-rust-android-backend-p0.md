# Rust Android backend — P0: the Rust core and its one Java seam

Date: 2026-11-30
Scope: first implementation round of `platforms/android-rust` (crate `blehub-android`). It records
what was built and what was actually checked; it does not change [`.plan/PLAN.md`](../../../../.plan/PLAN.md)
beyond the Phase 4 direction note, and it is not RF evidence.

## Why a Java seam exists at all

Android exposes BLE only through Java framework classes (`BluetoothManager`, `BluetoothAdapter`,
`BluetoothLeScanner`, `BluetoothGatt`, …). There is no NDK or C/C++ BLE API, so an "all-Rust"
Android backend means *all logic* in Rust and one mechanical seam in Java. The options and their
trade-offs are in
[`docs/research/platform/rust-android-backend-options-2026-11-30.md`](../../../research/platform/rust-android-backend-options-2026-11-30.md);
the decision taken here is the recommended shape: Rust core + `jni` + a single seam class.

## What this round implements

| Piece | Owns |
|---|---|
| `src/backend.rs` | the canonical `BleBackend`: capabilities, initialize, one active scan, dispose. Capabilities it cannot serve answer `NotSupported` naming themselves. |
| `src/model.rs` | device address → peripheral id, the scan session and its predicates, delivery to the ingress after the state lock is released. |
| `src/jni_bridge.rs` | the `JavaVM`/`Context` registry, the framework calls Rust makes, and the one callback entry Java forwards scan results to. |
| `src/mapper.rs` | framework state constants → `AdapterState`, authorizations; pure and unit-tested on the host. |
| `java/dev/blengine/blehub/rust/BleHubSeam.java` | forwards `ScanCallback` results and performs the requested framework call. No policy, no state machine. |

Covered behaviour: the adapter snapshot (state, scan and connection authorizations, name) and one
active scan with platform service-UUID filtering, name prefix / exact name / minimum-RSSI
post-predicates (the framework has no prefix filter), duplicates and the connectable flag.

Deliberately absent, each answering `NotSupported` with its own name so a receipt cannot read a
missing capability as a platform refusal: connection, GATT discovery/read/write/descriptors,
subscriptions, RSSI, MTU, connection priority, bonding, GATT cache invalidation, the
connected/bonded inventories, platform-identity adoption, companion association, manufacturer-data
scan filters and Android scan tuning.

Two decisions worth naming:

- **A denied permission is `Unknown`, not `PoweredOff`.** `BluetoothAdapter.getState()` throws
  without `BLUETOOTH_CONNECT`; the seam answers `STATE_UNKNOWN` while the snapshot's authorization
  field says `Denied`, which is the same split the Kotlin backend publishes.
- **Adoption identities are the device address.** Android's stable peer identity is the MAC
  address (meaningless after a rotation, which is what "the same peer" means there), so the
  identity index is keyed by it and ids never reuse.

## What was checked, in order

```text
cargo check -p blehub-android --target aarch64-linux-android          ok
cargo check -p blehub-android --target x86_64-linux-android           ok
cargo test  -p blehub-android                                         5 passed
cargo clippy -p blehub-android --all-targets -- -D warnings           ok
javac -Xlint:all -Werror -source 17 -target 17 \
  -classpath …/android-37.0/android.jar BleHubSeam.java               ok
cargo tauri android build --debug --target aarch64 --apk              ok
  → gen/android/…/app-universal-debug.apk, seam classes dexed
install + `tauri::android-scene "" "" real`                           android_bootstrap=installed
                                                                      adapter=powered_on
install + `tauri::android-scene "" "" fake`                           android_bootstrap=installed
                                                                      adapter=powered_on backend=fake
```

The last two lines are the *unchanged Kotlin lane* after the rebuild: shipping the seam source
root did not disturb the existing app, which still installs the Kotlin backend.

## Wiring the seam into an App

The seam class belongs to the platform crate, not to a host App, so the generated Gradle project
learns about it from the same re-runnable patch that already compiles the app's own Kotlin:
`tools/tauri_mobile/android_owner_bootstrap.py` now adds `platforms/android-rust/java` as a source
root. It stays idempotent, keeps one line per root, and rewrites a moved checkout's stale path —
covered by 8 unit tests, including the case where only the seam root is stale.

## P0.1: the lane on a real phone (same day)

The workbench app can now install this backend. The selection is the same marker file the fake
lane uses (`files/bleng-scene-backend`), now spelled `android-rust`: Kotlin calls
`BleHubSeam.initialize(applicationContext)` and then `blengInstallRustOwner(receipt)`, which builds
`blehub_android::AndroidBackend`, assembles the owner and installs it (`src/android.rs`,
`Pending::Rust`). No handoff ticket and no Kotlin backend: the platform crate creates the scanner
itself.

```text
cargo tauri android build --debug --target aarch64 --apk --features android-rust-backend
pixi run just tauri::android-scene "" "" android-rust
→ android_bootstrap=installed adapter=powered_on backend=android-rust device=3ac5cc09

pixi run just tauri::radio-fixture a          # DK A advertising
pixi run just tauri::android-scene tests/scenes/mobile-radio-scan.json "" android-rust
→ scene=passed steps: scan started → 4 advertisements → scan finished

pixi run just tauri::android-scene "" "" real # the Kotlin backend, same APK
→ android_bootstrap=installed adapter=powered_on
```

So one build carries both Android backends, and the receipt says which one answered — the same
shape as the iOS build that assembles `apple-rust` and can still run the in-memory lane. The scan
is the first real-RF evidence for any Rust Android code in this project.

### The one defect this lane found

The first device run failed at assembly with
`bootstrap=error backend assembly failed: adapter state: the Java framework threw`. The cause is a
classic Android JNI rule: `FindClass` on a thread that has no Java frame of the app on its stack
resolves through the **system** class loader, so `dev.blengine.blehub.rust.BleHubSeam` is
invisible — even though the very next call came from that class. The seam now caches its own
`jclass` during `initialize` (where the JVM hands it over) and every later call borrows that;
`FindClass` is gone. The same change makes a thrown exception report its own `toString()` instead
of a guessed category, which is how the failure was identified at all.

## P0.2: connection and GATT (same day) — implemented, not yet device-verified

The seam grew its GATT half and the Rust core grew a link lane:

- **Seam** (`BleHubSeam.java`): `connectGatt`/`closeGatt`, `discoverServices`,
  `readCharacteristic`/`writeCharacteristic` (+ `characteristicValue`), `readRssi`, `requestMtu`,
  one `BluetoothGattCallback` per link, and the topology accessors Rust pulls after
  `onServicesDiscovered` (service/characteristic/descriptor counts, UUIDs, properties, framework
  instance ids). No policy: it forwards callbacks and performs the call it is asked for.
- **Core** (`src/gatt.rs`): per-link phase, a one-operation FIFO (the framework permits one
  outstanding request per client), attribute-id allocation that never reuses an id, a
  `BluetoothGatt` status → ATT-code mapping (so a refusal keeps its `att_code` for a log line), and
  the callback handlers. `src/timers.rs` is the single watchdog thread (ported from
  `platforms/apple-rust`): expiry fails closed — active operation `Timeout`, queued operations
  `OperationAborted`, link dropped and closed.
- **Trait**: `connect` (with the permission pre-check), `disconnect`, `discover_gatt`,
  `read_characteristic` and `write_characteristic` are implemented; descriptors, subscriptions,
  RSSI, MTU, priority, bonding, cache invalidation, the inventories and adoption still answer
  `NotSupported` naming themselves.

Checked here: `cargo check` for both Android ABIs, `cargo clippy -D warnings`, `cargo test`
(8 unit tests: state mapping, UUID canonicalization, property bits, ATT-code detail), the Java
seam under `javac -Xlint:all -Werror`, and the APK builds with the new symbols present.

**Not verified on the phone.** The workbench's in-process scene executor does not complete when
this backend is installed: the scene task starts and then never reaches its first step, while the
in-memory backend on the *same APK* runs the same plan to completion. Recorded facts:

- the bootstrap receipt is complete (`backend=android-rust`, `bootstrap=installed`,
  `adapter=powered_on`), so assembly, the adapter lane and the JNI seam all work;
- no `scene=` line is ever written, and a probe written after the spawn but before the first
  `await` appears, while nothing from inside `scene::run` does;
- an ANR thread dump taken while stalled shows the Android UI thread idle in `Looper` and every
  Tokio worker parked — no deadlock, just nothing left to run.

So the executor stalls on its first webview interaction under this backend, and the cause is not
in the backend's radio path. Next step is to instrument that first interaction (`eval_with_callback`
on Android from a worker thread, and whether the dashboard page reaches `document.readyState ===
"complete"` when the owner came from this backend), then re-run `radio-gatt`.

While diagnosing, `eval_once` gained a genuine bound: a webview that accepts a query and never
calls back used to hang the whole plan, and now retries until the step's own budget expires.

## What this is not

- Not a replacement for `platforms/android` (Kotlin) yet: adapter, one scan, connect, discovery,
  read/write. Notifications, descriptors, RSSI, MTU and the inventories are still missing.
- The adapter state is a snapshot at `initialize`; live adapter-state changes need a
  `BroadcastReceiver` seam call (the Kotlin backend has one) and are not implemented here.
- No GATT exchange has been performed on the phone through this backend yet.

## Next

1. Fix the scene-executor stall (above), then run `radio-gatt` and the `mobile-radio-*` link plans
   against this backend.
2. Notifications, descriptors, RSSI/MTU, live adapter state, the inventories and adoption.
3. Only after parity: retire the Kotlin backend.
