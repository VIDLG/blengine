# Android Rust backend — the JNI seam audit

Date: 2026-12-01. Scope: `platforms/android-rust` (crate `blehub-android`) and its Java seam
`java/dev/blengine/blehub/rust/BleHubSeam.java`. Everything below is a change to *how* the Rust
core and the framework talk, not to what the backend promises.

## Why this audit exists

The seam is the one place Android cannot avoid: BLE lives in Java framework classes. Once the
backend itself is Rust, the seam's only legitimate job is to forward a framework callback and to
perform the one framework call Rust asked for. Anything else it does is a second implementation of
something Rust already owns — and every extra crossing is another place a value can be re-derived,
stale, or wrong.

Three shapes were measured before changing anything:

| Seam shape | Before | After |
|---|---|---|
| Framework calls per GATT discovery | one per attribute *field* (`serviceCount`, `serviceUuid`, `servicePrimary`, `characteristicCount`, `characteristicUuid`, `characteristicProperties`, `characteristicInstance`, `descriptorCount`, `descriptorUuid`) — ~29 for the five-characteristic fixture, >100 for a large peer | **one** (`topology`) |
| Reads that re-entered Java | after the callback, Rust called `characteristicValue` / `descriptorValue`, which re-resolved the attribute by walking the framework's tables | none — the value rides the callback |
| `BleHubSeam` public statics | 40 (922 lines) | 30 (908 lines) |
| `jni_bridge.rs` | 1324 lines, four arity-specific call helpers used only by the topology getters | 1144 lines, no arity-specific helpers |

## What changed

### 1. One topology pull per discovery

`BleHubSeam.topology(connection)` encodes the whole attribute table into one `byte[]`
(size-prefixed, big-endian: services → characteristics → descriptors, each UUID length-prefixed).
`mapper::topology` decodes it with a bounds-checked cursor and returns `None` on any truncation, so
a malformed blob can never publish half a table.

This is the pattern the seam already used for manufacturer data, and it now extends to the only
other place the framework owns a variable-sized structure. The decoding lives in `mapper.rs`, whose
stated job is "pure mappings between Java framework values and the canonical contract, unit-tested
on the host" — so the tests sit there too:

- one blob built exactly as the seam writes it decodes to the same services, properties and
  instance ids;
- a blob cut in the middle of a property mask decodes to **nothing** (not a short table);
- a trailing byte (encoder and decoder disagree) is refused, while an empty table is a *complete*
  answer meaning "this peer publishes no GATT".

Nine seam methods, nine bridge functions and four call helpers disappeared with it. `properties()`
and `uuid()` moved from `gatt.rs` to `mapper.rs` for the same reason: they are platform-value
mappings, not lane logic.

### 2. Values ride the callback

Both read callbacks used to arrive without their value, so Rust crossed back into Java and walked
the attribute table to fetch it. The seam now forwards the bytes it was given:

- `nativeCharacteristicRead(connection, instance, status, byte[])`
- `nativeDescriptorRead(connection, instance, index, status, byte[])`

The seam overrides both the deprecated and the API 33+ overloads of each (the base class's new
overload delegates to the deprecated one, so exactly one fires per event — the same arrangement
notifications already used). The deprecated path reads `characteristic.getValue()` /
`descriptor.getValue()` *inside* the callback, where it is the framework's own answer for this
event.

`characteristicValue`, `descriptorValue` and the private descriptor re-resolution they needed are
gone, and `on_characteristic_changed` no longer has a "fetch it afterwards" fallback: a value that
arrives with the callback is the only value there is.

### 3. Duplicated helpers

`backend.rs` carried a byte-identical copy of `model::event_error`; it now imports the one in
`model`. The seam lost a doubled javadoc block on `startScan`, an unused `java.util.UUID` import,
and a pointless `ParcelUuid.fromString(UUID.fromString(uuid).toString())` round-trip (Rust already
sends canonical text).

## Evidence

Android, OnePlus PHB110 (`3ac5cc09`), nRF52840 DK A (`jlink:1050252028`, multifunction v2-a):

```
sequence-20261130-e  22/22  after the topology + value changes      app 658fdbdf…  test 8f7a78…
sequence-20261201-a  22/22  final tree (pure move, rebuilt image)   app f8d2cf2b…  test 8f7a78…
```

The full managed sequence — including the peer-decided faults (`write-reject`, both
`ccc-*-reject`), `cancellation`, `descriptor-io` (a descriptor read through the new value path) and
`notification`/`indication` (values through the same path) — is the proof that the boundary change
did not alter behaviour.

