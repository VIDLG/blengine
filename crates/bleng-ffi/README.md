# `bleng-ffi` — the unified Bleng Stable UniFFI image

[English](README.md) · [简体中文](README.zh-CN.md)

The sole Stable UniFFI image of the repository, exporting strictly two UniFFI components:
`bleng_core` (pure shared DTOs and `OperationFailure`) and `bleng_ffi` (the `Central` owner facade,
`CentralFfiError`, and all owner-scoped `Central*` / `Foreign*` capability views). Both React
Native (`ubrn` JSI) and Flutter (`uniffi-dart` `dart:ffi`), as well as the prebuilt Apple
`BlengFfiNative` XCFramework and Android `dev.blengine:bleng` AAR, are built from this single crate.

```mermaid
flowchart TD
    subgraph Rust["Rust Core Crates"]
        CORE["bleng-core (DTOs)"]
        ENG["bleng (Engine)"]
        APL["backends/apple"]
        AND["backends/android"]
    end

    subgraph Image["Single Foreign Image: crates/bleng-ffi"]
        UC["UniFFI: bleng_core"]
        UF["UniFFI: bleng_ffi"]
        RET["Retention (JNI & C ABI)"]
    end

    subgraph Targets["Compiled Artifacts & Bindings"]
        XCF["BlengFfiNative.xcframework"]
        AAR["dev.blengine:bleng AAR"]
        DYL["libbleng_ffi.dylib"]
        UBRN["RN ubrn JSI"]
        DART["Flutter uniffi-dart"]
        SNAP["6 api-snapshots/*.txt"]
    end

    CORE --> UC
    ENG --> UF
    APL -.->|"Apple targets"| UF
    AND -.->|"Android targets"| UF

    UC --> XCF
    UF --> XCF
    RET --> XCF
    UC --> AAR
    UF --> AAR
    RET --> AAR
    UF --> DYL
    RET --> DYL

    UF --> UBRN
    UF --> DART
    UF --> SNAP
```

## Why it exists

- `bleng-core` stays free of FFI runtime handles; only its pure value DTOs cross UniFFI.
- The exported foreign vocabulary (`Central`, `CentralFfiError`, `CentralScan`,
  `CentralConnection`, `OperationFailure`, …) lives in one place (`crates/bleng-ffi`).
- Generated Kotlin/Swift bindings are diffed cleanly as 6 reviewed snapshots (`api-snapshots/`),
  while checked-in `ubrn` JSI and `uniffi-dart` bindings are gated against fresh runs of the same
  compiled library image.

## Directory layout and reading order

1. `src/lib.rs` — `#![cfg_attr(not(any(target_os = "android", target_os = "ios", target_os = "macos")), deny(unsafe_code))]`, the two UniFFI components (`bleng_core::uniffi_reexport_scaffolding!()` and `uniffi::setup_scaffolding!()`), and explicit re-exports.
2. `src/central.rs`, `src/failure.rs` — `Central` constructors (`native_android`, `native_apple`), lifecycle state machine (`start`, `shutdown`, `shutdown_view`), and shared `wait_unit`/`wait_value`/`cancel_op` helpers over `bleng::failure::OperationFailure`.
3. `src/views/{adapter,companion,scan,connection,link,gatt,notification}.rs` — domain-aligned capability views delegating directly to `bleng::Bleng` and its bounded observation lanes.
4. `src/retention/{registry,abi,android}.rs` — isolated process-level retention glue (`hold`/`retire` tokens, `bleng_central_finalize_owner`, and bounded 10 s blocking retirement) exported via C ABI (`bleng_central_retain` / `bleng_central_retire` / `bleng_central_finalize_owner`) and Android JNI (`CentralLifetime`).
5. `src/uniffi_bindgen.rs` — the `uniffi-bindgen` entry point (feature `bindgen`).
6. [`integrations/react-native-bleng/`](../../integrations/react-native-bleng/README.md) & [`integrations/flutter-bleng/`](../../integrations/flutter-bleng/README.md) — the downstream adapters consuming this image.

## Android Java seam

`java/dev/blengine/bleng/rust/CentralLifetime.java` declares the image's Android retention entry
points (`hold` / `retire`); the JNI symbols are exported from `src/retention/android.rs`. The
`dev.blengine:bleng` AAR ships `CentralLifetime`, `BlengSeam`, `CompanionDeviceService`, the
companion manifest and JNI keep rules, and one `libbleng_ffi.so` per ABI (`arm64-v8a`, `x86_64`).

`just ffi::android-bleng-build` generates Kotlin for the ELF audit and the React Native host's
`androidTest` sources. Only instrumentation uses those bindings and JNA, sharing the app's native
image. The Maven publication has no runtime dependencies. `just binding::snapshot-check` generates
and checks the Kotlin ABI snapshots independently.

## Contract status

**Freeze tier.** Snapshotted as `api-snapshots/bleng-core-{rust,kotlin,swift}.txt` (`bleng_core` DTOs)
and `api-snapshots/bleng-{rust,kotlin,swift}.txt` (`bleng_ffi`). Adding or altering an exported
UniFFI symbol here is a **public API change** subject to reviewed snapshot governance.
