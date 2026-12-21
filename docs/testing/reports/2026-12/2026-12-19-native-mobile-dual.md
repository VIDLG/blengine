# 2026-12-19 Dual links with Rust DK A and Zephyr DK B

**12 of 12 probes passed** in one continuous run on two physical nRF52840 DKs. One iPhone and one Android phone each ran React Native, Flutter and Tauri against Rust candidate 22 on A and the existing Zephyr Tester v2 on B. The run used the local working tree at `d231547`. It exercised two different peripheral stacks. Two native peripherals, long runs, bonding and cache survival across upgrades remain open. The standalone probes keep `host_gate_status` pending.

## What the App did

- `native-pair` opened two distinct connections, read A, disconnected A and read B on the surviving connection.
- `native-overlap` armed a single B read, confirmed that B held the request, completed the A read, confirmed the same B ticket was still held, and released it once. RN and Flutter additionally read B after disconnecting A. Tauri verified the result of the outstanding B read. The separate pair run covered a fresh read on the surviving Tauri link.

Both probes used the original [App plans](../../../../tools/rf/probe.py) and frozen read-only role. [The CLI](../../../../tools/rf/native_dual.py) held A's physical lease and only transport, while the reviewed `nrfix` wheel owned B. Each side checked its own image, Profile, peer and release evidence. Independent before/after SWD reads covered A. B stayed on its installed firmware and used UART attestation. GAP initially returned `UNKNOWN_CMD`. After an identity and idle check the SDK registered missing services, checked them again and confirmed no active advertising or connected peer. There was no flash or reset on either board during the dual tests.

| Host | iOS interval between HELD observations | Android interval between HELD observations |
|---|---:|---:|
| React Native | 889 ms | 1,372 ms |
| Flutter | 1,377 ms | 1,436 ms |
| Tauri | 1,401 ms | 1,635 ms |

Intervals include App and IPC scheduling. All six reads retired with their original tickets. The 186 App steps used 12 run IDs, 12 phone sessions and 12 B fixture sessions, all distinct. Both boards remained on their respective original boots. All 12 phone sessions released, B stopped advertising and closed, and A went idle after each run. The 13 full A boundaries cover generations 29 through 53. A separate post-run check confirmed generation 53, 25 cumulative disconnects, zero notification records, observation off and four unchanged startup settings.

## Earlier attempts

Four failures were preserved outside the [continuous index](2026-12-19-native-mobile-dual.json). The values below are the private manifest SHA-256 digests.

| Attempt | Observed result | Digest |
|---|---|---|
| RN Android pair | The single-board APK rejected `dualProbe` at open. The original coordinator then waited for a connection. Failed App verdicts now stop before that wait. | `33ad52a354f4c1974d1551e071259f60947218fabce58eab25c33a18d79078ef` |
| RN Android overlap | First handoff timed out before publishing the ARM witness. | `a72f7eca16653f8d5664fa2f07857c5a8d91636326e75591bfb550fd4cd28388` |
| Independent RN reproduction | Timed out reading STATUS after ARM. The process check ran on every BTP request. The fix checks the process once per handoff and retains per-request ownership, CLI liveness and deadline checks. | `b60c468f2142c57236165fd8cf01839600690b167695188072273ca1aa20b8e1` |
| Flutter iOS pair | Open timed out at 30 s. The old binary contained historical selectors and lacked the current target fields. A remained non-idle after the CLI exited. A new lease after expiry verified generation 29 before the continuous run. | `433b8873ab38fc857c1bdef0b63dbf761adeb1e1e5b2a08042ba074c8a5ffddf` |

The two Android harness APKs below were verified against the [reviewed build digests](2026-12-15-nrftest-wheel-fault-replay.md). Flutter iOS was rebuilt and development-signed with `just flutter::consumer-ios-device-build`. The other three binaries came from the [single-board comparison](2026-12-19-native-mobile-parity.md). The changed Apps give this run a separate scope.

| Host | iOS App tree SHA-256 | Android APK SHA-256 |
|---|---|---|
| RN | `2a3d9945c499e9a0c923acc3e1c82dc319bacba0940a19d78d8e539356dd84d8` | `81757b1faf333c130b5b3109f52346cbd28e79951f1029987fcbbb2da1f65bae` |
| Flutter | `67a3707eee2396b0e32fabae4b94db5f5bf55ca2186b49cf3b3bdfc0949cf67e` | `c8c6758c2c299b79f195d7eb32e06a096da32e51b073cdeacd04e7a4f9cd83b8` |
| Tauri | `1d2d6a940b589b091fb1f1858b4ae6d0229fb068f9586dfffc918f508132c3a2` | `59c401d6cb1d1218b1a47f74f0062897a44f9a487d7374edc2163142faead5ac` |

## Offline replay

This uses the post-reinstall A binding, the frozen host 25 and the original local evidence. The B read-only baseline and final check both hashed to `14b38946eb6a39604ca65dd1d0814adbe08abc359db68f9916ce9d8994d3529a`. B image identity was `a72a4f8b54e29a531d015ddce11ac5e86ffeb44ef73913565f2cb8f2cb5eeceb`. The [operator guide](../../../../tests/peripherals/README.md#mixed-dual-link-probes) covers admission and failure handling.

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile .work/dk-mixed-22 \
  --index docs/testing/reports/2026-12/2026-12-19-native-mobile-dual.json \
  --pin 7930cf9e010bb750151449ecbd7e0bfc86e2df484983da83d149129e85b6ada7 \
  --source .work/dk-rollback-22/host-a-25 --image .work/dk-mobile-22/build-a-22 \
  --binary .work/dk-mobile-22/nrfix \
  --binding .work/dk-rollback-22/restored-cancellation 2dd7f3d5cf0f65b9dbcfacef643b4774dfec24586c95df5b521be19de11922e7
```
