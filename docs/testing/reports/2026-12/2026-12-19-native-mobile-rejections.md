# 2026-12-19 Native fixture rejection and recovery on six mobile hosts

All six mobile hosts completed six probes with the same DK A, candidate 17, CLI and App binaries as the [first matrix](2026-12-18-native-mobile.md). The [v2 index](2026-12-19-native-mobile-rejections.json) covers a new continuous series from generation 52 through 124. It includes 36 connections, 1,812 App steps, 72 distinct run and phone session IDs, and 37 idle boundaries. Each boundary has an independent full SWD readback. All 36 successful sessions released the managed App and phone lease. Android Bluetooth permission grants returned to baseline.

## Observations

Each host ran `notification`, `indication`, `cancellation`, `write-reject`, `ccc-enable-reject` and `ccc-disable-reject` once. All six hosts agreed on four facts for the three rejection scenarios.

| Scenario | Before | Request | After rejection | Recovery observed by the App |
|---|---|---|---|---|
| Write with response | `00` | `37` | `00` | The initial and post-rejection reads agreed. A separate write succeeded and the App read back `37`. |
| Enable notifications | `0000` | `0100` | `0000` | A new enable succeeded, the expected notification arrived and the App disabled the subscription. |
| Disable notifications | `0100` | `0000` | `0100` | The App first reported an unverified subscription. After probing for a second notification it completed a separate disable. |

All 18 rejected transactions reported `rejected` and ATT `0x0e`. The original six held reads reported `read-completed` after cancellation of the queued read. The CLI recorded 24 notifications and six indications. The 24 ticket digests and 54 status digests were all distinct.

The second notification after rejected disable was transmitted in every case. The [App trace](../../../../tools/rf/driver.py) and the [native probe verifier](../../../../tools/rf/native_mobile.py) establish which Apps actually observed it. The accepted branch depends on the receipt, the delivery count and the final disable ledger.

| Host | DK generations | MTU | App after rejected disable | Notification count |
|---|---|---:|---|---:|
| Flutter iOS | 52 → 64 | 185 | `unverified` | 1 |
| React Native iOS | 64 → 76 | 185 | `unverified` | 1 |
| Tauri iOS | 76 → 88 | 185 | `unverified` | 1 |
| Flutter Android | 88 → 100 | 23 | `delivered` | 2 |
| React Native Android | 100 → 112 | 23 | `delivered` | 2 |
| Tauri Android | 112 → 124 | 23 | `delivered` | 2 |

The iPhone Apps did not observe the second value within the probe window. The experiment cannot establish the cause or a general rule for either OS. The 18 original baseline receipts remain independently verifiable with their original index.

## Execution and failure handling

The App plans, bytes, CCC states and expected operations come from the same scene and Profile derivation used by the managed runner. The CLI arms a deferred rejection. After the App reports the pending operation and the CLI supplies its captured ticket, the host checks authority and releases that exact ticket. For rejected disable the first notification advances the database epoch before the CCC operation. The verifier checks both publications in order, the intervening terminal, transmission history, final counters and the original device binding. A new activation cannot replace a failed attempt.

Three failed attempts and a separate successful write preceded or interrupted admission to this series. The private evidence roots remain under `.work/dk-mobile-17/`.

| Directory | Observation | Manifest SHA-256 |
|---|---|---|
| `flutter-ios-write-reject-01` | A pre-existing test host blocked installation. No fixture session opened. | `9663c3657374d3101acc45a1f3c436a5d0df581bf83f3bd68a15206639afb328` |
| `flutter-ios-write-reject-current` | The separately verified write advanced generation 49 to 51. | `5d88369f4e26b8e82d59da1e446263c6cd6aeed829bd11fb9912a65329ea3cf4` |
| `flutter-ios-ccc-enable-reject-01` | An iOS identity challenge failed during the scene. App finalization failed and the phone lease was released. The operation outcome remains unknown. | `964e9b9e12b683300eb51abd3e60e8cdcf5f7af69784d154e2b714329dbf4276` |
| `tauri-ios-ccc-enable-reject-02` | Admission found another process for the test host. The earlier termination had passed and the new process had a different PID. DK generation 84 stayed unchanged. | `ee1ff033d4e57df7de25eedbba7014ba9cd537978bb0bfc7b050bf075e4562f2` |

The failed Flutter attempt recorded five successful identity checks followed by an unanswered challenge with 135 inspection copies and no final process sweep. It produced no usable App or native terminal receipt. The cause of the unanswered challenge is unknown. The original request was never replayed. After the original fixture lease interval a read-only inspection and SWD readback confirmed generation 52 idle. The complete v2 matrix starts there. Authorized pre-install releases were restricted to the identified test hosts under fresh phone leases.

The [iOS owner](../../../../tools/platform/ios/candidate.py) now uses the existing pinned process tier during time-limited ATT handoffs. It requires a full binding first and rechecks the lease, installation and launch receipts and the running process. Full native challenges still guard scene entry and exit. Identity loss stops progress. The shorter checks avoid waiting for an in-container challenge while the App and DK are waiting for each other.

## Independent replay

The [operator guide](../../../../tests/peripherals/README.md#mobile-probes-with-the-rust-cli) explains single-probe admission. The following command uses the local frozen files, original same-boot reference and independent CLI. Keep raw App receipts, device and boot identities on the evidence host.

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile .work/dk-mobile-17 --index docs/testing/reports/2026-12/2026-12-19-native-mobile-rejections.json --pin d2f27eab12365ff832ea1d1d4dbce534809f3ae1cddeffb8051e6cc77a0c89d3 --source .work/dk-parity-17/host-a-21 --image .work/dk-parity-17/build-a-17 --binary .work/dk-ack-lab-18/nrfix --binding .work/dk-ack-lab-18/restored-reference 74e15ebe1c58c9e30b3e721ce55f9fc224f7ced703362505d30ab09b462a7b22
```

The final independent fixture check verified 192,896 bytes, unchanged startup settings and generation 124 idle. No firmware installation, reset, DK B access, pairing or radio toggle took place. These are standalone probes on two phones with six pinned test Apps. `host_gate_status` stays `pending`. The remaining catalog scenes, concurrent use of two physical DKs and the full reference comparison remain open.
