# 2026-12-17 Apple RF batches on DK A

The [managed stream runner](../../../../tests/peripherals/README.md#candidate-stream-batches-on-macos) exercised a single authorized nRF52840 DK with the Rust candidate. Each batch used a new physical lease, Apple connection, subscription and session UUID. The runner launched the Rust `rf_gatt` integration test. No adjacent fixture checkout was imported. DK B was used for offline artifact checks only.

## Inputs

macOS arm64, BLEngine `d231547f`, `nrfix` `bdbd9a4`, both with working tree changes. The desktop tests used the Apple backend directly. The following SHA-256 values identify the inputs used on DK A.

| Input | SHA-256 |
|---|---|
| Frozen host 19, schema 8 | `f02d1039062d6b9662bbc2a07149f9ef103ffe3459d3e5fa52a6012d98639a92` |
| Rust candidate 15 image identity | `1218935f5998d570a3f37ea3273016ba9e1c37530d579e45e7607d69385f73e6` |
| Profile A | `4fffef3a3f2357f94349c62004845c728f7a94d83260b8e2a92d6ca768021adc` |
| `nrfix 0.2.0` wheel | `5d25696b2c14b28db830c372b0156ca20b103e4593d873a13acbfa6d0e4a05b5` |
| `rf_gatt` executable | `d8e990a2053df91b699ad412d875f7869f9465ff57acf30408338641112a5fa2` |
| `rf_timeout` executable | `59d541f6ee786ea4dd61edc3ef601a1ff159052e95f0d95e202124cac550b212` |

## Failure retained on candidate 14

Host 18 on candidate 14 completed the 1000-notification run (`94915eef52f6f98c3865acadbdcbe5cade1c40a30d3f9161f08fcec121ba0e23`). In the immediate indication run, the first ten values matched and the eleventh publication stopped at `[2,5,41]`. The fixture entered quarantine and the normal advertising close proof failed. No success summary was produced. The partial Central record SHA-256 is `7a41b23f28b9b8e4ef5debf4b4c162083eb3213333805c835a432e8fc4a7945a`. The board progress log SHA-256 is `fbf5730a7ea0d9dc631e6bdd08544fe729b75f7e8ca413f3f37198056ec2e8c5`.

`nrfix` verified the exact original publication and recovered the DK once. Its simulator reproduced the failure by holding a previous read response's controller completion. The precise overlapping traffic at the original failure was not captured. Candidate 15 serializes the two sends while still requiring both the controller completion and ATT confirmation for indications. A later collection change writes an observed stage 5 or 6 to `failed-publication.json` before cleanup. Offline tests cover that change. The original failure directory was left untouched.

## Managed RF and replay

Ran `pixi run --locked --no-install python -B -m tools.rf.candidate_stream run` with the inputs above and a fresh output directory per mode. Subscription was followed by publication without an added settling delay. Each 20-byte value carried the batch session UUID and a run-wide counter. The Central checked the connection, GATT session, subscription, characteristic and actual value. After unsubscribe each batch required a store-only update, 300 ms without another value, disconnect, disposal with zero resources, one advertising restart and a verified idle close.

| Mode | Batches × size | Observations | `passed.json` SHA-256 |
|---|---|---|---|
| `indication` | 10 × 100 | 1000 original-request confirmations and matching values | `9ae71b55cce2c5d656ffb89d6bfde74c280843a08ae8972e071dc6fafd56ea04` |
| `notification` | 10 × 100 | 1000 matching values and HCI completions | `96cb20fc62d5fe27332d9fbd21e526cf7517d8e39fdf0a06522f58a2efe0f95f` |
| `read-first` | 1 × 50 | 50 matching pairs, read callback first in 50 | `918ec911d4c539c3409e039132160e84f34f66850c23a7033853db29f4d9ac7e` |
| `publish-first` | 1 × 50 | 50 matching pairs, notification callback first in 50 | `7c06facf07641c279d36a7b4eb2767af8532935585378afccbcfa108a8a36ad1` |

All four summaries passed `candidate_stream verify` in fresh processes. Substituting host 18's manifest failed for each. Independent inspection found 1000 distinct values in each long run with no gaps, duplicates or reordering. The 22 sessions shared the same device and boot. Notification history was continuous through sequence 1100. The maximum recorded PDU-to-controller-completion interval in the long notification run was 85 ms. Application callback order does not establish native packet scheduling. The test includes a per-value control and evidence exchange, so peak throughput remains unmeasured.

## Paired Apple regression

`tools.rf.candidate_apple` used host 19 and the same Apple programs on both installed images. `tools.rf.candidate_compare` verified each pair including application logs, handoffs, device, restart and cleanup evidence. Across both sets of tests there were 26 distinct sessions and two boots on the same device. The reference GATT and cancellation runs preceded the candidate installation.

| Scene | Zephyr `passed.json` SHA-256 | Candidate `passed.json` SHA-256 |
|---|---|---|
| GATT | `0b3cea5d8b791a4285db1cc0f349cb787f7a6eae68dff2ac763f3466391e0641` | `b33f10595a4489e4469afe5e930d6aee5c4d02f97a074def51eca0eeacb60b4e` |
| Queued cancellation | `4685ffe1c0a218d25241fc8d5c963d9e4945c77164c82efad855263e66e296d1` | `358fecb5bd39fbe579289a03420668e380d6e7729d2db73e58b9df2b8584d42b` |

Candidate GATT closed at generation 47 and cancellation at 49. The fixture owner's independent readback verified all 196152 bytes and unchanged startup configuration. Capture was disabled and the physical lease released. Raw binding data and logs remain private.

`pixi run just fmt`, `pixi run just lint`, `pixi run just test::tools-fixture` (1746 tests) and `cargo test -p bleng-backend-apple --lib` (68 passed, 2 ignored) passed. No mobile, bonded-client, dual-DK or long-duration stability gate was run. The production fixture baseline and ABI status are unchanged.
