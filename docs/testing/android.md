# Android backend & physical-device validation

[English](android.md) · [简体中文](android.zh-CN.md)

## Architecture & verification lanes

BLEngine ships **one** Android BLE implementation: [`backends/android`](../../backends/android/README.md)
(`bleng-backend-android`), a pure-Rust state machine behind a thin mechanical Java seam
(`BlengSeam.java` + platform-bound `CompanionDeviceService.java`, minSdk 31). All three mobile
frameworks share that single backend:

```mermaid
flowchart LR
    Rust["backends/android"] --> AAR["dev.blengine:bleng AAR"]
    AAR --> RN["RN Release APK"]
    AAR --> FL["Flutter Release APK"]
    Rust --> TR["Tauri Android APK"]
    RN --> R8["minified_seam (28/28)"]
    FL --> R8
    TR --> R8
    R8 --> RF["tools.rf 18-Scene RF"]
```

| Lane | Entry point | What it proves |
|---|---|---|
| **Rust backend unit suite** | `pixi run cargo test -p bleng-backend-android` | Serialized GATT queue, watchdog, cancellation, address/UUID mapping, and callback delivery outside locks |
| **Precompiled `dev.blengine:bleng` AAR** | `pixi run just ffi::android-bleng-build` (re-audit: `just ffi::android-bleng-audit`) | Single audited native image (`bleng_core` + `bleng_ffi` inside `libbleng_ffi.so`) + `BlengSeam.java` + `CentralLifetime.java` |
| **R8 / ProGuard DEX seam audit** | `just react-native::formal-host-android-minify`, `just flutter::consumer-android-minify`, `just tauri::quickstart-android-minify` | Forces R8 minification and inspects shipped DEX bytecode (`tools.platform.android.minified_seam --expect-minified`) to prove all **28/28** `BlengSeam` JNI methods survive shrinking |
| **Engine reload & CDM instrumented gates** | `just react-native::formal-host-android-engine-reload <serial>`, `formal-host-android-companion-presence <serial>` | Multi-slot owner retirement across live `ReactHost.reload()` and `CompanionDeviceService` appear/disappear transitions |
| **Managed 18-scene RF (RN / Flutter / Tauri)** | `just react-native::formal-host-android-managed-sequence`, `just flutter::consumer-android-managed-sequence`, `just tauri::android-managed-sequence` | Physical Android Bluetooth controller + attested nRF52840 Multifunction Fault v2 BTP peer across all 18 shared RF scenes |

## Why the offline R8 `minified_seam` gate is mandatory

Rust invokes `BlengSeam` static methods dynamically via JNI `GetStaticMethodID`. Because R8 cannot see
JNI string lookups across native `.so` boundaries, a missing consumer ProGuard keep rule strips up to
26 of the 28 methods only in minified release builds (while debug and unminified builds appear green).
`minified_seam.py` inspects the compiled DEX offline—requiring no attached phone—and asserts both
that R8 actually obfuscated the APK (`--expect-minified`) and that all 28 `BlengSeam` signatures
remain intact.

## Hardware-free validation commands

```sh
pixi run cargo test -p bleng-backend-android          # backend state, watchdog & mapper unit tests
pixi run just ffi::android-bleng-build                # stage AAR + ELF single-image symbol audit
pixi run just react-native::formal-host-android-minify # RN R8 release build + 28/28 DEX seam check
pixi run just flutter::consumer-android-minify        # Flutter R8 release build + 28/28 DEX seam check
pixi run just test::tools                             # scene schemas, runner guards & BTP host tests
pixi run just peripheral::nrf52840-test               # nRF52840 v2 BTP host protocol unit tests
```

## Physical-device RF requirements & verdicts

Full execution order, `--tier gate|full`, and `manual-bonding` commands are documented in
[Mobile in-process RF scene lanes](mobile-scene-lanes.md):

- **Clean device state**: screen unlocked and awake, Bluetooth enabled, and the target package stopped
  (`adb -s <serial> shell am force-stop <app-id>`). Runners refuse to adopt a running PID or an
  occupied phone/DK lease.
- **Attested v2 BTP peer**: live nRF52840 Multifunction Fault v2 fixture matching the reviewed
  contracts and profiles under `tests/peripherals/nrf52840/firmware/{contracts,profiles}/`.
- **Android 5-scans / 30-second throttle**: `managed-sequence` automatically spaces scan-heavy scenes
  so Android's `AppScanStats` never silently drops the 6th scan within a 30 s window.
- **Sealed verdicts**: a bundle passes only when the app's pinned surface reaches every declared step,
  the BTP peer receipt agrees, and `cleanup_errors=[]`. Verify any sealed bundle offline with
  `pixi run python -m tools.rf.evidence <attempt_dir>`.
