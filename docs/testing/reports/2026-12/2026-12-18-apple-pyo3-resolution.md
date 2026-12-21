# 2026-12-18 PyO3 resolution after the DK omitted a UART reply

The public PyO3 API preserved the original RESOLVE error and recovered the actual read or write outcome on nRF52840 DK A. The experiment also exposed an SDK deadline error. The old SDK waited for the remainder of the 5,000 ms hold while the controller advertised a 2,000 ms decision budget. With the fix, Python observed the error 2,020 ms after starting the release for write and 2,018 ms for read. These are single observations for each build and operation.

## Method

The [earlier Rust test](2026-12-18-apple-native-ack.md) withheld a reply already received by its host transport. Here the separately pinned lab firmware omitted the five-byte success ACK before UART transmission. The board still processed the decision and the Apple Central used the real radio link. Both wheels used the public `DeviceLease.gatt` and `DeviceLease.verify_resolution` methods without a host injection switch. No physical cable fault or persistent serial outage was introduced.

The [isolated worker](../../../../tools/rf/pyo3_worker.py) checked `BusyError` on premature lease closure, submitted one release for the captured ticket and required `UnconfirmedError.operation == "RESOLVE"`. Its `cause` and `__cause__` named the same `TimeoutError` object. The [coordinator](../../../../tools/rf/pyo3_held.py) required the matching Central handoff before release. Apple observed `00` before the write and `530c` afterward on the same link. The read scene checked `READ_1`, queued cancellation and the next read. These runs have no independent UART packet capture.

After Central disposal, the original lease returned a matching resolution with completed transmission, zero references and one restart. Reusing the diagnostic raised `FaultError`. A separate inspection reported `NotIdle`. After 122 seconds without UART polling, inspection and reacquisition agreed. For each operation the [verifier](../../../../tools/rf/pyo3_apple.py) checked the ticket and two full SWD readbacks against a separate Python GATT session from that boot. All four verifications reported `operation+idle-boundaries`. The four ticket digests and four status digests were distinct.

## Timing and evidence

The lab image was installed once and reset once between the wheel builds. Each boot used generations 1 → 3 for a frozen Python GATT reference, 3 → 5 for write and 5 → 7 for read. The Python reference rejected four operations and left both commit omissions available. The two boots had distinct bindings. `elapsed_ms` starts at delivery of the held ticket. Version 2 also records `release_elapsed_ms` from just before the Python channel sends `release`. Both clocks end on receiving the GATT exception and include host scheduling. A v1 record can only document the original behavior.

| Local run | From held (ms) | From release (ms) | Terminal | `passed.json` SHA-256 |
|---|---:|---:|---|---|
| `wheel-write-01` | 4985 | unmeasured | `committed` | `5bb1cfefdb02f8397fb2e0234c2a9c999529a61f870098794a45c1344c521bc1` |
| `wheel-read-01` | 4955 | unmeasured | `read-completed` | `a6c3e0b2132aa0665b0f1a2c11a6be671f221ba7eaf5e18cacc40fc65c3b1aac` |
| `wheel-write-02` | 2081 | 2020 | `committed` | `84d553ea918ccd18f244833eccc33aef7680e8f8e545f95310c5d5433a0a02ee` |
| `wheel-read-02` | 2080 | 2018 | `read-completed` | `c37f451cabe23a3c1a57c2d1bfae68a85063ff299764de99cd18bf613a09f048` |

The v2 timing gate accepts 1,800–3,500 ms to accommodate scheduling and endpoint checks. Rust tests check the actual transport budget separately. A successful terminal observation never changes the original call's failure into success.

## Pinned lab inputs

| Input | SHA-256 |
|---|---|
| `host-a-lab/manifest.json` | `58bce77c89f15849efa2799bba724d778a66ee19fca360f66f5db87878bf797b` |
| `build-a-lab/manifest.json` | `4189279faede794441653c7c2de41058917bbc1a34df0048025b785c27d3e8b7` |
| Lab BIN, 193,136 bytes | `6e969dc8a2a5186eb763f06b7a36aa601f8dcf8d5e7db572768798928233fcbc` |
| Baseline wheel | `8ac21a61a4aeddc35f22a9edca3c6663f245b78a18cdb5feb1da8bbf26313ff0` |
| Corrected wheel | `ca8931813d23f55819e03d5d1d27b4e9927e0bc84cd73aaaff78274a1e05760e` |
| Apple `rf_gatt` | `05ab4e5179ee6bace45709c603b7d8bb36736d0b695bf1da7cf570315ce99286` |
| Apple `rf_timeout` | `98065e38ead22b25ea5e422a26c705b2dd2221a28048a29f3b90c67cb87233c0` |
| `python-gatt` reference | `d67a658398d27cf646cf4a0a59b839b616391900e52b62737725f8947ac58b9c` |
| `python-gatt-02` reference | `e242e597908432c64646eeaec1f5e72bcc8274f09e0efe587abd63f32ae21e5e` |
| `swd-3.json` | `62285e8445352ad36cebbb7391d21b7573b6533b56459b04f0b144a380dd3b26` |
| `swd-5.json` | `dfae7e43f15b4730e5a40260cdd1801b20654894640f0ba903831bd2992fffed` |
| `swd-7.json` | `ef1c482a69287e09aaf39fdf6febcdde41357e616d8a4a1ef8763b0c3f49aede` |