Host: `cargo test -p blehub-android` (25 passed, five of them new or moved),
`cargo clippy -p blehub-android --all-targets -- -D warnings`, and the AAR build
(`ffi::android-bleng-build`) which compiles the seam.

iOS simulator (host-driven lanes only; no RF):

```
BleHubBlengHostNativeTests   48 passed   iPhone 17 Pro, iOS 26.5 simulator (633606C2…)
BleHubBlengHostUITests       2 passed, 2 skipped
```

The two skips are declared, not silent: the Bluetooth-consent phase needs the explicit host
permission recipe, and the scene driver is host-driven, so it has no plan on this lane.

## What remains, and why it is deliberate

- **The `Map<Long, BluetoothGatt>` (and the per-connection `GattBridge`)**, because the framework
  object can only live in Java. Passing it as an opaque JNI reference would put ref lifetime and
  deletion in Rust for no gain.
- **`refreshGatt`'s reflection**, because `BluetoothGatt.refresh()` is a hidden API.
- **The bond `BroadcastReceiver`**, because bonding state only arrives as a broadcast.
- **The `onConnectionStateChange` fallback that closes a client Rust already released.** It is the
  only path that would otherwise leak a client if `closeGatt` itself failed, and the second
  `close()` is a no-op on AOSP. Removing it would make a failed release invisible, which is worse
  than one redundant log line.
- **`characteristic(gatt, instance)`'s linear walk.** Mapping instance ids to objects up front would
  trade one table walk per operation (a few dozen pointer comparisons) for a cache that goes stale
  on every rediscovery. The BLE round trip dominates by orders of magnitude.

## Second pass (same day): mechanical duplication and the remaining N+1

The first pass removed the seam's *extra* crossings. This pass removed the duplication that made
the remaining ones hard to read, and the last place the seam still asked for data one row at a time.

| Shape | Before | After |
|---|---|---|
| Rust `boolean` "accepted?" blocks | 10 copies of call → `.z()` → `if` → identical error text (two of them worded differently) | one `accept_bool` helper; `jni_bridge.rs` 1144 → 1068 lines |
| Device inventory | `connectedAddresses` + `bondedAddresses`, then `deviceName` **per address**; `knowsAddress` walked both lists again | one `deviceRecords` table (same size-prefixed pattern as `topology`); `BleHubSeam` public statics 30 → 28 |
| `query_devices` | 2 + N crossings, then O(N²) membership checks in Rust | 1 crossing, one pass over the decoded rows |
| Android install glue | two JNI entries duplicated 20 lines each; `Pending` carried the same `receipt` in both variants | one `request(...)` helper + `Pending { install, receipt }`; `android.rs` 213 → 206 lines, one receipt-path writer |
| Kotlin bootstrap | the fake-backend marker file was read twice (`install` and `start`) | read once, passed as `fake` |

The Java seam is 36 lines longer (980 vs 944) because encoding a table costs code, while decoding
it lives in `mapper::device_records` next to `topology` and is unit-tested there. The trade is the
one the first pass chose: **one public seam method where there were three, and one crossing where
there were 2 + N.** `knowsAddress` now answers from the same table, so "the platform knows this
peer" has exactly one definition.

Deliberately not changed (with reasons in the previous section): the 12 per-event `native*` exports,
the per-callback parameter list, `characteristic(gatt, instance)`'s linear walk, and the
`attach_current_thread` per call. Each is already one crossing per event; merging or caching them
trades type safety or staleness for microseconds.

### Evidence

- `cargo test -p blehub-android` 29 passed (two new decoder tests: the seam's own table shape, and a
  truncated row decoding to nothing).
- The seam compiles under `javac --release 17 -Werror` against `android-37.0`, and inside the APK
  build (`cargo tauri android build --debug --target aarch64 --apk`).
- Real device, OnePlus PHB110 (`3ac5cc09`), DK A (`jlink:1050252028`):
  `just tauri android-rust-radio` — `radio_sequence_status=0` (scan-company, scan, `radio-gatt`,
  `mobile-radio-adopt-platform`, `mobile-radio-descriptor`), then `background`
  (`notification=applied background=away:12s`) and `auto-connect` (`peer-withdraw`/`peer-return`
  acknowledged), every scene `bootstrap=installed adapter=powered_on scene=passed`.
  `mobile-radio-adopt-platform` is the row this pass changed most: the inventory row
  (`BleHubMultiRfV2DKA key=0 connected`) now comes from the new table, and
  `platform adoption answered key=0 expected=0 matches=yes` proves `knowsAddress`.
- `just verify`, `just tauri gate`, `just lint`, `cargo test --manifest-path
  tests/consumers/tauri-bleng/Cargo.toml` (14 passed) all green on the final tree.
