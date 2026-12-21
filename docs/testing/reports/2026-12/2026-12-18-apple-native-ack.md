# 2026-12-18 Apple reads and writes after an unconfirmed RESOLVE

On macOS arm64 with nRF52840 DK A running nrfix candidate 17, four real Apple operations completed while the SDK reported `Unconfirmed` with cause `Timeout`. Each write changed `00` to `530c` exactly once. Each read returned `READ_1`. The original SDK error remained visible after the independent terminal check.

## What the test measured

The [coordinator](../../../../tools/rf/native_ack.py) started a pinned Rust test executable as the sole DK owner and a separate Apple Central. The test transport received and checked one full five-byte RESOLVE ACK, then withheld it from the SDK. Both the radio transaction and the USB exchange were real. ACK loss was simulated inside the test process. The SDK test wrapped `with_uart` and retained the diagnostic after the endpoint check. Production CLI and PyO3 builds have no injection switch.

Each run required one ARM, one RESOLVE, no CLOSE, and one original ticket. After the peer left, the same lease observed one restart, matching terminal records, completed transmission and zero outstanding references. A second diagnostic attempt failed. The owner saw `NotIdle`, waited 122 seconds without UART polling, then observed the same idle snapshot under the original and a fresh lease. The independent verifier bound the ticket and both SWD readbacks to the physical device and boot of `python-cancel`. All four runs returned `operation+idle-boundaries`. The four ticket and four terminal digests were all distinct.

The [Apple write test](../../../../backends/apple/tests/common/held.rs) checked the old value, the response and the new value on the same link. The [Apple read test](../../../../backends/apple/tests/rf_timeout.rs) also checked cancellation of a queued operation and a subsequent read. The second pair ran after adding live checks for premature Central completion, wrong handoffs and early SDK observations. Older evidence was rechecked offline. Files alone cannot prove the order in which concurrent processes created the markers.

## Same-boot observations

Each row names a local run directory under `.work/dk-parity-17/` and the SHA-256 of its `passed.json`. Private bindings and raw logs stay on the original host.

| Opening → idle generation | Run | Observation | SHA-256 |
|---|---|---|---|
| 71 → 73 | `python-cancel` | Frozen Python reference for device and boot | `3dd455c983e4b0f16250ca6c394a8cf59244662d2fa11eb2bf1407740bd0173b` |
| 73 → 75 | `ack-write-01` | `committed`, read back `530c` | `66c1fd3fbd4ac607abc1d7d8f6be4bb6dbc29a3c45b78bff4a62a6a656d38f8b` |
| 75 → 77 | `ack-read-01` | `read-completed` | `0af4fd335c4bfd672a254e012d3f22773746cecb1e27522b1c24731f0e923106` |
| 77 → 79 | `python-gatt` | Frozen Python reference for GATT | `906a181b6bed9c7906fcd11f3496ac9e7609546d5b881ea4309edafdcec5fc44` |
| 79 → 81 | `wheel-release` | PyO3 queued cancellation and `read-completed` | `edfed4f9e6bce6d644af0662512a2c13ff94eff0e5ef251f525a1fe5dadb5cfb` |
| 81 → 83 | `cli-release` | CLI queued cancellation and `read-completed` | `de1792a09a6ce127c8c1fed243cdaf297ba231981d6ad545ce93890a2ce33f50` |
| 83 → 85 | `wheel-held-write` | No release, `TimeoutError` at 1,957 ms and `hold-expired`, `00` unchanged | `ccb2c9f1e3ec560c1a4ce0df7aac310fbc47f5be7695ce05d5880db8fda2fefa` |
| 85 → 87 | `wheel-gatt` | PyO3 four rejections, notification and indication | `38322599fd5a910d2d435904aafbe0d941c95da185bbe80db87964645aa70464` |
| 87 → 89 | `cli-gatt` | CLI four rejections, notification and indication | `81a9863a95122e55531a858db0ee2f024e786525b7ff818edaf27e3807989df3` |
| 89 → 91 | `ack-write-02` | `committed`, read back `530c` | `09f92590b97848a4156b88b8a39ff8773bae20519b1670ff2dbe07b98f4a471f` |
| 91 → 93 | `ack-read-02` | `read-completed` | `9d4851a957e0fe7ab7191007a6ff0032e527daffb8521aae6b9b97920396d267` |
| 93 → 97 | `python-stream` | Two `read-first` batches of four, eight reads arrived first | `99b47f10ad590aea75572190717d4344ec25d909e1a6a0db830e7d9b44262dda` |
| 97 → 101 | `cli-stream` | Two `publish-first` batches of four, eight notifications arrived first | `de345f1ea5ddc886647819b8db420f14c4ba86d89e73862cb5670a5ca622aeda` |

The [frozen peer](../../../../tests/peripherals/nrf52840/candidate_peer.py) kept the scene UUID for Apple markers and payloads. GAP `15` required the negotiated owner for fixture control. `python-stream` checked the opening prefix on the first advertisement, kept the owner across restart, and bound both batches to the reference boot. The streams used an independent read-only characteristic. Callback order is an observation for these batches only. Candidate 17 did not repeat the [long stream campaign](2026-12-18-apple-native-stream.md) or the [full held-operation matrix](2026-12-18-apple-held-operations.md).