## Offline verification

Use the retained local files on the original machine. Keep all private bindings local. The [operator guide](../../../../tests/peripherals/README.md#pyo3-resolution-after-a-silent-uart-reply) covers the live workflow.

```sh
pixi run --locked --no-install python -B -m tools.rf.pyo3_apple verify .work/dk-ack-lab-18/wheel-write-02 --pin 84d553ea918ccd18f244833eccc33aef7680e8f8e545f95310c5d5433a0a02ee --source .work/dk-ack-lab-18/host-a-lab --image .work/dk-ack-lab-18/build-a-lab --wheel .work/dk-ack-lab-18/nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl --central .work/cargo-target/p6-ack-17/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-ack-lab-18/python-gatt-02 e242e597908432c64646eeaec1f5e72bcc8274f09e0efe587abd63f32ae21e5e --swd .work/dk-ack-lab-18/fresh-swd-3.json 73230c948938087cc87e6c580ba5db07f74b40eca380cadc2bf21c7d024fe353 .work/dk-ack-lab-18/fresh-swd-5.json 7f2a57c669bc4b31febc4ffc2422ecb5fef374e038b143648bc0ea1a9b7f7d38 85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f
pixi run --locked --no-install python -B -m tools.rf.pyo3_apple verify .work/dk-ack-lab-18/wheel-read-02 --pin c37f451cabe23a3c1a57c2d1bfae68a85063ff299764de99cd18bf613a09f048 --source .work/dk-ack-lab-18/host-a-lab --image .work/dk-ack-lab-18/build-a-lab --wheel .work/dk-ack-lab-18/nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl --central .work/cargo-target/p6-ack-17/debug/deps/rf_timeout-1ae0da5d80faeb5c --binding .work/dk-ack-lab-18/python-gatt-02 e242e597908432c64646eeaec1f5e72bcc8274f09e0efe587abd63f32ae21e5e --swd .work/dk-ack-lab-18/fresh-swd-5.json 7f2a57c669bc4b31febc4ffc2422ecb5fef374e038b143648bc0ea1a9b7f7d38 .work/dk-ack-lab-18/fresh-swd-7.json fefad9eb659c9e7422ab7e186c26a49b181aa3000cc6b2c4bfbe231e1f99d72d 85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f
```

## Restored candidate 17

After restoring the original 192,896-byte image, the corrected wheel and CLI (`7148d932e2291c092b60ab342c0b09987f7d004c2207303c2560194ef2f0a4b6`) each completed queued cancellation and a subsequent read. The normal GATT runs each produced four `rejected` terminals, one notification and one indication. Their independent comparisons used fresh Python references on the restored boot. The default reviewed fixture wheel remains unchanged.

| Local run | `passed.json` SHA-256 |
|---|---|
| `restored-reference` | `74e15ebe1c58c9e30b3e721ce55f9fc224f7ced703362505d30ab09b462a7b22` |
| `restored-wheel-release` | `e1e2be6e5e5cd3c37c2752316a0ccf803dd71ce8db543350d9a28916afcce041` |
| `restored-cli-release` | `d05784bf67b5d63ea5a74c6fa8ff31e9c5fcceb179fb9f1eec0cbf9e69808dc9` |
| `restored-python-gatt` | `666891780842a4982bd7a95913a9f98bf7c2af855cdee6f6caf877067aab30e6` |
| `restored-wheel-gatt` | `42701499be3d6dfaf8bfdcb38ae5af3f8d0e5b7068e1cf254b8fb1e286727f4c` |
| `restored-cli-gatt` | `3ca6d8cecf2c5fd7550d15c8aa72d5bdf537e9766a1b7fdda32adcb027f933f3` |
