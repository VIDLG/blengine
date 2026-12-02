# Rust Android backend — P0.2: the link path, and the two defects that hid it

Date: 2026-11-30
Scope: connecting, GATT discovery and characteristic read/write in `platforms/android-rust`
(crate `blehub-android`), plus the two defects the first real-device link run exposed. Device:
OnePlus PHB110 (`3ac5cc09`), peer: nRF52840 DK A running the multifunction fixture. This is
real-RF evidence for the operations listed below and nothing more.

## What was added

| Piece | Owns |
|---|---|
| `src/gatt.rs` | one link's phase (`Connecting`/`Connected`/`Disconnecting`), the single per-link operation lane with never-reused attribute ids, the GATT topology, and the framework callback handlers. |
| `src/timers.rs` | the one watchdog thread every link shares. Expiry is fail-closed: the active operation reports a timeout, queued work reports an abort, the link is dropped, then the framework client is released. |
| `BleHubSeam` | `connectGatt`/`closeGatt`, `discoverServices`, `read/writeCharacteristic`, `readRssi`, `requestMtu`, one `BluetoothGattCallback` per link, and the topology accessors. Still policy-free. |
| `src/backend.rs` | `connect`, `disconnect`, `discover_gatt`, `read_characteristic`, `write_characteristic`. |

A framework status is mapped to an ATT-code `PlatformErrorDetails` (`status`, `att_code`), so a
peer-decided refusal and a stack refusal stay distinguishable in a receipt.

## Defect 1 — disposal joined a watchdog thread that could not stop

Symptom: the workbench scene executor appeared to start and then never finish. No `scene=` line and
no receipt were ever written, with the in-memory backend on the same APK running the same plan to
completion. An ANR dump showed the UI thread idle in `Looper` and every Tokio worker parked, and a
`debuggerd` backtrace named the real shape:

```
"blehub-disposal"        TimerService::shutdown -> JoinHandle::join      (blocked)
"blehub-android-watchdogs"  mpsc::Receiver::recv_timeout(3600 s)         (parked)
```

`AndroidBackend::dispose` called `timers.shutdown()` **before** clearing `state.timers`. The state
still held a `Sender`, so the timer channel stayed connected, the thread never observed
`Disconnected`, and it waited out its next deadline — an hour when no link was armed. Because
`scene::run` writes its receipt *after* `tauri_plugin_bleng::shutdown`, a scene that had actually
run looked like a scene that never started.

Fix: the state's sender is cleared inside the same `act` closure that marks the backend disposed,
before the join. That is the order `platforms/apple-rust/src/backend.rs` already used, and its
`TimerService::shutdown` doc comment says why.

## Defect 2 — `disconnect` released the client before the state change it was waiting for

Symptom: after tapping Disconnect the dashboard kept the connection row for the whole scene window
(15 s), and the plan's final `wait count == 0` failed while every other step — scan, connect, 21
characteristics, `Read` — had passed.

The command called `BleHubSeam.closeGatt`, which removes the client from the seam's map and calls
`BluetoothGatt.disconnect()` followed by `BluetoothGatt.close()`. A closed client never delivers
`onConnectionStateChange(STATE_DISCONNECTED)`, and that callback is the only publisher of a link's
terminal, so the link stayed alive until its 30 s watchdog expired — turning a requested disconnect
into a `Timeout` terminal.

Fix: a new seam entry, `disconnectGatt(connection)`, calls `disconnect()` alone and leaves the
client registered; `gatt.close()` still happens in the callback, after the terminal is published
(`gatt::on_connection_state`). `disconnect` also retires the link's in-flight and queued operations
first, mirroring the Apple backend, so no operation outlives its link.

## What was checked on the device

```
pixi run just tauri::android-scene tests/scenes/mobile-radio-scan.json "" android-rust
android_bootstrap=installed adapter=powered_on scene=passed backend=android-rust  (3 advertisements)

pixi run just tauri::android-scene tests/scenes/radio-gatt.json "" android-rust
android_bootstrap=installed adapter=powered_on scene=passed backend=android-rust
  wait  phase=connected
  wait  adapter-state=powered_on
  tap   Scan 5s        -> 9 advertisements including BleHubMultiRfV2DK
  tap   Connect        -> connection 2
  tap   Discover GATT  -> 21 characteristics, log "gatt: 4 service(s), session 3"
  tap   Read fff30000  -> 42 6c 65 48 75 62
  tap   Disconnect     -> connection count 0
```

Host-side checks for the round: `pixi run cargo test -p blehub-android` (8 passed),
`pixi run cargo clippy -p blehub-android --all-targets -- -D warnings`,
`pixi run -e android cargo check -p blehub-android --target aarch64-linux-android`, and the seam
under `javac -Werror -source 17 -target 17` against android-37.

## What this does not establish

- `radio-scan` (the macOS lane's plan) asserts `host-platform == apple` and therefore fails on
  Android by design; the mobile lane's lane-neutral plans are `mobile-*` plus `radio-gatt`.
- Descriptors, subscriptions, RSSI, MTU, connection priority, bonding, GATT cache invalidation,
  the connected/bonded inventories, adoption and live adapter state are still `NotSupported`, so
  `mobile-radio-notify`, `mobile-radio-indication`, `mobile-radio-descriptor` and `link-facts`
  cannot run against this backend yet.
- The Kotlin backend (`platforms/android`) stays until the Rust one passes the same sequences.
