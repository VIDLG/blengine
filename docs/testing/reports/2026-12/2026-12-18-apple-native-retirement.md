# 2026-12-18 Apple owner exit and held read recovery

The macOS arm64 Central used DK A, candidate 16 and frozen host 20. The native CLI, the isolated PyO3 wheel and the frozen Python host used separate leases. The coordinator retained its reviewed pure Python wheel. The [operator guide](../../../../tests/peripherals/README.md#native-owner-exit-during-an-apple-connection) describes the commands and private files.

## Results

- **Connected owner exit.** After Apple read `READ_1` and the native CLI witnessed Connected, the coordinator sent `SIGTERM` to its own CLI child. The child exited with status `-15` and zero output bytes. Apple then requested the matching disconnect, observed its completion, disposed the backend and checked zero resources. A fresh lease queried the retained owner, observing `restarts=1` and `lease_expired=true`. The independent inspection matched. The full run took 121.10 seconds. Disconnects increased from 9 to 10. Both notification records survived.
- **Channel completion.** Closing the coordinator immediately after receiving `finished` preserved the worker's result. The SDK verified peer departure, one restart and passive closure. The isolated worker checked the subsequent idle snapshot. A later explicit cancellation remains meaningful until cleanup completes.
- **Held reads.** The [worker](../../../../tools/rf/pyo3_worker.py) submitted one deferred read and never sent a release. It confirmed that closing the busy lease failed. The [Apple test](../../../../backends/apple/tests/rf_timeout.rs) required a GATT error with ATT `0x0e` for the original command, read the expected value again on the same connection and database, disconnected and disposed. Both scenes observed `NotIdle` immediately after disposal. The worker retained its lease for a 122-second quiet period. The following idle inspection agreed with a second inspection on a fresh lease.

| Scene | SDK time from `held` to exception | Apple time from read submission to ATT `0x0e` | Generations |
|---|---|---|---|
| `held-cancel` | 1 ms, `CancelledError` | 2041 ms | 40 → 42 |
| `held-timeout` | 1969 ms, `TimeoutError` | 2018 ms | 42 → 44 |

The two measurements use different start events. The configured hold was 2000 ms. The [offline check](../../../../tools/rf/pyo3_held.py) verified both complete idle snapshots against separately pinned SWD readbacks and the physical boot in `python-cancel`. Its `binding_scope=idle-boundaries` applies only to those snapshots. The failed GATT operation supplied no successful cycle or terminal ticket receipt. The ATT code alone cannot identify the decision source. The owner-bound lease expiry evidence belongs to the separate `connected` run.

## Inputs

The evidence root is `.work/dk-parity-16/retirement-01/`. Keep private bindings, raw logs and the owner witness on the original host. The final comparison used a fresh Apple build directory and retained earlier binaries for offline verification.

| Input | SHA-256 |
|---|---|
| Host 20 | `78c92ee653dbc6666653eb80a4139fdbb9568568370052b567fc66eb2d3a9f0c` |
| DK manifest | `565f8217b8be4964822e6b9e18b68d16c6b46f091afccd3671c2913a449b221f` |
| Pure Python coordinator | `5d25696b2c14b28db830c372b0156ca20b103e4593d873a13acbfa6d0e4a05b5` |
| Native CLI | `e9718a197c07d3efdcf93d0c753a7b7be8b3d5c0ebaa1c7ccf133fecede27cce` |
| PyO3 wheel | `b8f95cfb7c88f9cdcafaf690a6a3025166331ebec0a32e440eb5044695ea8e0d` |
| SWD worker | `85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f` |
| `p5-retirement` `rf_gatt` | `f30494c1781e18bca7e69d57a2779600a43b019a0770283ee27e71d594e1fb00` |
| `p5-held` `rf_timeout` | `3c8fc8e0283c6b78fd1aeefaff6b6a18fbaf033947946ac6365f41e577654f30` |
| `p5-compare` `rf_gatt` | `b12e2667ea433c3e8439b6d183420949a0c05d501ea4462038a4b2426c03f89f` |
| `p5-compare` `rf_timeout` | `2b0bf1b038e22cfda9c5c72dc473731a94dda80363c59b7db5145ed05d77a361` |
| `swd-held-before.json` | `858e2cac82ba36ed9491d1e9ced93e4a728c4670c36e9a3908007f21bfaa007d` |
| `swd-held-cancel.json` | `fe02751f7d2712e96d1f869977d28f52b2b9b14461309aa98bd2cb41e221b5ec` |
| `swd-held-timeout.json` | `c10f7c2db961ce7fc3a1cebf547606e20ab70c9c80a62747dd988f80ed86bc09` |

## Receipts

| Directory | Generation | `passed.json` SHA-256 |
|---|---|---|
| `connected` | 32 → 34 | `1e3f63b7244c7d2aad80c330a988d96855381f6dcc4b107a98ca389f5ec130db` |
| `gatt` | 34 → 36 | `4e9e13742123a47524059982132b8d37ba3348a1c8669c48793cc0621900569c` |
| `cancel` | 36 → 38 | `b46c5e1c82dbc4409f35bdea426ec3c721b4e38fc0b235c1a7eb0e2bf8c70557` |
| `held-cancel` | 40 → 42 | `b3d204ce09bc58aca042b228fb6cb795d90d29c06dd5e3a495bb45dceb05b033` |
| `held-timeout` | 42 → 44 | `355e7ed68af84153223d5d28fdfa066c590aef8f6b15a1165ad903b0b2fd3313` |
| `python-gatt` | 44 → 46 | `9a376c59bc313e8470cd26f5d339c5857e119cad18f5af6ee89d4c94f3e92464` |
| `read-final` | 46 → 48 | `cc2ee54752f29face8611792119bbefd6ffb40d491568831414ad48d82d042a3` |
| `gatt-final` | 48 → 50 | `82d83a2df81187a11bddcb172226487a7db8ea46e93f133056138d6b853b37d2` |
| `cli-gatt` | 50 → 52 | `7475ffeeb8d65bb4cb271dcfd63be7a306e0e9e579ed7b70722489dedca1647e` |
| `python-cancel` | 52 → 54 | `d6fd64a2b512d76905ced9b80a0f33a9e937fd3ee991a29ebcc9d6637fd72993` |
| `cancel-final` | 54 → 56 | `332adcc07fa1e3939052463a74f14ed78bc7c3b28cc23d5c4b66aec994e27175` |
| `cli-cancel` | 56 → 58 | `38dcd6f6fe72cf178bab71a70364682625d5e13683279cb17ba2fb87146802ec` |

The early `gatt` and `cancel` checks used the [previous Apple binaries and Python comparison runs](2026-12-18-apple-pyo3-gatt.md). Two peer-free nrfix checks advanced generation 38 to 40. The final seven connections used `p5-compare`. Both Rust entry points matched their Python references for the four rejections, notification, confirmed indication and queued cancellation. The successful native connections reported MTU 185. The final inspection at generation 58 recorded 21 disconnects, 5 retained records and capture disabled. Independent readback matched all 196000 bytes and four startup settings.

## Offline verification

The following commands use local evidence copies only. For `held-timeout`, use the second pair of consecutive SWD receipts. For the successful GATT and cancellation runs use the [PyO3 directions](../../../../tests/peripherals/README.md#apple-scenes-with-the-pyo3-candidate) and `tools.rf.native_compare` with the corresponding Python reference in the table.

```sh
pixi run --locked --no-install python -B -m tools.rf.native_retirement verify .work/dk-parity-16/retirement-01/connected --pin 1e3f63b7244c7d2aad80c330a988d96855381f6dcc4b107a98ca389f5ec130db --source .work/dk-parity-16/host-a-20 --binary .work/dk-parity-16/retirement-01/nrfix --manifest .work/dk-parity-16/pyo3-01/build-a-16/manifest.json --central .work/cargo-target/p5-retirement/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-16/python-cancel-20 0ea9d05e050df7237b0da281b37b79480592cf01e6529fdf26626b126e7bfbf6
pixi run --locked --no-install python -B -m tools.rf.pyo3_apple verify .work/dk-parity-16/retirement-01/held-cancel --pin b3d204ce09bc58aca042b228fb6cb795d90d29c06dd5e3a495bb45dceb05b033 --source .work/dk-parity-16/host-a-20 --image .work/dk-parity-16/pyo3-01/build-a-16 --wheel .work/dk-parity-16/retirement-01/nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl --central .work/cargo-target/p5-held/debug/deps/rf_timeout-1ae0da5d80faeb5c --binding .work/dk-parity-16/retirement-01/python-cancel d6fd64a2b512d76905ced9b80a0f33a9e937fd3ee991a29ebcc9d6637fd72993 --swd .work/dk-parity-16/retirement-01/swd-held-before.json 858e2cac82ba36ed9491d1e9ced93e4a728c4670c36e9a3908007f21bfaa007d .work/dk-parity-16/retirement-01/swd-held-cancel.json fe02751f7d2712e96d1f869977d28f52b2b9b14461309aa98bd2cb41e221b5ec 85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f
```

## Keeping the connection open through lease expiry

A second artifact set under `.work/dk-parity-16/retirement-02/` used the same installed firmware, host and physical boot. The [Apple reader](../../../../backends/apple/tests/rf_gatt.rs) now has a `--wait-expiry` scenario through the [retirement runner](../../../../tools/rf/native_retirement.py). The first owner query must return Idle with the expired flag, one generation advance, one disconnect and no restarts. The active disconnect path still requires two generation advances and one restart.

The first attempt at generations 58 → 59 failed the Apple terminal assertion. The original test accepted only `Ok(Disconnected)`. Its log omitted the actual event details. Independent readback and a subsequent read-only retained-owner check confirmed that the board retired the link. This attempt stays failed. The [Apple backend](../../../../backends/apple/src/connection.rs) projects a peer disconnect with an NSError as an unsolicited error. The revised test checks the exact command-free event for the connection and permits `Disconnected` or the specific Apple [peripheralDisconnected](https://developer.apple.com/documentation/corebluetooth/cberror-swift.struct/peripheraldisconnected) error. It rejects watchdog timeouts, other platform errors and locally requested disconnects. The production backend is unchanged.

The second attempt at generations 59 → 60 observed `CBErrorDomain/7` at 120149 ms after CLI launch and completed the Apple process at 120150 ms. The CLI child exited with `-15`. The board reported `nrfix-connected-expiry-v1`, `lease_expired=true`, `restarts=0`. The same executables then passed the original active disconnect path at generations 62 → 64. Both runs passed `verify --binding` against the first set's `python-cancel`. The new PyO3 wheel reconnected after both retirements and matched `python-gatt` and `python-cancel` with their respective `p5-compare` binaries.

| Second set input or receipt | SHA-256 |
|---|---|
| Native CLI | `059f722e9ca3a290e53bf2e80b0e83480034615301ff20be284da087120e83cf` |
| PyO3 wheel | `ef7f40825c72f84f4212722bf59dacfdf16b09901b4486b9f45589bc1596dc79` |
| Original `p5-expiry` `rf_gatt` | `eb0695f832b04249493a58d94307f145a54c9dbd111b36d2b28e45d05da46bfb` |
| Revised `p5-expiry-02` `rf_gatt` | `715a57a1e1e892abc2aa058db015560b4af9b701d1d811661482bbb008fe8659` |
| `connected/failed.json` | `7c584187637045ef7efef2f762f4a733a0c7d6e759d87db7178e1f3466d5db3f` |
| `expiry-02/passed.json` | `731722041c803bb6c6888a6487255b7e91f391423ea068946ef3b05a83e5a685` |
| `gatt/passed.json` | `07469441b5aa8a6fb6ff79165de757e9cdecb074c87a436cb9238ab6a746ae63` |
| `central-first/passed.json` | `c944fe27086437675e2126c852c679df7729a367ab71aa616e436dbed6aecb59` |
| `cancel/passed.json` | `64cc5eb14fcc686dad002b6861732e0ce02eb23b4d9c951bf333d80d35bb7bb3` |
| `held-cancel/passed.json` | `85da604cc513c809572e9259473ac076f00dfc730537b5638ed60a7dde6c8a61` |
| `held-timeout/passed.json` | `4e7ae7ed52d32fc7393b9016b0bf15564d73930a476f010f396ef47cf84054bb` |
| `swd-held-before.json` | `6d7a292c895bc283ee05ecfd48822465a84cf59038873a600d5a3770a9193ede` |
| `swd-held-cancel.json` | `f7a80e7051984cfee16b663ddc65bfc432ece7e6833dede814a8fc7c92e9cfc6` |
| `swd-held-timeout.json` | `07a027f760cd9e3d9752d1576888c405ca74d1ac1de87a3ad72b882b4c4cfada` |

```sh
pixi run --locked --no-install python -B -m tools.rf.native_retirement verify .work/dk-parity-16/retirement-02/expiry-02 --pin 731722041c803bb6c6888a6487255b7e91f391423ea068946ef3b05a83e5a685 --source .work/dk-parity-16/host-a-20 --binary .work/dk-parity-16/retirement-02/nrfix --manifest .work/dk-parity-16/pyo3-01/build-a-16/manifest.json --central .work/cargo-target/p5-expiry-02/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-16/retirement-01/python-cancel d6fd64a2b512d76905ced9b80a0f33a9e937fd3ee991a29ebcc9d6637fd72993
```

Two peer-free checks in nrfix brought the board to generation 68. The second wheel then repeated both held reads with `p5-compare` `rf_timeout`. Cancellation took 5 ms and the SDK timeout took 1979 ms. Apple observed ATT `0x0e` at 2017 and 2018 ms respectively, then read the expected value on the same link. Both offline checks passed with `binding_scope=idle-boundaries` using the second set's SWD receipts and the first set's `python-cancel` reference. The last check found generation 72 Idle with 28 disconnects, 6 retained records and capture disabled.

The results cover one DK and macOS. Mobile, dual-board, power loss and persistent UART failure remain untested here. The default fixture and published assets are unchanged.
