# 2026-12-18 Apple regression after native DK delivery

On macOS Apple Silicon, BLEngine ran five RF sessions on DK A after nrfix installed Rust candidate 16. The first installation covered Service Changed and paired GATT. A separate rollback to candidate 15 and reinstallation of 16 preceded paired cancellation. Each pair was checked within one boot. The two physical boots were distinct. DK B was left unchanged.

## Frozen inputs

The coordinator consumed verified private copies under `.work/dk-parity-16`. The standalone Rust executable owned the serial port and physical lease during the native scenes. The Python reference used host 20. The [shared scene guide](../../../../tests/peripherals/README.md#compare-native-and-python-hosts-on-one-dk-boot) and [Service Changed guide](../../../../tests/peripherals/README.md#service-changed-on-one-apple-connection) describe the live workflows.

| Input | SHA-256 |
|---|---|
| Candidate 16 A manifest | `565f8217b8be4964822e6b9e18b68d16c6b46f091afccd3671c2913a449b221f` |
| Candidate 16 image identity | `4714fd494ca00c6cd887c01ff1f031fe31deb4720ece055d9cb849952e5f3edc` |
| Host 20 manifest | `78c92ee653dbc6666653eb80a4139fdbb9568568370052b567fc66eb2d3a9f0c` |
| Native `nrfix` 0.2.0, `native-07` | `b6e541e5939c709c361f0ba131c045166986a0c5b3cc30a807afeb4cc968b278` |
| Coordinator wheel | `5d25696b2c14b28db830c372b0156ca20b103e4593d873a13acbfa6d0e4a05b5` |
| Apple `rf_gatt` | `5047f7c13d81cf2be9106b31c7797f5f0fbe98ce098e2d9d6385d1a279989884` |
| Apple `rf_timeout` | `404a7fa02a7d2c8f589c208c38eebe1c241f6b92491b1254809efbd3274466d0` |

## Physical results

| Installation | Evidence directory | Opening → closed generation | `passed.json` SHA-256 |
|---|---|---|---|
| First | `native-change-07` | 1 → 3 | `ad0df89855dcebf8004ac665381d2ff160f6499907e95b28bbbae23a7677c51e` |
| First | `python-gatt-20` | 3 → 5 | `797966ef83028dab49e902f654f7979c633d043986afb3704a4cc80b4b4df0d9` |
| First | `native-gatt-07` | 5 → 7 | `fb38afa7aa38dd4c2c9d27b30f90fdfb3e18719badab58bf387ed52e03a619b3` |
| Second | `python-cancel-20` | 1 → 3 | `0ea9d05e050df7237b0da281b37b79480592cf01e6529fdf26626b126e7bfbf6` |
| Second | `native-cancel-07` | 3 → 5 | `42f6cedc712c5d3868a7ec00ba013df7b2d6368af754af2769c6041574213765` |

Service addition and removal each produced invalidation, stale session rejection, rediscovery and a successful read on the same connection. The matching frozen simulator supplied the numeric ATT value handle. The board checked the actual handle and CCC. Both GATT owners reported the four ATT rejections and delivered the expected notification and indication to the Apple test. The native notification had controller completion evidence and the indication was confirmed. Both cancellation runs cancelled the queued read and completed the original read with `READ_1`. Native connections observed MTU 185.

Both installation receipts' final device and boot bindings were recomputed from their respective private Python records and matched. The first installation's last GATT snapshot matched the rollback preflight. The second installation's final cancellation snapshot matched the subsequent independent UART and Flash verification. The snapshot digest was `7549e4a553e42740d8edf2e0652a52e4b07e04257d8d655d361467ff8c3906e4`.

## Independent verification

All three commands passed. Use the original Apple executables and independent report pins. These checks do not open a radio.

```sh
pixi run --locked --no-install python -B -m tools.rf.native_change verify .work/dk-parity-16/native-change-07 --pin ad0df89855dcebf8004ac665381d2ff160f6499907e95b28bbbae23a7677c51e --source .work/dk-parity-16/host-a-20 --binary .work/dk-parity-16/native-07/nrfix --manifest .work/dk-parity-16/native-07/manifest.json --central .work/cargo-target/p4-change/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-16/python-gatt-20 797966ef83028dab49e902f654f7979c633d043986afb3704a4cc80b4b4df0d9
pixi run --locked --no-install python -B -m tools.rf.native_compare --native .work/dk-parity-16/native-gatt-07 fb38afa7aa38dd4c2c9d27b30f90fdfb3e18719badab58bf387ed52e03a619b3 --python .work/dk-parity-16/python-gatt-20 797966ef83028dab49e902f654f7979c633d043986afb3704a4cc80b4b4df0d9 --source .work/dk-parity-16/host-a-20 --binary .work/dk-parity-16/native-07/nrfix --manifest .work/dk-parity-16/native-07/manifest.json --central .work/cargo-target/p4-change/debug/deps/rf_gatt-61a6c55041527f02
pixi run --locked --no-install python -B -m tools.rf.native_compare --native .work/dk-parity-16/native-cancel-07 42f6cedc712c5d3868a7ec00ba013df7b2d6368af754af2769c6041574213765 --python .work/dk-parity-16/python-cancel-20 0ea9d05e050df7237b0da281b37b79480592cf01e6529fdf26626b126e7bfbf6 --source .work/dk-parity-16/host-a-20 --binary .work/dk-parity-16/native-07/nrfix --manifest .work/dk-parity-16/native-07/manifest.json --central .work/cargo-target/p4-change/debug/deps/rf_timeout-1ae0da5d80faeb5c
```

This run covers one DK and one Apple host. The [1000-value physical sequences](2026-12-18-apple-native-stream.md) used candidate 15. No mobile, dual-board, forced power-loss or long-run result is claimed for candidate 16. The published artifacts and default fixture are unchanged.
