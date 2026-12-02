# Rust Android backend: library options and the recommended shape

Date: 2026-11-30
Status: research note for the all-Rust platform-backend direction. It does not change
[`.plan/PLAN.md`](../../../.plan/PLAN.md); it records what the Android lane can reuse when Apple is done.

## The constraint that decides most of the answer

Android exposes BLE only through **Java framework classes**: `BluetoothManager`/`BluetoothAdapter`,
`BluetoothLeScanner`, `BluetoothGatt`/`BluetoothGattCallback`, `BluetoothDevice`, and
`CompanionDeviceManager`. There is no NDK or C/C++ BLE API. So an Android backend written in Rust
still needs a thin Java (or Kotlin) seam for the framework calls; the goal is to keep *business
logic* in Rust and the seam free of policy.

btleplug's Android backend measures this shape: 4,241 lines of Rust plus **1,585 lines of Java**
(`Adapter.java`, `Peripheral.java`, futures/panic helpers) for the same platform.

## Options, and what each actually buys

| Option | Use for | Does it remove the Java seam? | Notes |
|---|---|---|---|
| `jni` crate (0.21 used in-repo, 0.22 current) | calling the Java framework and receiving callbacks | No | Already the repository's proven pattern: `tests/consumers/tauri-bleng/src/android.rs` and its `BluetoothGatt`-free Kotlin bootstrap call Rust through two stable `Java_…` entry points |
| `ndk-context` | obtaining `JavaVM` + `Context` from Java glue | No | **Not used.** It carries raw process-global pointers and expects an `ndk-glue`-style bootstrap to publish them; here the app already owns the `Context` and calls one `initialize(Context)` native method while a Java frame is on the stack, so the VM and refs are taken from that `JNIEnv` directly |
| `cargo-ndk` | cross-compiling the `.so` for each ABI, setting `CC`/`AR` | No | Tooling only, not a dependency. The repo already pins `rust-std` for the Android targets in `pixi.toml`; Gradle can also drive cargo directly |
| Gradle `jniLibs` + `externalNativeBuild` | packaging `jni/<abi>/lib*.so` into the AAR | No | Already how `tools/package_bleng_android.py` and the consumers stage native libraries |
| `uniffi` | generating Kotlin bindings for a **Rust-defined** API | No | Not useful inside the platform layer: the API we need to call is Java, so UniFFI would add a second boundary, not remove one. Keep it at the package edge if a package needs it |
| btleplug as a dependency | ready-made Android/macOS/Windows backend | No | Uses its own Java classes and async API, and does not carry the canonical cancel/retirement semantics. Valuable as a reference, not as the production backend |
| `android_logger`, `android-activity`, `ndk` | logging, lifecycle, NDK utilities | No | Useful support crates; none of them speak BLE |

There is no "Rust-only" shortcut worth taking: calling framework classes through raw JNI without a
compiled shim still needs the same Java classes and reflection, and is strictly more brittle.

## Recommended shape

1. **Rust core** implementing `blehub::BleBackend`, owning identity indexes, the per-link serialized
   I/O lane, watchdogs, GATT mapping and event emission — the same structure now in
   `platforms/apple-rust`.
2. **Thin Java seam** (not Kotlin, so the boundary stays free of coroutines and app concerns):
   - the app calls `BleHubSeam.initialize(context)` once; Rust caches the `JavaVM`, a `GlobalRef`
     of the seam class and a `GlobalRef` of the context (no `JNI_OnLoad`, no `ndk-context`: the
     class must be taken here anyway, because on Android `FindClass` on a callback thread resolves
     through the *system* class loader and cannot see app classes),
   - one class forwards `BluetoothGattCallback` events into Rust (native method per callback),
   - one class performs the commands Rust asks for (`startScan`, `connectGatt`, `readCharacteristic`,
     …), with the `BluetoothGatt`/`BluetoothGattCallback` object lifetime owned by Java,
   - permission checks and `CompanionDeviceManager` association remain platform calls behind that seam.
3. **Tooling**: `cargo-ndk` (or Gradle-driven cargo) for the four ABIs; Gradle `jniLibs` for packaging;
   `jni` as the only JNI dependency.
4. **Tests**: a host-JVM test mode like btleplug's `jni-host-tests` for the Java-side state machine,
   plus the existing on-device scene sequences for the real framework path. A host JVM is not RF
   evidence and must not be reported as one.

## What to expect in size

btleplug's split is a fair warning: the Java seam is not removable, but it can stay mostly mechanical.
The realistic target is a seam that forwards callbacks and issues native calls, with all decisions
(ordering, timeouts, retirement, queueing, id allocation, event shaping) in Rust and reviewed against
the canonical contract.

## Non-goals

- A second BLE abstraction layer over btleplug (the canonical contract is the abstraction).
- Kotlin business logic in the backend.
- Any dependency on `examples/` or `tests/consumers/` from the platform crate.