## Pinned inputs

| File or role | SHA-256 |
|---|---|
| `host-a-21/manifest.json` | `82fea048e495983879472fb5f2387069c71ec16d0820c2cb7fe47e6205ef5dfc` |
| `build-a-17/manifest.json` | `5bd18109758231e7f2ca4b9144bd85a396d467e03bee56b5222490ce46318c61` |
| Installed `image.bin`, 192,896 bytes | `12fb8b9ef141dacc51c80792290eff0462c4a481942c5e45a752a9d5a53e6092` |
| `profile.bin` | `560a14c12972fa668561c8b39376a29f5b82e0614ab37c91c8247f39ebdfe553` |
| `ack-host-01` Rust test | `1f33498ebfdf0b0f48262c41089c82855086faa39b2bea9ce2ee55123a72cbde` |
| `nrfix` CLI | `6e2239314bf4aca36cfbffa6a06586eefaf840a5adc771c953ae18077eaecdb5` |
| PyO3 `nrfix-0.2.0-cp312-abi3-macosx_11_0_arm64.whl` | `8ac21a61a4aeddc35f22a9edca3c6663f245b78a18cdb5feb1da8bbf26313ff0` |
| Reviewed Python coordinator wheel | `5d25696b2c14b28db830c372b0156ca20b103e4593d873a13acbfa6d0e4a05b5` |
| Apple `rf_gatt` | `05ab4e5179ee6bace45709c603b7d8bb36736d0b695bf1da7cf570315ce99286` |
| Apple `rf_timeout` | `98065e38ead22b25ea5e422a26c705b2dd2221a28048a29f3b90c67cb87233c0` |
| SWD worker | `85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f` |
| `swd-83.json` before held write | `22307cf06fc7a5b073f72377360ed6d2bd7eafda46ea956bd1a8f85094b1d860` |
| `swd-85.json` after held write | `3496900e9370fc6547c44fde271ac5effc8acf8d848e37db698e4bbd13647f9c` |

## Offline verification of the second pair

From the BLEngine root on the host retaining these files, run the following commands. The [operator guide](../../../../tests/peripherals/README.md#missing-resolve-reply-on-dk-a) describes the separate live workflow.

```sh
pixi run --locked --no-install python -B -m tools.rf.native_ack verify .work/dk-parity-17/ack-write-02 --pin 09f92590b97848a4156b88b8a39ff8773bae20519b1670ff2dbe07b98f4a471f --source .work/dk-parity-17/host-a-21 --image .work/dk-parity-17/build-a-17 --native .work/dk-parity-17/ack-host-01 --central .work/cargo-target/p6-ack-17/debug/deps/rf_gatt-61a6c55041527f02 --binding .work/dk-parity-17/python-cancel 3dd455c983e4b0f16250ca6c394a8cf59244662d2fa11eb2bf1407740bd0173b --swd .work/dk-parity-17/swd-89.json 95961654446790097dde44cf2e88b42da77594f92e3ab11b63f430c49b126636 .work/dk-parity-17/swd-91.json 8505a3c130158922823a0053adf5fb84cd7e48fba5dc0a3d3fc25be3c95985df 85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f
pixi run --locked --no-install python -B -m tools.rf.native_ack verify .work/dk-parity-17/ack-read-02 --pin 9d4851a957e0fe7ab7191007a6ff0032e527daffb8521aae6b9b97920396d267 --source .work/dk-parity-17/host-a-21 --image .work/dk-parity-17/build-a-17 --native .work/dk-parity-17/ack-host-01 --central .work/cargo-target/p6-ack-17/debug/deps/rf_timeout-1ae0da5d80faeb5c --binding .work/dk-parity-17/python-cancel 3dd455c983e4b0f16250ca6c394a8cf59244662d2fa11eb2bf1407740bd0173b --swd .work/dk-parity-17/swd-91.json 8505a3c130158922823a0053adf5fb84cd7e48fba5dc0a3d3fc25be3c95985df .work/dk-parity-17/swd-93.json 25b8b655f6f28c3d29b8f1f546ac3111d158d88a84da3b6cf4043c690a376560 85592187974bb4e798231e06ac8a850965a9ca93eab2e1bdde8c4c326c572d7f
```

The first pair used `swd-73.json` (`1022f01d6c13f044f54b1fd52ccbfe41a1f56a5d44f77cffa9960fc7427505a7`), `swd-75.json` (`f469970c2192b7ca60be3b3a3f35069c76ee4fd73098f25d2922800ee5884ef3`) and `swd-77.json` (`8fa566d626f6cc9bb6652cea49ce03efcfccf4913507efc3572a1f42a0ecd9e2`).

Physical UART loss, persistent disconnection, power failure, on-device PyO3 resolution diagnostics, DK B and mobile platforms remain untested in this run. The default fixture dependency and release gates are unchanged.
