# 2026-12-13 Core lifecycle and mobile RF candidate

Local macOS arm64 worktree based on `6946b35015166047942d86e84322964f62fcd1f8` with uncommitted changes. The six binary hashes below identify the tested hosts. This run used the updated core after the [earlier Android run](2026-12-13-android-three-surface-rf.md). The earlier results are excluded from the counts below. No tag or publication was made. ABI remains unfrozen.

## Core changes under test

- A wait that resumes after its absolute deadline leaves the result available for another claim. A cancelled parked submission releases its capacity when the actor removes it. The existing mailbox and cancellation publication limits remain in force.
- The engine moves advertisements into the scan queue. The queue now follows the approved 64-advertisement and 256 KiB limits. Earlier code accepted 256 advertisements. A consumer that falls behind can now observe overflow sooner. The notification queue holds 512 values or 128 KiB, independently of the per-pull batch size.
- FFI startup delegates backend disposal to the gate after handoff. Failure reporting preserves known startup and cleanup facts, including interruption during rollback.
- A trial reverse connection index was dropped after the delivery benchmark showed no improvement at 64 connections. The retained scan change reduced requested allocations per event from 10.06 to 2.06 and requested bytes from 608.8 to 321.8 in the 64-item batch case. Measurements used `pixi run just test::delivery-bench` on the local in-memory path. Timing and allocation measurements exclude the mobile runtime and radio.

## Host builds and sessions

`pixi run just` built the three development-signed iPhone hosts, then ran each `ios-managed-sequence` with `--tier full` on the connected iPhone 14 Plus. Android used the PHB110, API 36, with managed permission and scene IPC access. Both platforms used DK-A, Multifunction Fault v2 A, `jlink:<dk_a-serial>`, with its configured profile and contract. Each session used its own lease and frozen candidate. No fixture image or system Bluetooth setting was changed.

| Platform | Surface | App tree or APK SHA-256 | Session | Passed |
|---|---|---|---|---|
| iOS | RN Release | `6f13502ed86bbb12fc23a5c6e6ad81c201c870daee51c5377708a6155b92c197` | `9d09f1b7-d0ec-4d44-b978-77ab7de175d7` | 18/18 |
| iOS | Flutter Release | `18e801d41cf98736b7c98037b1271b676aac2a20e166d58dfcb27af633aac688` | `bb546c81-976f-4f06-8e81-85789e3ac8da` | 18/18 |
| iOS | Tauri Debug | `ac80b461bcd02ff7c5f4755273cf380e0446eb2166faffb5f4470c114800c295` | `46d10290-2ed5-4e7a-a3fa-9dca3147865c` | 18/18 |
| Android | RN Release | `4d8e7f65e8ae18ee2cf61873be658345adaa73c2ec2cadc485ac61fdc5f901b0` | `afcfecbe-18e1-497d-a4b5-4187d47f6ea6` | 18/18 |
| Android | Flutter Release | `4e563e4a5f23917535683efb5c8b4184082d321eca198cdff9a1b1783be10024` | `6c454a74-e795-430a-9925-9e4015ba65e7` | 18/18 |
| Android | Tauri Debug | `59c401d6cb1d1218b1a47f74f0062897a44f9a487d7374edc2163142faead5ac` | `7bd02c4d-5c2b-490c-9ba6-212dd15e8706` | 18/18 |

Local evidence roots use `.work/{ios,android}-native-sequence/2026-12-13-rn-021-core-a` and `.work/<surface>-<platform>-managed/2026-12-13-<surface>-021-core-a` for Flutter and Tauri. Each root contained the exact 18 scenes in `tools.rf.sequence.ORDER`, including cancellation, ATT and CCC rejection, background delivery and ten-cycle recovery. `verify_ios_session`, `verify_android_session` and `verify_scan_bundle` independently validated all six sessions and 108 scene bundles after execution. All sessions reported `released`, each scene had an empty cleanup error list and each fixture reported `passed`. Android permission grants matched their baselines. All three Android hosts were stopped, the fixture provider reported stopped and the test apps remain installed. All bundles retain `host_gate_status=pending`.

## Validation and limits

- `pixi run just test::core` passed 43 core, 403 engine and 77 FFI tests. All five named `test::offline-stress` cases passed. A concurrent Dashboard rebuild temporarily removed files embedded by the desktop CLI during lint. `desktop::web-stale`, `lint` and `verify` passed after the build finished. `verify` included 859 workspace and 71 Tauri tests. `test::tools` passed 1,040 tests and 2,882 subtests.
- `ffi::android-candidate-build` rebuilt the AAR. RN and Flutter each passed the 28-method minified seam check. Both packaged native libraries matched the AAR byte-for-byte on arm64-v8a and x86_64. Tauri linked Rust directly. `package::apple-smoke` passed. Offline `package::release-smoke` initially lacked cached `acorn@8.19.2`. The registry-enabled run and the subsequent isolated offline rerun both passed typecheck and 66 tests. `package::stale-strict` reported six fresh packages and a fresh export. All entries in `SHA256SUMS` verified.
- SHA-256 of `release.json` is `35051f2a71efc721dea506e843b92619a5b67740974d4b631425daf463074bcc`. The XCFramework ZIP digest is `dccf25d7a75db1e6dc7e8ea3d19d21bf43af0fd3c1dd690cd0ee3432ec944b9d` and the AAR digest is `252249db99396e6b1ec9abc7f22b53d6ea5985e53c00b1d990121fab0992b5f6`.
- Interactive bonding, system radio loss, permission revocation, physical multi-peer traffic and sustained RF load remain untested on this candidate. The existing iOS CCC continuity limitation remains open. These results cover only the listed devices and hosts.
