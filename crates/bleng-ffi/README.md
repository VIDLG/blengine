# `bleng-ffi` — the unified BLeng Stable UniFFI image

The sole Stable UniFFI image of the repository, exporting strictly two UniFFI components:
`bleng_core` (pure shared DTOs and `OperationFailure`) and `bleng_ffi` (the `Central` owner facade,
`CentralFfiError`, and all owner-scoped `Central*` / `Foreign*` capability views). React Native's
JSI/Swift/Kotlin bindings and the formal Apple/Android packages are built from this crate.

```text
bleng-core (pure DTOs) ──┐
                         ├── bleng-ffi  →  cdylib / staticlib / rlib  →  BlengFfi Apple package, bleng Android AAR, ubrn JSI
bleng (engine + provider)┘
```

## Why it exists

- `bleng-core` stays free of FFI runtime handles; only its pure value DTOs cross UniFFI;
- the exported foreign vocabulary (`Central`, `CentralFfiError`, `CentralScan`,
  `CentralConnection`, `OperationFailure`, …) lives in one place (`crates/bleng-ffi`);
- generated Kotlin/Swift bindings are diffed cleanly as 6 reviewed snapshots (`api-snapshots/`).

## Directory layout and reading order

1. `src/lib.rs` — `#![cfg_attr(not(any(target_os = "android", target_os = "ios")), deny(unsafe_code))]`, the two UniFFI components (`bleng_core::uniffi_reexport_scaffolding!()` and `uniffi::setup_scaffolding!()`), and explicit re-exports.
2. `src/central.rs`, `src/failure.rs` — `Central` constructors (`native_android`, `native_apple`), lifecycle state machine (`start`, `shutdown`, `shutdown_view`), and shared `wait_unit`/`wait_value`/`cancel_op` helpers over `bleng::failure::OperationFailure`.
3. `src/views/{adapter,companion,scan,connection,link,gatt,notification}.rs` — domain-aligned capability views delegating directly to `bleng::Bleng` and its bounded observation lanes.
4. `src/retention/{registry,android,apple}.rs` — isolated process-level retention glue (`hold`/`retire` tokens and bounded blocking retirement) for JNI on Android and C ABI on iOS.
5. `src/uniffi_bindgen.rs` — the `uniffi-bindgen` entry point (feature `bindgen`).
6. `integrations/react-native-bleng/` — the consumer that owns the Swift/Kotlin/ubrn call sites.

## Android Java seam

`java/dev/blengine/bleng/rust/CentralLifetime.java` declares the image's Android retention entry
points (`hold` / `retire`); the JNI symbols are exported from `src/retention/android.rs`. The BLeng
AAR adds this directory as a Java source root. The BLE backend's own seam (`BlengSeam`) belongs to
`backends/android` and ships in the same AAR.

## Contract status

**Freeze tier.** Snapshotted as `api-snapshots/bleng-core-{rust,kotlin,swift}.txt` (`bleng_core` DTOs)
and `api-snapshots/bleng-{rust,kotlin,swift}.txt` (`bleng_ffi`). Adding a re-export here is a
**public API change** that updates those snapshots.
