# 2026-12-19 Native fixture mobile I/O, advertising and reconnect

All six pinned mobile hosts passed a new, continuous series of 96 probes on DK A. The [v5 index](2026-12-19-native-mobile-reconnect.json) covers 16 scenes per host, 4,638 App steps, 192 distinct run and phone session IDs and 97 independently verified SWD boundaries. Each phone session released successfully. The Android permission grants returned to their baselines. The results use the same App files, candidate 17, frozen host 21, Rust CLI and physical boot as the [rejection series](2026-12-19-native-mobile-rejections.md).

## What each layer measured

The [mobile probe](../../../../tools/rf/native_mobile.py) reconstructs the canonical App plan and validates every receipt and handoff. The Rust CLI owns the fixture lock and serial transport. An independent Python reference and full SWD checks bind the original boot and the idle states on both sides of each scene. The [two-window probes](../../../../tools/rf/native_reconnect.py) also retire the first owner and re-inspect its idle state before admitting the second window. Those 18 intermediate checks are UART observations. Complete Flash readbacks bracket the whole scene.

| Host | Opening → closing generation | Background observation | App result after rejected disable |
|---|---|---:|---|
| Tauri iOS | 335 → 368 | 18.29 s | `unverified` |
| Flutter iOS | 368 → 401 | 18.84 s | `unverified` |
| React Native iOS | 401 → 434 | 18.89 s | `unverified` |
| React Native Android | 434 → 467 | 18.86 s | `delivered` |
| Flutter Android | 467 → 500 | 18.99 s | `delivered` |
| Tauri Android | 500 → 533 | 18.98 s | `delivered` |

- `io`, `descriptor-io`, `link-facts` use the App as the GATT client. CLI receipts verify the connection and its closure. App receipts check both writes and readbacks, RSSI, six descriptor reads, subscription changes and refusal of direct CCCD writes. The user description changed from `Events` to `Changed`. Android reported write limits of `20/20` then `244/244`, completed its MTU request, priority and refresh. iOS reported `512/182` throughout and answered those operations with `unsupported`. CLI MTU is a connection sample and can precede negotiation. The App renders the 64-byte readback as its length and first 16 bytes. That rendering leaves the suffix unverified.
- `disconnect` verifies the App's requested end, retired subscription and quiet interval. `background` requires a measured interval of at least 15 seconds, two CLI publications, an intact subscription and two successful pulls including the value observed after resuming. The receipt does not locate the exact time the OS delivered the second callback.
- `scan` requires the matching advertisement during the witnessed interval. `connect-failure` acknowledges withdrawal only after closure and independent confirmation of the original owner's retirement. Both require zero links and zero changes in the disconnect count.
- `cancel-connect` observes two peer-free windows. The phone cancels a standing request while advertising is off, and stays disconnected when it resumes. `auto-connect` observes one peer-free window followed by one connection for the original pending request. `inventory-adopt` observes two separate connections with an App-requested disconnect, inventory and adoption checks and no second App scan.
- `notification`, `indication`, `cancellation`, `write-reject`, `ccc-enable-reject` and `ccc-disable-reject` repeated the six earlier cases. The 18 active rejections and six completed reads remained distinct. All three iOS Apps counted one value after the rejected disable. The three Android Apps counted two.

The 114 fixture windows include 84 links and 30 peer-free windows. Notification records rose from 77 to 119 and disconnects from 152 to 236. The board ended idle with capture disabled. The independent fixture recheck verified all 192,896 image bytes and four unchanged startup settings. No firmware change, reset or DK B access occurred during this series.

## Earlier attempts

The [v3 I/O index](2026-12-19-native-mobile-io.json) covers generations 134 → 266, with 66 probes and 67 SWD boundaries. The [v4 advertising index](2026-12-19-native-mobile-advertising.json) retains that series and adds 12 peer-free windows through generation 278. Their SHA-256 digests are `b71ea8e09ec176267b6319b9f01d9a7d797f3e8efb0169d2aed938917070e377` and `1d3334e275d432759a7541e0edef28dca2c8e9819e118df673cc10239c47c19a`. Both passed separate replay. All three indices use the same command below with the corresponding index path and pin.

Four failures remain sealed separately.

| Attempt | Observation | Manifest SHA-256 |
|---|---|---|
| `flutter-android-background-03` | The adapter omitted the verified App verdict when splitting phases. The dwell check rejected the run. A new session passed after the adapter fix. | `429440269da2b0727c44c054d223fa35aa86b6145517cbfab5c88e9dab60038c` |
| `flutter-ios-notification-current2` | The existing test host blocked installation. | `c1577875cc375cd17226365761a36b3425f87e48b8d5c9f3d8e3bb5bad99ee30` |
| `flutter-ios-notification-release3` | The local launcher omitted the release option. Admission again stopped before DK access. | `0ee8558fa8d934f6070a57a74412c1d5b169c1145980fb5720a837030e4545c0` |
| `tauri-ios-auto-connect-v3` | Generation 325 → 328. Both windows and all 33 App steps succeeded. The final process inventory found a different PID at the same executable path. Phone ownership was released but App cleanup failed. The cause of the replacement is unknown. | `38e281b82a373e390960132bc31d0bbb64a902d22ec89eea1ed80844e7239980` |

After the Tauri failure, the independent check confirmed idle at 328. The authorized pre-install workflow rechecked the installed development host under a fresh lease. New auto-connect and inventory runs passed at 328 → 331 and 331 → 335. The v5 series starts at 335 and includes fresh repetitions of every case. It never counts the failed attempt as a pass.

## Offline replay

Use the retained private files on the evidence machine. The [operator guide](../../../../tests/peripherals/README.md#mobile-probes-with-the-rust-cli) describes live admission. The command below performs no phone or DK I/O.

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile .work/dk-mobile-17 --index docs/testing/reports/2026-12/2026-12-19-native-mobile-reconnect.json --pin 076fb06ffe4c62005f7bc8a5a894712446c7d885c15e21faba9b7c25ddd9ed6a --source .work/dk-parity-17/host-a-21 --image .work/dk-parity-17/build-a-17 --binary .work/dk-ack-lab-18/nrfix --binding .work/dk-ack-lab-18/restored-reference 74e15ebe1c58c9e30b3e721ce55f9fc224f7ced703362505d30ab09b462a7b22
```

The matrix excludes `recovery` and `recovery-ten`, which require fixture-initiated disconnection after each App read. `host_gate_status` remains `pending`. The default fixture dependency and release gates are unchanged.
