# 2026-12-13 Android managed RF on three surfaces

Local candidate `0.2.1` built from the uncommitted worktree based on `6946b35015166047942d86e84322964f62fcd1f8`. The APK hashes below identify the tested binaries. The run crossed local midnight (UTC+08). The output directories use the starting date. ABI remains unfrozen and Apple acceptance remains open.

## Scope and prerequisites

Android physical DUT PHB110, API 36, connected over USB. All three sequences used the configured DK-A, Multifunction Fault v2 A, `jlink:<dk_a-serial>`, with matching contract and profile under `tests/peripherals/nrf52840/firmware/`. The previously captured installed firmware SHA-256 was `7eec5c77a5d5a3df5bc21f1ea90d54c34cfef7795e68ec4d818e3b9d43fd475f`. The harness checked live fixture identity under lease. No firmware programming or system radio toggles were performed.

The RN host initially failed Kotlin compilation on the removed `fabricEnabled` reference. The RN 0.89 two-argument activity delegate fixed the host. `pixi run just react-native::formal-host-android-minify` and `pixi run just flutter::consumer-android-minify` each reported 28/28 JNI methods after shrinking. For both APKs, `libbleng_ffi.so` matched the [candidate AAR](2026-12-12-cross-platform-package-candidate.md) byte-for-byte for arm64-v8a and x86_64. `pixi run just tauri::android-build aarch64 debug` rebuilt the workbench and Dashboard. `pixi run just desktop::web-stale` confirmed 37 current inputs. Tauri assembles the engine directly and used a debug build.

## Managed runs

Each run used the corresponding `pixi run just` recipe with `--tier full`, the frozen APK digest, DK-A contract, profile, port and J-Link identity, `--authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root`. Root was scoped to the Android test hosts through the managed runner. The three runs were sequential.

| Surface and recipe | APK SHA-256 | Session | Passed |
|---|---|---|---|
| RN `react-native::formal-host-android-managed-sequence` | `ba0609f17a47ed3ab2e69e3ac2f347479c01957e853aad9240837541d6d4e27e` | `77032a33-b7c7-49cc-ab14-7b7bc3409f0c` | 18/18 |
| Flutter `flutter::consumer-android-managed-sequence` | `646eaced11308c284b8df995bc94041e330084e4c3790c2004422059dd5ee636` | `c039f5c3-59c5-4231-8295-25bdd967bff8` | 18/18 |
| Tauri `tauri::android-managed-sequence` | `b2f8404db36a755ffd0be592cd8b231d05339ae3a05d3685aaf289fb26240f5c` | `412410c3-3828-4c63-a6fa-bba09459e084` | 18/18 |

Local evidence roots:

- `.work/android-native-sequence/2026-12-12-rn-021-full-a/`
- `.work/flutter-android-managed/2026-12-12-flutter-021-full-a/`
- `.work/tauri-android-managed/2026-12-12-tauri-021-full-a/`

Every sequence covered scan, notification, indication, background, I/O, link facts, disconnect, descriptor I/O, inventory adoption, connect failure, connect cancellation, auto-connect, cancellation, write rejection, CCC enable and disable rejection, recovery and ten-cycle recovery.

An independent local re-read required the exact 18-scene inventory from `tools.rf.sequence.ORDER`. `verify_android_session` and `verify_scan_bundle` verified all three sessions and 54 bundles. All reported `status=passed` at scene level, `cleanup_errors=[]`, no primary failure, `fixture_status=passed`, and `host_gate_status=pending` as required by the verifier. The sessions reported `released`, stopped their own test Apps, released the phone lease and restored the original SCAN and CONNECT permission grants. The fixture provider reported stopped. Test APKs remain installed.

## Evidence limits

This establishes the tested Android paths on one phone and one physical peripheral. It leaves iPhone validation, interactive bonding, permission revocation, system Bluetooth loss, sustained load and other OEMs unverified for this candidate. The available iPhone Apps predated the engine changes. No iPhone App was signed or installed. Release review and ABI freeze remain separate decisions.
