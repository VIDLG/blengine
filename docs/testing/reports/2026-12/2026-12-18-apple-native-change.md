# 2026-12-18 Native Service Changed on macOS

The [Apple test](../../../../backends/apple/tests/common/service_changed.rs) completed one service addition and one removal on each of two independent connections to DK A. The installed candidate 15 and physical boot were unchanged from the [stream run](2026-12-18-apple-native-stream.md). An explicit, peer-free GATT table rebuild by nrfix advanced the idle generation from 119 to 121 before the first connection. No firmware flash, hardware reset or DK B operation took place.

## Observed behavior

- Before opening the device, the [coordinator](../../../../tools/rf/native_change.py) replayed the reviewed schema 8 host. ATT discovery on the matching simulator returned Service Changed value handle 8, CCC handle 9 and appended service handle 24. CoreBluetooth hides the numeric ATT handle. The physical firmware checked the actual value handle and CCC when processing each request.
- The Central read `READ_1` on the original session. Each change produced a confirmed board indication and a matching `GattInvalidated` event. The backend synchronously refused a read on the retired session. A new discovery on the same connection added and then removed exactly the service `5bc7c0ec-7f2f-07b2-9542-1ccda9b69994`. The new read-only characteristic returned `READ_1` after each discovery.
- The second transition waited for the application's first rediscovery and read. Both connections observed MTU 185, one restart and passive shutdown. The first database advanced 121 → 122 → 123, the second 123 → 124 → 125. Observed windows were 2314 ms and 2252 ms respectively.

## Inputs and receipts

The Apple executable was built in `.work/cargo-target/p4-change` to preserve the prior `rf_gatt` build. The native programs were verified copies under `.work/dk-parity-15`. The two runs share the same frozen inputs and Apple executable. `native-06` additionally permits repeated, alternating changes on a single connection. Repetition on one connection was exercised in the two-slot HCI simulation. Each physical connection here exercised one pair.

| Input | SHA-256 |
|---|---|
| Frozen host 19 A | `f02d1039062d6b9662bbc2a07149f9ef103ffe3459d3e5fa52a6012d98639a92` |
| DK A build manifest | `a7f08ec1c5fe035d03c64471965f2393b7720d8507ddf8fb605bcaf325ab167b` |
| Apple `rf_gatt` | `5047f7c13d81cf2be9106b31c7797f5f0fbe98ce098e2d9d6385d1a279989884` |
| `native-05/nrfix` | `2c5c0386a5f549646a3ab6391d404fac7b932702d08be2344d6fadd4e7959bca` |
| `native-06/nrfix` | `e290a0003df5ee04f9aa0b9f39d8993e51c29abb6f4c848f4a30ffc7ccfd1ca6` |

| Directory | Opening → closed generation | `passed.json` SHA-256 |
|---|---|---|
| `native-change-05` | 121 → 123 | `cf41c69c7571754b777c27f5c32db4e840c92aab5aeb6fc2a50b2a132dc6dee0` |
| `native-change-06` | 123 → 125 | `daa07a95b9fbd5d35b1965219db6081e5ab706db6af57144cdaede95a6174b55` |

The independent first idle snapshot was `b964105d26814252b18f116c71357be2b22246689224adb278678f3bc01acc8a`. The first close and second opening shared `82431051186f8668e2d69841a5be13e5775ce13c2b0fd2995bf22605714b4eb3`. The second close matched the nrfix post-run inspection `299402cb0165d5fd6c2bd7ee19f96d4beaf8f97dbb2f3ab5643390db49d2271f`. The independent SWD verification matched all 196152 installed bytes and the four startup settings.

## Offline verification

Both commands returned `binding_verified=true`. The private Python receipt anchors the physical identity and boot. The verifier checks the retained executable and manifest digests, expected layout, ordered receipts, handoffs, Apple result, close and binding. It does not execute the archived binaries or reproduce the RF exchange. See the [live guide](../../../../tests/peripherals/README.md#service-changed-on-one-apple-connection).

```sh
pixi run --locked --no-install python -B -m tools.rf.native_change verify .work/dk-parity-15/native-change-05 --pin cf41c69c7571754b777c27f5c32db4e840c92aab5aeb6fc2a50b2a132dc6dee0 --source .work/dk-parity-15/host-a-19 --binary .work/dk-parity-15/native-05/nrfix --manifest .work/dk-parity-15/native-05/manifest.json --central .work/cargo-target/p4-change/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-15/p4-python-cancellation-02 499b179a5398b0e87f9f635ea436bce310f883f980ddbe883a070ebb23e0daa9
pixi run --locked --no-install python -B -m tools.rf.native_change verify .work/dk-parity-15/native-change-06 --pin daa07a95b9fbd5d35b1965219db6081e5ab706db6af57144cdaede95a6174b55 --source .work/dk-parity-15/host-a-19 --binary .work/dk-parity-15/native-06/nrfix --manifest .work/dk-parity-15/native-06/manifest.json --central .work/cargo-target/p4-change/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-15/p4-python-cancellation-02 499b179a5398b0e87f9f635ea436bce310f883f980ddbe883a070ebb23e0daa9
```

This run covers macOS with no application notification subscription during the change. Phone caches, bonding, multiple concurrent devices and restoration of active subscriptions need separate evidence. The default fixture and release gates remain unchanged.
