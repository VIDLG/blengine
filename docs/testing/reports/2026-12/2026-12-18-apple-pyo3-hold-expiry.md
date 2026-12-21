# 2026-12-18 Apple held reads with a retained board receipt

On macOS arm64, [the isolated worker](../../../../tools/rf/pyo3_worker.py) kept the original DK A lease after `gatt` failed. The Apple Central observed ATT `0x0e`, read the frozen value again on the same link, disconnected and disposed. The worker then called `verify_hold_expiry` once using the SHA-256 of the delivered ticket. The SDK confirmed the original owner, a single restart and two identical STATUS bodies. The board reported `hold-expiry`, `hold-expired`, no callback, unchanged `READ_1`, transmission completed, no infrastructure failure and all references released.

The board was still advertising. The worker checked `NotIdle`, kept the physical lock during a 122-second quiet period and matched the final idle inspection on a fresh lease. Each passing held read was independently verified with `--binding` alone and with `--binding` plus two SWD receipts. The latter returned `binding_scope=operation+idle-boundaries`. The [older v1 evidence](2026-12-18-apple-native-retirement.md) still verifies with `idle-boundaries` only. The [operator guide](../../../../tests/peripherals/README.md#cancellation-and-timeout-during-a-held-read) covers both formats.

## Results

Directory names are relative to `.work/dk-parity-16/`. The SDK clock starts at observation of the held event. The Apple clock starts at read submission. All four holds were configured for 2000 ms.

| Directory | Generation | SDK exception and elapsed time | Apple ATT elapsed time | Receipt SHA-256 |
|---|---|---|---|---|
| `held-proof-01/held-cancel` | 72 → 74 | `EvidenceError` in the coordinator | Unknown | `d477adce7c05131c42795b1317a0b1099888335a98b821e0527ecb12e47248ad` |
| `held-proof-01/cancel-02` | 74 → 76 | `CancelledError`, 3 ms | 2018 ms | `fee51ef9e57ffc7a5d6ea2635f621b0ce3a5307e1fe11a462426c958a37207ae` |
| `held-proof-01/timeout-01` | 76 → 78 | `TimeoutError`, 1976 ms | 2042 ms | `c1f7aefdaf14ea2428404d07b4b1122324774ed0b269385fe6c13c7b213a0e37` |
| `held-proof-02/cancel` | 78 → 80 | `CancelledError`, 34 ms | 2016 ms | `910297c6a00947bf7a2c41547c7570ae5561e6f1aefb7eb9696739097f6087b5` |
| `held-proof-02/timeout` | 80 → 82 | `TimeoutError`, 1970 ms | 2018 ms | `7fa6b7b97135f3801849170d5ee8f120385f7d01ccd3839ee1f216ce68169ef3` |

The first digest belongs to `failed.json`. The other four belong to `passed.json`. The first failure was recorded after about four seconds with only the exception class. The separate readback at generation 74 confirmed idle after the lease window. The coordinator now preserves the failure stage and recognized SDK error kinds. A separate in-memory regression reproduced an early query during the controller's transition back to advertising. The second wheel waits for that transition within the original diagnostic deadline. The cause of the first hardware failure remains unknown.

Two further checks used the second wheel. `held-proof-02/release` at 82 → 84 produced `read-completed` with ATT zero after cancellation of the queued read. Its pass digest is `f192c6319bdb63f38529aa33e432e1caf819fcca18470870289b1644eca6535e`. `held-proof-02/gatt` at 84 → 86 checked the four deliberate ATT rejections, notification and confirmed indication. Its pass digest is `091a3ec42232f4963c422159721541d458425607ef0d8e3bb98d87fd553a7b4e`. Both matched their respective frozen Python references at MTU 185. Two peer-free nrfix checks then reached generation 88 Idle with 35 disconnects and 7 retained records.

## Inputs

| Input | SHA-256 |
|---|---|
| Host 20 | `78c92ee653dbc6666653eb80a4139fdbb9568568370052b567fc66eb2d3a9f0c` |
| DK A candidate 16 manifest | `565f8217b8be4964822e6b9e18b68d16c6b46f091afccd3671c2913a449b221f` |
| First wheel | `152ca0b8a3142d2cfd58858284cd636a931bebfd239f2c568e350220924b0745` |
| Second wheel | `f0f29c81fac6e197eebfc94f7526e1d2cdba772a0d330203f6e0efef9acc1ee1` |
| `p5-compare` `rf_timeout` | `2b0bf1b038e22cfda9c5c72dc473731a94dda80363c59b7db5145ed05d77a361` |
| `p5-compare` `rf_gatt` | `b12e2667ea433c3e8439b6d183420949a0c05d501ea4462038a4b2426c03f89f` |
| `retirement-01/python-cancel` | `d6fd64a2b512d76905ced9b80a0f33a9e937fd3ee991a29ebcc9d6637fd72993` |
| `retirement-01/python-gatt` | `9a376c59bc313e8470cd26f5d339c5857e119cad18f5af6ee89d4c94f3e92464` |
| SWD worker | `85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f` |
| `swd-74.json` | `195ca5108e195d40bb3511e432cc3f786b2ec4be62bf767e165f9e9f48087a01` |
| `swd-76.json` | `176cc8e1ca4051f51e8befcc31d293e4744e5315ba95c81308ba7a254f0f616f` |
| `swd-78.json` | `133ddf877447b1004de372057c80a1500a60bd2bcbfa7f7dceaec755985b38b1` |
| `swd-80.json` | `eec0bb3d0bc1b4b9da4ac0025bd373b9392f1b1c0a32d781adc824e510487ca4` |
| `swd-82.json` | `089c5e3fe6ae5e5f393c6e87c071eef05391ba23a1e209820fe0e77ea21ef327` |

## Offline replay of the second wheel

```sh
pixi run --locked --no-install python -B -m tools.rf.pyo3_apple verify .work/dk-parity-16/held-proof-02/cancel --pin 910297c6a00947bf7a2c41547c7570ae5561e6f1aefb7eb9696739097f6087b5 --source .work/dk-parity-16/host-a-20 --image .work/dk-parity-16/pyo3-01/build-a-16 --wheel .work/dk-parity-16/held-proof-02/nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl --central .work/cargo-target/p5-compare/debug/deps/rf_timeout-1ae0da5d80faeb5c --binding .work/dk-parity-16/retirement-01/python-cancel d6fd64a2b512d76905ced9b80a0f33a9e937fd3ee991a29ebcc9d6637fd72993 --swd .work/dk-parity-16/held-proof-02/swd-78.json 133ddf877447b1004de372057c80a1500a60bd2bcbfa7f7dceaec755985b38b1 .work/dk-parity-16/held-proof-02/swd-80.json eec0bb3d0bc1b4b9da4ac0025bd373b9392f1b1c0a32d781adc824e510487ca4 85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f
pixi run --locked --no-install python -B -m tools.rf.pyo3_apple verify .work/dk-parity-16/held-proof-02/timeout --pin 7fa6b7b97135f3801849170d5ee8f120385f7d01ccd3839ee1f216ce68169ef3 --source .work/dk-parity-16/host-a-20 --image .work/dk-parity-16/pyo3-01/build-a-16 --wheel .work/dk-parity-16/held-proof-02/nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl --central .work/cargo-target/p5-compare/debug/deps/rf_timeout-1ae0da5d80faeb5c --binding .work/dk-parity-16/retirement-01/python-cancel d6fd64a2b512d76905ced9b80a0f33a9e937fd3ee991a29ebcc9d6637fd72993 --swd .work/dk-parity-16/held-proof-02/swd-80.json eec0bb3d0bc1b4b9da4ac0025bd373b9392f1b1c0a32d781adc824e510487ca4 .work/dk-parity-16/held-proof-02/swd-82.json 089c5e3fe6ae5e5f393c6e87c071eef05391ba23a1e209820fe0e77ea21ef327 85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f
```

The new proof covers a single interrupted deferred read on one physical boot. It grants no operation authority after failure. Mobile platforms, write or CCC interruption and process death during a held operation remain outside this run.
