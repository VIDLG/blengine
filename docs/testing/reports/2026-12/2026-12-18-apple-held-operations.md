# 2026-12-18 Apple held operations on candidate 16

On macOS arm64, the [PyO3 runner](../../../../tools/rf/pyo3_apple.py) exercised six operations with token cancellation and SDK timeout. The [reviewed index](2026-12-18-apple-held-operations.json) pins 12 successful runs and 13 SWD boundaries from a single boot of DK A. The [operator guide](../../../../tests/peripherals/README.md#cancellation-and-timeout-during-a-held-operation) describes live inputs. The coordinator used its existing pure Python wheel. The native wheel ran only in an isolated CPython 3.13 process.

## Outcomes

Every deferred operation was captured. The worker sent no release. The board reported `hold-expiry`, no callback, unchanged value, ATT `0x0e`, transmission completed and all references released. The Apple Central checked the original command and error, verified state on the same link and GATT database, then disconnected and disposed. The worker saw one restart and checked Idle again after the original lease window and on a fresh lease.

Each time pair below gives SDK milliseconds from observation of `held` to the exception, followed by Apple milliseconds from submission to the ATT error. The configured hold was 2000 ms. The SDK returned `CancelledError` on cancellation and `TimeoutError` on timeout.

| Target | Before / requested / after (hex) | Cancellation SDK / Apple | Timeout SDK / Apple |
|---|---|---|---|
| Read | `524541445f31` / empty / `524541445f31` | 4 / 2043 | 1964 / 2043 |
| Response write | `00` / `530c` / `00` | 4 / 2042 | 1960 / 2018 |
| Notification enable | `0000` / `0100` / `0000` | 5 / 2038 | 1963 / 2020 |
| Notification disable | `0100` / `0000` / `0100` | 39 / 2015 | 1994 / 2017 |
| Indication enable | `0000` / `0200` / `0000` | 39 / 2043 | 1980 / 2039 |
| Indication disable | `0200` / `0000` / `0200` | 3 / 2017 | 1981 / 2045 |

[Apple write and subscription checks](../../../../backends/apple/tests/common/held.rs) read the initial characteristic before and after the write. After a failed enable, a fresh subscription ID successfully enabled the requested mode and then disabled it. After a failed disable, a fresh command disabled the original subscription. The CCC bytes above came from the board's retained operation. The [Apple reader](../../../../backends/apple/tests/rf_timeout.rs) separately checked the frozen read-only value.

The matrix covers generations 3 through 27. The 12 sessions and 24 ticket and status digests were distinct. Every previous final inspection matched the next opening inspection. Each `nrfix dk verify` read back all 196000 bytes. The binding used the independent Python session `python-cancel` at generations 1 through 3. The first generation recorded after the managed reset was also checked against that session's physical identity and boot.

## Admission failures on the previous boot

`held-operations-01` used wheel `bddcc90ac0c6242969fae0b2be39692ff1ad4d324c90f291aeb1b5e508885301`. Eleven runs passed at generations 88 through 110. Two subsequent indication-disable timeout attempts failed at `held-central` after 20.30 and 20.32 seconds. Both retained `failed.json` with SHA-256 `451f1b778143278dbd73abd09df7f84e05cb49b558d0f6d19baad4499f7965df`. Their distinct attempt digests were `f10f1e69d516c1789d0adce0c0db233c7aaba1005e1555c3de7b8d19fee51c2c` and `46c3b120f852cc69e5f2c544aeb287445480a9d3b1a63f1b8f9dca5bd47684e0`. The coordinator had no board error code for those two runs. The idle snapshot and disconnect count stayed unchanged.

A separate CLI attempt received `Busy`. A follow-up with the revised [worker](../../../../tools/rf/pyo3_worker.py) captured `held-admission / Rejected / 6` in 0.46 seconds. The failure remains under `held-operations-02/admission/failed.json` with SHA-256 `69128f06e342307c2eb02efd315362def04f0e076a16a8243e8105958b452215`. The board's 64-handoff limit is consistent with the history. Status 6 alone cannot identify the resource responsible. The authorized nrfix operator performed one verified reset outside the runner, kept the installed image and obtained a new boot reference. These earlier failures are excluded from the successful matrix.

## Final inputs and controls

| Input or `passed.json` under `held-operations-02` | SHA-256 |
|---|---|
| Frozen host 20 | `78c92ee653dbc6666653eb80a4139fdbb9568568370052b567fc66eb2d3a9f0c` |
| Candidate 16 manifest | `565f8217b8be4964822e6b9e18b68d16c6b46f091afccd3671c2913a449b221f` |
| Native wheel | `92a4bedbdb2cbd894b18b9da8878b2e3073bb8d161e77a7bf7220ea4a8488a57` |
| `rf_timeout` | `47883b27f797f18eab45be141dc4e714846c32770fa58b1eedb9ae6fb05e6d65` |
| `rf_gatt` | `9f80fe212288bc02cf74e3d3d28ab039380ef2c71a90faf30bc2ffdb29a3f51e` |
| `python-cancel` | `9541203fd31c1744737c1770dc533b5a07decf7eba6203ee5565c6f45be7dee5` |
| `python-gatt` | `c9e2695065f799ebe9f3ebba2955128eec72e1a194d402b6b0d622277f50e5cf` |
| `release` | `fd6956ec89a86f5795cc8f6cd9356a4d1c1a0aa3ae0be15a6148053039807950` |
| `gatt` | `db764b90e59fc12c760f855ebe2aa30aaef36483e35b28beb746100dafe4e191` |

At generations 27 through 33, `python-gatt`, `release` and `gatt` passed. The PyO3 runs matched their respective Python references at MTU 185. The released read completed with ATT zero. Four deliberate rejections returned ATT `0x0e`, followed by notification and indication checks. Two peer-free checks in nrfix then reached generation 35 Idle, 16 disconnects, one retained record and capture disabled. The final independent readback and four startup settings matched.

## Offline verification

This command replays the pinned manifest and every named run. It reads the original evidence, independent physical binding and immutable artifacts without opening a device. Keep the private binding on the original host.

```sh
pixi run --locked --no-install python -B -m tools.rf.pyo3_apple verify-matrix .work/dk-parity-16/held-operations-02 --index docs/testing/reports/2026-12/2026-12-18-apple-held-operations.json --pin 4924edeb31f448ae532f998430264e0c3d6ce0a562fe4be41efcfafd2c024450 --source .work/dk-parity-16/host-a-20 --image .work/dk-parity-16/pyo3-01/build-a-16 --wheel .work/dk-parity-16/held-operations-02/nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl --read-central .work/cargo-target/p5-held-indications/debug/deps/rf_timeout-1ae0da5d80faeb5c --gatt-central .work/cargo-target/p5-held-indications/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-16/held-operations-02/python-cancel 9541203fd31c1744737c1770dc533b5a07decf7eba6203ee5565c6f45be7dee5
```

The result was `operation+idle-boundaries` for all 12 runs. These findings cover interruption before release on a single macOS setup. They do not establish the outcome of a lost acknowledgement after submission, recovery after power loss or mobile behavior.
