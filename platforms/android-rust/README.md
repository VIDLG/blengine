# `blehub-android` — the Rust Android backend (P0.2)

`platforms/android-rust` implements `blehub::BleBackend` for Android behind a **thin Java seam**.
Android exposes BLE only through Java framework classes (`BluetoothManager`, `BluetoothAdapter`,
`BluetoothLeScanner`, `BluetoothGatt`, …), so the seam is not removable; everything else is Rust.

| Layer | Owns |
|---|---|
| `src/backend.rs` | the canonical `BleBackend` surface: capabilities, initialize, one active scan, connect/disconnect, GATT discovery and characteristic read/write, dispose. Capabilities it cannot serve yet answer `NotSupported` with a detail that says so. |
| `src/gatt.rs` | one link's phase, the single-operation lane, the GATT topology, subscriptions, and the framework callback handlers. |
| `src/timers.rs` | the one watchdog thread every link shares; expiry is fail-closed. |
| `src/model.rs` | identity index (device address → peripheral id), scan session and its predicates, event delivery after the lock is released. |
| `src/jni_bridge.rs` | the JVM/`Context` registry, the framework calls Rust makes, and the callbacks Java forwards. |
| `src/mapper.rs` | pure mappings (framework state constants → `AdapterState`, authorizations, ATT status). Unit-tested on the host. |
| `java/dev/blengine/blehub/rust/BleHubSeam.java` | performs the framework call it was asked for and forwards callbacks. No policy, no timers, no retry. |

## How the app wires it

1. `BleHubSeam.initialize(applicationContext)` — one call per process, before any backend.
2. `blehub_android::AndroidBackend::new()` — fails at assembly if that call never happened, and
   refuses a second backend in the same process.
3. The owner is assembled from that backend like any other (`Host::assemble_with`).

The seam class belongs to this crate, not to a host App. The Tauri plugin's Android module adds
`java/` as a source root in `integrations/tauri-plugin-bleng/android/build.gradle.kts`, and the RN
lane consumes the `bleng` AAR that already carries it — so the seam has one definition compiled
into whichever image links `blehub-android`.

## What P0.2/P0.3 covers, and what it does not

Covered, on the real framework: the adapter snapshot (state, the two authorizations, name); one
active scan with platform service-UUID filtering, name prefix/exact name/minimum-RSSI/manufacturer
post-filters, per-peer duplicate collapsing (`allow_duplicates` false reports one row per peer),
the connectable flag, Android scanner tuning (mode, PHY, report delay, legacy) and the
advertisement's own manufacturer sections; connect and disconnect; GATT service discovery;
characteristic read and write; descriptor read and write; subscriptions in both modes; link RSSI;
MTU query and request; connection priority; GATT cache invalidation; the connected/bonded
inventories; platform identity adoption; and bonding (create/remove, including a programmatic PIN as
a typed refusal). Everything runs through the per-link operation lane with its fail-closed watchdog.

The Tauri plugin installs it on the phone (the workbench App runs no bootstrap of its own), and on
the phone `mobile-radio-scan`, `radio-gatt`, `mobile-radio-descriptor`, `mobile-radio-notify` and
`mobile-radio-indication` all pass through it — `radio-gatt` reads the fixture's `fff30000` as
`42 6c 65 48 75 62` and ends with the link's own terminal, and the descriptor scene reads the peer's
client characteristic configuration as `00 00`, `01 00` after subscribing, so the CCCD the App
writes is the one the peer acknowledges. The inventories and adoption were verified with an RF
variant of the inventory steps: the connected row carries `key=4`, and `adopt_platform` answers the
same `4`, so a key an inventory reported really addresses that peer.

The shared plans for these commands are **fake-lane** plans (`devices-query` waits for
`host-platform == "test"` and a `FakePeripheral` advertisement), so they are not RF evidence as
written; the RF runs use the same steps without those two assertions.

Three defects were found by the real-device runs and fixed here:

- `dispose` joined the watchdog thread while the backend state still held a `Sender`, so the timer
  channel stayed connected, the thread waited out its next deadline (an hour when nothing was
  armed) and disposal blocked forever. The state's sender is now cleared inside the same `act`
  closure that marks the backend disposed, before the join — the order the Apple backend already
  used.
- `disconnect` released the framework client (`BluetoothGatt.close`) immediately, and a closed
  client never delivers `STATE_DISCONNECTED`. Since that state change is the only publisher of the
  link's terminal, the link looked alive for its whole watchdog budget and a requested disconnect
  would have surfaced as a timeout. The command now calls `disconnect()` alone and leaves the
  client registered; `gatt.close()` happens in the callback, after the terminal.
- A subscription is two platform calls — the local registration and the configuration write — and
  both are one operation on the lane, so the write's callback is the subscription's terminal. A
  refused write undoes the registration, and a mode the peer's properties cannot serve is refused
  at dispatch instead of being downgraded. **This is deliberately not the Apple rule**: Android may
  choose notification or indication on a characteristic that advertises both, while CoreBluetooth
  only reaches indication when the characteristic does not also support notification.
- An inventory row's `key` is this backend's own peripheral id, so it equals `peripheral.key()` for
  the same peer and `adopt_platform` can answer with it; the MAC address stays a `platform_id` hint.
  Adoption asks the platform (the two inventories it can read), never `getRemoteDevice`, which only
  validates an address's shape. A bond's terminal is the platform's own broadcast, and a request
  cannot outlive its link.
- The watchdog, the scan predicates, the identity and attribute-id indexes, the client
  characteristic configuration recognition and the "mutate under the lock, deliver after it" rule
  come from [`crates/blehub-backend`](../../crates/blehub-backend), the same implementations the
  Apple backend uses, so the two platforms cannot disagree about them.

Not covered yet — each answers `NotSupported` with a detail naming the capability: companion-device
association and the companion inventory, and the advertisement's service-data sections. A capability
that is not implemented fails closed; it never looks like an empty success. The manufacturer filters
are device-verified by company id, but the scanner tuning fields (mode/PHY/report delay/legacy) have
no UI path yet, so that mapping is host-tested only (see
`docs/testing/reports/2026-11-30-rust-android-scan-surface.md`).

A **standing** connect (`connect` with `auto_connect: true`) is implemented and proven on the phone:
the flag reaches `BluetoothDevice.connectGatt(context, autoConnect = true, …)`, so the platform keeps
looking and connects when the peer appears. `just tauri::android-auto-connect` withdraws the peer,
requests the link while nothing is advertising, and lets the peer return — the link appears with no
further tap. On Android the phone cannot write the fixture's directory, so a plan's `handoff` step
writes into the app's own sandbox (`<receipt dir>/handoff`) and the scene tool carries the request to
the fixture and writes the acknowledgement back.

## Checks

```sh
pixi run cargo test -p blehub-android                       # pure mapping/failure tests, host
pixi run cargo clippy -p blehub-android --all-targets -- -D warnings
pixi run -e android cargo check -p blehub-android --target aarch64-linux-android
pixi run -e jvm javac -Werror -source 17 -target 17 \
  -classpath "$HOME/Library/Android/sdk/platforms/android-37.0/android.jar" \
  -d /tmp/seam-out java/dev/blengine/blehub/rust/BleHubSeam.java
```

The device lane is `tauri::android-scene "" "" android-rust` (built with
`--features android-rust-backend`); a default launch still installs the Kotlin backend, so one APK
carries both.
