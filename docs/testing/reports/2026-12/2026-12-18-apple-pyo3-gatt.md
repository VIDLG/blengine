# 2026-12-18 Apple GATT with the PyO3 channel and the native CLI

The [PyO3 coordinator](../../../../tools/rf/pyo3_apple.py) used the same Apple tests and application handoffs as the [CLI coordinator](../../../../tools/rf/native_apple.py). Both were independently compared with the frozen Python reference on one physical boot of DK A, candidate 16. All six sessions used the same Profile, firmware, host 20 and coordinator SDK. The [earlier read-only test](2026-12-18-apple-pyo3.md) used a different wheel. The command guide is in the [peripheral README](../../../../tests/peripherals/README.md#apple-scenes-with-the-pyo3-candidate).

## Runtime inputs

| Artifact | SHA-256 |
|---|---|
| Host 20 | `78c92ee653dbc6666653eb80a4139fdbb9568568370052b567fc66eb2d3a9f0c` |
| Candidate 16 manifest | `565f8217b8be4964822e6b9e18b68d16c6b46f091afccd3671c2913a449b221f` |
| PyO3 wheel | `5ea15557cfcaf16c8dbde26f91618314957463127232d22bf8497e9957c365f6` |
| Native CLI | `43a18622f1ef849cabae1ebaee32b40602a5ada7e8386d77ac9f0fbd0865f0f1` |
| Pure Python coordinator wheel | `5d25696b2c14b28db830c372b0156ca20b103e4593d873a13acbfa6d0e4a05b5` |
| Apple `rf_gatt` | `6594f1b4ba0b8735c4f3aa423050910bc59f7772dd5770daa73ff3f75acfee59` |
| Apple `rf_timeout` | `7a2e2b8d745c986881a672192879e9e5d9fd5926e8c51ebae93092f8d40fbe24` |

## Results

All directories below are relative to the local `.work/dk-parity-16/pyo3-03/` evidence root. The original pinned DK build was reused from `pyo3-01/build-a-16`.

| Directory | Opening → closed generation | `passed.json` SHA-256 |
|---|---|---|
| `python-gatt` | 18 → 20 | `f41964485de57a750551ada6b013569e7894cbf4ceb919597e1cf7bb723611d3` |
| `gatt-01` | 20 → 22 | `21049e1758af8c5605769176a5143147a27c812ac486d419c20c4ab1c33f069d` |
| `python-cancel` | 22 → 24 | `db36432d81b28531ab7207086abd8a4603fce7b03b01b6bf832e064a342925d3` |
| `cancel-01` | 24 → 26 | `81bbadb5b2703d0628f1da167d5e0105268f55890766500fc8a65cb356661ca4` |
| `cli-gatt` | 26 → 28 | `5e537a835e66c2c5843ceb8d2dcb6d549aa23ba36b34182e2eb22726357b2d94` |
| `cli-cancel` | 28 → 30 | `a98120e204ec3dcf207e6befd8aa37430a87a615aebc8e8d1ff98e57772e0c3c` |

The extension loaded on CPython 3.13.15 with `-IBS` in a separate process. One thread held the lease during the SDK call. A second thread relayed bounded GATT events and commands. Both PyO3 scenes observed MTU 185 and one restart, then verified the post-close idle snapshot again under the same lease.

All GATT runs covered readback, four distinct ATT rejections, a notification and a confirmed indication. Both Rust entry points reported the expected unchanged values on rejection. In the cancellation runs the queued read was cancelled before the held ticket was released. The first read completed with `READ_1` and ATT code zero. Subsequent reads succeeded. Independent installation verification matched the last close at generation 30. This comparison does not include the mobile or dual-board gates.

## Offline verification

All four checks passed. The PyO3 checks returned `binding_verified=true`. They require both the same physical boot and the matching Apple executable for each reference scene.

```sh
pixi run --locked --no-install python -B -m tools.rf.pyo3_apple verify .work/dk-parity-16/pyo3-03/gatt-01 --pin 21049e1758af8c5605769176a5143147a27c812ac486d419c20c4ab1c33f069d --source .work/dk-parity-16/host-a-20 --image .work/dk-parity-16/pyo3-01/build-a-16 --wheel .work/dk-parity-16/pyo3-03/nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl --central .work/cargo-target/p5-wheel/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-16/pyo3-03/python-gatt f41964485de57a750551ada6b013569e7894cbf4ceb919597e1cf7bb723611d3
pixi run --locked --no-install python -B -m tools.rf.pyo3_apple verify .work/dk-parity-16/pyo3-03/cancel-01 --pin 81bbadb5b2703d0628f1da167d5e0105268f55890766500fc8a65cb356661ca4 --source .work/dk-parity-16/host-a-20 --image .work/dk-parity-16/pyo3-01/build-a-16 --wheel .work/dk-parity-16/pyo3-03/nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl --central .work/cargo-target/p5-wheel/debug/deps/rf_timeout-1ae0da5d80faeb5c --binding .work/dk-parity-16/pyo3-03/python-cancel db36432d81b28531ab7207086abd8a4603fce7b03b01b6bf832e064a342925d3
pixi run --locked --no-install python -B -m tools.rf.native_compare --native .work/dk-parity-16/pyo3-03/cli-gatt 5e537a835e66c2c5843ceb8d2dcb6d549aa23ba36b34182e2eb22726357b2d94 --python .work/dk-parity-16/pyo3-03/python-gatt f41964485de57a750551ada6b013569e7894cbf4ceb919597e1cf7bb723611d3 --source .work/dk-parity-16/host-a-20 --binary .work/dk-parity-16/pyo3-03/nrfix --manifest .work/dk-parity-16/pyo3-01/build-a-16/manifest.json --central .work/cargo-target/p5-wheel/debug/deps/rf_gatt-61a6c55041527f02
pixi run --locked --no-install python -B -m tools.rf.native_compare --native .work/dk-parity-16/pyo3-03/cli-cancel a98120e204ec3dcf207e6befd8aa37430a87a615aebc8e8d1ff98e57772e0c3c --python .work/dk-parity-16/pyo3-03/python-cancel db36432d81b28531ab7207086abd8a4603fce7b03b01b6bf832e064a342925d3 --source .work/dk-parity-16/host-a-20 --binary .work/dk-parity-16/pyo3-03/nrfix --manifest .work/dk-parity-16/pyo3-01/build-a-16/manifest.json --central .work/cargo-target/p5-wheel/debug/deps/rf_timeout-1ae0da5d80faeb5c
```
