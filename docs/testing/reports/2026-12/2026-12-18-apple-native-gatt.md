# 2026-12-18 Apple GATT comparison with the native nrfix host

Both `gatt` and `cancellation` passed on macOS Apple Silicon with DK A running the preserved Rust candidate 15. Each pair used one physical boot, the same Apple executable, Profile and coordinator wheel, and separate scene sessions. `native-03` owned the physical lease and UART during the native runs. The Python reference used frozen host 19. The [Apple coordinator](../../../../tools/rf/native_apple.py) used the same handoffs and Rust Central tests as [candidate_apple](../../../../tools/rf/candidate_apple.py). No image switch, reset or DK B operation took place.

## Reviewed inputs

The BLEngine checkout was based on `d231547fba80eaa948d9b55205472aa5553a8749` with local changes. The comparison consumed independent copies in the private `.work/dk-parity-15` directory. SHA-256 pins identify the actual artifacts.

| Input | SHA-256 |
|---|---|
| Native `nrfix` 0.2.0, `native-03` | `0c856adfea1ce7c2dfcb3611d958d417c2ff6a4da064a30163901db62dab92bf` |
| Frozen host 19, schema 8 | `f02d1039062d6b9662bbc2a07149f9ef103ffe3459d3e5fa52a6012d98639a92` |
| DK A manifest | `a7f08ec1c5fe035d03c64471965f2393b7720d8507ddf8fb605bcaf325ab167b` |
| DK image identity | `1218935f5998d570a3f37ea3273016ba9e1c37530d579e45e7607d69385f73e6` |
| A Profile | `4fffef3a3f2357f94349c62004845c728f7a94d83260b8e2a92d6ca768021adc` |
| Python SDK 0.2.0 | `5d25696b2c14b28db830c372b0156ca20b103e4593d873a13acbfa6d0e4a05b5` |
| Apple `rf_gatt` | `d8e990a2053df91b699ad412d875f7869f9465ff57acf30408338641112a5fa2` |
| Apple `rf_timeout` | `59d541f6ee786ea4dd61edc3ef601a1ff159052e95f0d95e202124cac550b212` |

## Evidence

| Scene directory | Opening → closed generation | `passed.json` SHA-256 |
|---|---|---|
| `p4-python-gatt-01` | 59 → 61 | `6028a3e8de740e2351ceba8c1714e8883171618b7be6f8f00208210323682159` |
| `p4-python-cancellation-02` | 65 → 67 | `499b179a5398b0e87f9f635ea436bce310f883f980ddbe883a070ebb23e0daa9` |
| `native-gatt-03` | 67 → 69 | `34e2c9d8a02c2d99c70e7df3b08ab3e0673218ff1476f7487c818917c846d3b1` |
| `native-cancellation-03` | 69 → 71 | `e9cd02e03cc89e151eb64d790c2bdf92b05e33e1f4e3e5ea6d56fb2e53a52445` |

The native GATT run reported four distinct ATT `0x0e` rejections. Write, read, enable CCC and disable CCC retained `5a`, `524541445f31`, `0000` and `0100` respectively. The native database advanced from 67 to 68 on notification and to 69 on confirmed indication. The Central received `ef` on both subscriptions. Notification observation 1103 matched PDU 1103. The board recorded HCI completion 53 ms after the PDU. This interval measures the board trace only.

In the cancellation scene the first read was held while the Central cancelled the queued second read. The coordinator returned the held ticket digest after the `cancelled` handoff. The original read completed with ATT code 0 and `READ_1`. A subsequent read succeeded. Both native scenes observed MTU 185, one advertising restart, passive shutdown and an idle final snapshot. The final UART snapshot digest was `b737886bd27195f4081e4ec1c6aecf023a2b25028011baff9b5efe68875aab4e`. The independent nrfix `readback.json` digest was `3ea01f42ffafcc3a58c6dffad484ec2c6847a03eadd735a85214e219e0674c84`.

## Reproduction and offline checks

The [peripheral guide](../../../../tests/peripherals/README.md#compare-native-and-python-hosts-on-one-dk-boot) covers live operation. Use the same installed candidate, fresh output directories and the reviewed pins above. The fault receipt slots are retained for 60 seconds. Keep both private session directories, the frozen bundle, native program, DK manifest and original Central executables for offline verification.

```sh
pixi run --locked --no-install python -B -m tools.rf.native_compare --native .work/dk-parity-15/native-gatt-03 34e2c9d8a02c2d99c70e7df3b08ab3e0673218ff1476f7487c818917c846d3b1 --python .work/dk-parity-15/p4-python-gatt-01 6028a3e8de740e2351ceba8c1714e8883171618b7be6f8f00208210323682159 --source .work/dk-parity-15/host-a-19 --binary .work/dk-parity-15/native-03/nrfix --manifest .work/dk-parity-15/native-03/manifest.json --central .work/cargo-target/debug/deps/rf_gatt-61a6c55041527f02
pixi run --locked --no-install python -B -m tools.rf.native_compare --native .work/dk-parity-15/native-cancellation-03 e9cd02e03cc89e151eb64d790c2bdf92b05e33e1f4e3e5ea6d56fb2e53a52445 --python .work/dk-parity-15/p4-python-cancellation-02 499b179a5398b0e87f9f635ea436bce310f883f980ddbe883a070ebb23e0daa9 --source .work/dk-parity-15/host-a-19 --binary .work/dk-parity-15/native-03/nrfix --manifest .work/dk-parity-15/native-03/manifest.json --central .work/cargo-target/debug/deps/rf_timeout-1ae0da5d80faeb5c
```

Both commands passed. The [checker](../../../../tools/rf/native_compare.py) uses the Python binding to recompute the native connection digest for the opening generation. It verifies the artifact chain, Profile values, Apple log, scene markers, operation facts, publication stages and close records. It depends on independently retained report pins. It cannot reconstruct RF traffic, establish chronological order from marker files alone or authenticate a new report from untrusted inputs.

Earlier `native-01` and `native-02` runs lack the v2 connection binding. Keep their original evidence separate. The [candidate stream runs](2026-12-17-apple-candidate-stream.md) used the Python host. This comparison covers two macOS scenarios with one board. It leaves the default fixture, mobile lanes, ABI status and release gates unchanged.
