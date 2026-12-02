# The React Native Android lane runs on the Rust owner

Date: 2026-11-30. Candidate: the worktree after the workbench's Kotlin retirement.

Scope: `integrations/react-native-bleng/android`, `crates/bleng-supervisor`, `crates/bleng-uniffi`,
`crates/bleng-host`, and the Android AAR's packaging. This is the step that removes the **last**
Kotlin BLE backend from a shipped lane; `platforms/android` is now reachable only through nothing.

## What changed

The supervisor asked the foreign side for a *session factory*. A host whose backend is Rust has no
such object to hand over, so the owner is now assembled in Rust:

| Before | After |
|---|---|
| `AndroidPlatformSession` (Kotlin) constructed `AndroidBleBackend`, owned a looper thread and drained events into the supervisor | `Supervisor.nativeAndroid(config)` builds the owner; the session, its reader and the backend are Rust |
| `AndroidPlatformSessionFactory` implemented `ForeignPlatformOwnerSessionFactory` | `bleng-supervisor::NativeSessionFactory` (native) — one shape for the desktop host, one for a mobile image |
| RN's Gradle depended on `dev.blengine:bleng` **and** `dev.blengine:blehub-android` (the Kotlin AAR) | one artifact: `dev.blengine:bleng` also carries the Android backend and its Java seam |

The pieces, in dependency order:

- **`crates/bleng-supervisor/src/native.rs`** — the session over an in-process `BleBackend` and the
  factory over it. `from_backend` is the desktop shape (one owner; a second `create` is refused);
  `from_constructor` builds a backend **per owner generation**, which is what a fresh-owner recovery
  needs. It lives in the supervisor because that crate owns `PlatformOwnerSession`; `bleng-host` now
  only composes (`Host::assemble_with` uses `from_backend`).
- **`Supervisor.native_android(config)`** — a UniFFI constructor in the `bleng_supervisor`
  namespace, so the package keeps its three components. Its body is compiled everywhere and refuses
  without the `native-android-owner` feature, so the ABI is one shape on every platform; only the
  Android image enables the feature, through a target-scoped dependency, and only that build links
  `platforms/android-rust`.
- **The AAR** (`tests/ffi/runtime/android-bleng/bindings`) compiles
  `platforms/android-rust/java` as a source root, so `BleHubSeam` ships inside the image that
  exports its native methods.
- **RN Kotlin** keeps one class, `AndroidRustSupervisorOwner`, which builds the config, loads the
  image, initializes the seam and asks for the owner. Deleted: `AndroidPlatformSession.kt`,
  `OwnedBackendThread.kt`, their tests, the `AndroidPlatformSessionRetirementInstrumentedTest`
  (its subject is gone; the owner's retirement is covered by the `shutdownView` assertions in the
  other instrumented tests), and the `blehub-android` dependency.

The test seam that survived is `AndroidRustSupervisorOwner(supervisorFactory = …)`: production
passes nothing and gets the Rust owner; the synthetic scan harness passes
`Supervisor(factory = fixture, config = config)` and keeps testing the bridge without a radio.

## Two defects the device found, which no offline gate could

**1. The seam was called before its image was loaded.** `BleHubSeam.initialize` is a `native`
method; the Class that declares it cannot load its own library. UniFFI's Kotlin bindings load
`libbleng_uniffi.so` lazily at their first binding object — later than the seam call. The device
showed it verbatim in the App's ledger:

```
No implementation found for void dev.blengine.blehub.rust.BleHubSeam.initialize(android.content.Context)
```

The owner class now calls `System.loadLibrary("bleng_uniffi")` first, and says why.

**2. The event reader was spawned on a reactor that does not exist.** `OwnerSession` used
`tokio::spawn`; the supervisor's FFI `start`/retirement runs on an async executor that is not a
tokio runtime, so the first native session failed with

```
there is no reactor running, must be called from the context of a Tokio 1.x runtime
```

The reader is now a **thread the session owns**, with a current-thread runtime to block on; the
owner's own worker drives `next_event`, so nothing else needed a reactor. That also removes the
last "which executor is this polled on" assumption from the native path.

## Evidence (OnePlus PHB110 `3ac5cc09`, APK `b8921248…`)

Single scenes against a leased DK fixture, each through the formal admission
(`run_bleng_android_scan`, install + fixture + permission authorization, `--use-root`):

| Run | Result |
|---|---|
| `scan` | `formal_android_managed_scene=passed` |
| `recovery` | `formal_android_managed_scene=passed` — three cycles, fresh owner each time, so the Rust factory's per-generation backend works and the retired backend is dropped before the next `register_backend` |

The managed sequence (`run_bleng_android_scenes`, shared `scene_sequence.ORDER`) then passed
**15 scenes in one run** before stopping at the first failure:

```
scan notification indication background io link-facts disconnect descriptor-io
devices-query devices-kinds adopt adopt-platform adapter-control connect-failure auto-connect
                          → cancellation failed
```

## The one scene that does not pass, and what it says

`cancellation` stops at its 42nd step, which waits for `gattRead=cancelled; gattReads=1`:

```
saw … gattRead=done; gattReads=0; gattReadTotal=2; failure=android/14
```

So the read the plan cancelled **completed with a platform error instead of being reported
cancelled**: Android answered with GATT status 14 ("unlikely error"), the read counter never
advanced, and the App recorded a failure. Two candidate causes, both in the Rust Android backend
rather than in the bridge (the plan and the App are unchanged, and the same plan passes on the
Kotlin backend):

- the cancelled read's platform callback arrives after the lane was retired and is attributed to
  the next dispatch, so the terminal is a failure rather than a cancellation;
- or the backend issues the next read while the cancelled one is still in flight, and the peer
  answers `14`.

This is the next defect to fix, and it is now the only thing between this lane and a full
sequence. It is *not* papered over: the run stopped there and the receipt keeps the evidence.

## Review notes

- **API snapshots.** `bleng-supervisor`'s Rust snapshot gained `native_android` and
  `from_native_factory`; `binding::bleng-snapshot-update` was run deliberately, and
  `tools/test_api_snapshots.py`'s expectation lists were extended in the same change. The
  Kotlin/Swift snapshot files describe *declarations* and do not include constructors, so the new
  constructor is pinned where it actually matters: the package's own symbol audit
  (`tools/package_bleng_android.py`, which derives the expected set from the generated bindings and
  compares it with the ELF, and now sees
  `uniffi_bleng_supervisor_fn_constructor_supervisor_native_android`).
- **Packaging.** The AAR is unchanged in coordinates (`dev.blengine:bleng:0.0.1`); what changed is
  that it now contains the seam classes and a `libbleng_uniffi.so` that links the Android backend.
  `blehub-android` remains published only until `platforms/android` itself is deleted.
- **Not proven here:** the Kotlin backend's retirement from `platforms/android` (delete + repackage)
  is still open, and the iOS lane is untouched.

## Gates run

`just verify` (804 tests, 3 reviewed snapshots, `dist_packages=5`), `just tauri::gate`,
`just react-native::tools-test` (1214), `just peripheral::nrf52840-test` (394 + 5), `just fmt`,
`just lint`, `just docs-check-mermaid`, `ffi::android-bleng-build` (AAR + artifact-only consumer),
`react-native::formal-host-android-build` (App + instrumented APKs).
