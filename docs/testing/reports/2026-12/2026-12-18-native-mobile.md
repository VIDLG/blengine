# 2026-12-18 Mobile subscriptions and queued cancellation with the nrfix CLI

React Native, Flutter and Tauri each passed three probes on iOS and Android with one nRF52840 DK A. The [pinned matrix](2026-12-18-native-mobile.json) covers 18 real connections, 822 App steps and 19 independently checked idle boundaries from generation 13 through 49. All successful sessions released the App and phone lease. Android restored its original Bluetooth permission grants. `host_gate_status` remains `pending`.

## Scope and implementation

The [native probe](../../../../tools/rf/native_mobile.py) uses the ordinary merged mobile plans and App observation checks. The separately installed Rust CLI owns the physical fixture lease, endpoint checks, UART and operation lifetime. The Python coordinator uses the reviewed SDK for the frozen Profile and physical identity checks. Each run takes the opening snapshot from the preceding readback. The [offline verifier](../../../../tools/rf/verify_native_mobile.py) binds each operation and both SWD boundaries to the same Python reference boot, reconstructs the App plan, checks the raw step echoes and independently verifies phone release.

| Probe | Real observations |
|---|---|
| `notification` | Six subscriptions, six Profile values received, matching native transmission receipts and a one-record increase for each connection. |
| `indication` | Six confirmed publications and matching values in indication mode. No new notification record. |
| `cancellation` | Six held reads of `read-write`. A queued read was cancelled while the original stayed active. The original ticket completed once and the following read returned the same bytes. |

Each host covered each probe once. All nine Android connection receipts reported MTU 23. All nine iOS receipts reported 185. The 36 App run and phone session IDs were distinct. The six ticket and 18 status digests were distinct. The DK recorded 18 additional disconnects and ended idle with observation disabled. The run involved no firmware delivery, reset, radio toggle or DK B access.

## App inputs and failed attempts

Android used the frozen APKs from the [earlier mobile regression](2026-12-13-core-lifecycle-mobile-rf.md) with fresh managed installation and current permission checks. iOS used local signed device builds with the current native identity handshake. The hashes identify the measured binaries. No fresh build of the six Apps was performed for this probe.

| Host | iOS tree SHA-256 | Android APK SHA-256 |
|---|---|---|
| React Native | `2a3d9945c499e9a0c923acc3e1c82dc319bacba0940a19d78d8e539356dd84d8` | `4d8e7f65e8ae18ee2cf61873be658345adaa73c2ec2cadc485ac61fdc5f901b0` |
| Flutter | `41c447c343b17af859e1e98a79e9bcbd91d9a6bea79e31a6d0a55eee1c553a31` | `4e563e4a5f23917535683efb5c8b4184082d321eca198cdff9a1b1783be10024` |
| Tauri | `1d2d6a940b589b091fb1f1858b4ae6d0229fb068f9586dfffc918f508132c3a2` | `59c401d6cb1d1218b1a47f74f0062897a44f9a487d7374edc2163142faead5ac` |

Five failed iOS attempts remain separate from the passing matrix. All stopped before the fixture was opened. Initial admission refused running Apps. The authorized release path checked the installed directory under a fresh phone lease and refused ambiguous processes. After release, the archived Flutter App launched but failed native identity verification. Its candidate finalization also failed. The phone lease was released. The next admission refused the still-running App. A fresh managed attempt released the identified test host and used the current development build. The original failure remains recorded.

| Failed directory | Manifest SHA-256 |
|---|---|
| `flutter-ios-notification-01` | `e8d0fd82881e8e8471cb25b31cd0e886081880742c0081df64c50602428ad9b1` |
| `rn-ios-notification-01` | `04b9068377e69fb4d9e419c4616d393a97194bceec62733452a03f132692e2bf` |
| `tauri-ios-notification-01` | `c1989953fabe372d19a6bf80362856b59646f01959133bf85d3b482683fe6f2c` |
| `flutter-ios-notification-release` | `de8f01b9b11b949d088c1c5a4ac168df26a5932714a512ce7240c68a3f0d03cc` |
| `flutter-ios-notification-release2` | `d7986126bac9b0dd7dba594bb80354b641c62d8f20c9187974b66c38e2a1da0f` |

## Reproduction and limits

The [operator guide](../../../../tests/peripherals/README.md#mobile-probes-with-the-rust-cli) covers single runs. Keep phone logs, bindings and raw receipts private. On the original host, the following command verifies the 18 runs and the shared intermediate boundaries without opening a phone or serial port.

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile .work/dk-mobile-17 --index docs/testing/reports/2026-12/2026-12-18-native-mobile.json --pin a67426571602af8ee9ed1b1c5744a0b6569f903e0722e390502e74da9086f06b --source .work/dk-parity-17/host-a-21 --image .work/dk-parity-17/build-a-17 --binary .work/dk-ack-lab-18/nrfix --binding .work/dk-ack-lab-18/restored-reference 74e15ebe1c58c9e30b3e721ce55f9fc224f7ced703362505d30ab09b462a7b22
```

The firmware is [candidate 17](2026-12-18-apple-native-ack.md), manifest `5bd18109758231e7f2ca4b9144bd85a396d467e03bee56b5222490ce46318c61`. The CLI is the [corrected release build](2026-12-18-apple-pyo3-resolution.md) `7148d932e2291c092b60ab342c0b09987f7d004c2207303c2560194ef2f0a4b6`. The final independent fixture check verified all 192,896 bytes and four unchanged startup settings. Full mobile scene coverage, dual-board concurrency, sustained transport loss and default fixture migration remain open.
