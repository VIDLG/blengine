# 2026-12-18 Apple stream runs with the native nrfix host

The [native coordinator](../../../../tools/rf/native_stream.py) ran five sequences on DK A with the installed Rust candidate 15 and the same boot as the [GATT comparison](2026-12-18-apple-native-gatt.md). The [shared scene](../../../../tools/rf/candidate_stream.py) drove the same [Apple Central](../../../../backends/apple/tests/common/stream.rs) as the [Python stream runs](2026-12-17-apple-candidate-stream.md). A fresh native process owned each batch's lease, profile validation, UART, publication receipts and passive close. No flash, reset or DK B operation took place.

## Evidence and results

Each directory below lives under the private `.work/dk-parity-15/` root. The first row is an additional two-batch preflight. All five pinned reports passed independent verification with `binding_verified=true`.

| Directory | Batches × values | Opening → closed generation | `passed.json` SHA-256 |
|---|---|---|---|
| `native-stream-04-probe` | 2 × 3 | 71 → 75 | `b8dc28feedf3707a7857e2f484e72196a7892969fe142fe17f153528325b7f58` |
| `native-stream-04-read-first` | 1 × 50 | 75 → 77 | `ede5632a73efb1ba4671522982dfbfb2a198aa45724fee520cbdafedff70e946` |
| `native-stream-04-publish-first` | 1 × 50 | 77 → 79 | `dafa679b1d82ab061f237f4598edd089d5369753b1d63d3a4327a6a7dbc5cc2f` |
| `native-stream-04-notification` | 10 × 100 | 79 → 99 | `d6a8c2535d184ed118a165e389a770dfe717f723d1ca4c76c0d7f211a6e76bd4` |
| `native-stream-04-indication` | 10 × 100 | 99 → 119 | `0f8c356a6de6bf9eed9096143283295f3627d67cef72cf45d18acc3ce41f6e8f` |

- The Central received all 1000 notifications and 1000 indications in order. Notification observations 1210–2209 carried controller completion evidence. Each indication reached the confirmed stage. Each payload contained a session UUID and a run-wide counter.
- In `read-first`, all 50 reads arrived first. In `publish-first`, all 50 notifications arrived first. The extra six preflight reads also followed notifications. The `submitted` event was issued after the board acknowledged the publication request and before the native host queried completion. The application independently recorded both callbacks. These samples do not guarantee a particular future callback order.
- All 24 sessions observed MTU 185. Each unsubscribed, verified one store-only update and 300 ms of quiet, disconnected, witnessed one advertising restart and closed. Across the five sequences the 2130 publication status digests were distinct, including 24 store-only updates. Each opening snapshot matched the previous close. The initial and final notification counts were 1103 and 2209. The disconnect counter rose from 33 to 57.
- The nrfix follow-up readback checked the complete 196152-byte installed BIN. The final idle UART snapshot `a282a4d21130522686a121ec93870aa7f20bd25da4872448d7dcf6987f2063ab` matched before and after the read-only SWD check. The independent `readback.json` SHA-256 was `c457f4fb02f4cae830906405f04cdddc16ab2f3d6c0147c421180bdb290a4491`.

## Inputs and replay

| Artifact | SHA-256 |
|---|---|
| Native `nrfix` 0.2.0, `native-04` | `dc9d604fd81b0669675d582c003d2b732ece1b0f628622e2a8e32b6a0f68354d` |
| Schema 8 host 19 manifest | `f02d1039062d6b9662bbc2a07149f9ef103ffe3459d3e5fa52a6012d98639a92` |
| Candidate 15 A manifest | `a7f08ec1c5fe035d03c64471965f2393b7720d8507ddf8fb605bcaf325ab167b` |
| Frozen `profile.bin` | `560a14c12972fa668561c8b39376a29f5b82e0614ab37c91c8247f39ebdfe553` |
| Python coordinator wheel | `5d25696b2c14b28db830c372b0156ca20b103e4593d873a13acbfa6d0e4a05b5` |
| Apple `rf_gatt` | `d8e990a2053df91b699ad412d875f7869f9465ff57acf30408338641112a5fa2` |

Use the [native batch guide](../../../../tests/peripherals/README.md#stream-batches-with-a-native-owner) for live runs with a fresh idle snapshot and new evidence directories. The command below verifies the notification sequence offline. For each other sequence, substitute the matching directory and pin from the table. The same private Python candidate receipt provides the independent physical device and boot binding for all five sequences.

```sh
pixi run --locked --no-install python -B -m tools.rf.native_stream verify .work/dk-parity-15/native-stream-04-notification --pin d6a8c2535d184ed118a165e389a770dfe717f723d1ca4c76c0d7f211a6e76bd4 --source .work/dk-parity-15/host-a-19 --binary .work/dk-parity-15/native-04/nrfix --manifest .work/dk-parity-15/native-04/manifest.json --central .work/cargo-target/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-15/p4-python-cancellation-02 499b179a5398b0e87f9f635ea436bce310f883f980ddbe883a070ebb23e0daa9
```

The native evidence scope is `nrfix-native-apple-stream-v1`. The checker verifies each sequence independently. An additional audit compared the snapshots and status digests across the five sequences. The results cover this single macOS test host, board and installed firmware. Profile generation and orchestration still use Python. The release gates and default fixture remain unchanged.
