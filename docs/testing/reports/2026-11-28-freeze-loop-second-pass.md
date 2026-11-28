# Freeze closed loop, second pass: consumer port done, 17/18 steps green, iOS blocked on the device (2026-11-28)

Candidate evidence for the ABI freeze gate
(`docs/research/cross-cutting/abi-freeze-closed-loop-runbook.md`). This continues
[`2026-11-28-freeze-loop-first-pass.md`](2026-11-28-freeze-loop-first-pass.md), which stopped at the
stale Apple BLeng consumer.

**Verdict: incomplete, not a freeze.** 17 of the 18 steps passed on one candidate. The iOS managed
sequence never admitted a scene: XCTest could not enable automation mode on the phone, which is the
device-side condition this project has already documented and which only a phone reboot (plus an
operator unlock) clears.

## The consumer port (the only code change)

`tests/consumers/apple/bleng/macos/Sources/BlengArtifactConsumer/TypedOperations.swift` now drives
the reviewed scan view instead of the removed typed scan session:

| Old | New |
|---|---|
| `supervisor.beginScan(context:options:)` | `beginScanView(context:options:)` → `.scan` / `.failure` |
| `scan.waitUntilStarted(timeoutMs:)` | `scan.startResult(timeoutMs:)` → `ForeignOperationCommandResult` |
| `scan.cancelStart()` | `scan.cancelStartResult()` |
| `scan.nextEvent(timeoutMs:)` | `scan.nextObservation(timeoutMs:)` → advertisement / ended / failure |
| `scan.beginStop()` | `scan.beginStopView()` → `.operation` / `.failure` |
| `stop.wait` / `stop.cancel` | `stop.waitResult(timeoutMs:)` / `stop.cancelResult()` |

Every surviving assertion keeps its strength. Three decisions had to be re-made because the frozen
view does not carry what the old surface carried; each is recorded here rather than silently
weakened:

1. **Completed-start / completed-stop cancellation identity.** The old test asserted
   `OperationAlreadyCompleted(commandId:)`, i.e. that the failure named the command. The frozen
   failure record is `ForeignOperationFailure { domain, code, message, platformDetails }`, so the
   assertion is now `domain=operation, code=bleng.operation_already_completed`. The start identity is
   still asserted through the fixture's own dispatch (`assertCommandIds`) and through the domain
   reader's `scanStarted`/`commandCompleted` receipts, which are unchanged.
2. **Stop command identity for the expected platform event.** `SupervisedScanStopProtocol` exposes
   only `waitResult`/`cancelResult`, so `stop.commandId()` no longer exists. The expected
   `ScanEvent.stopped(reason: .requested(commandId:))` is now built from the stop command the
   *backend* recorded when it dispatched it, read after the wait terminal proves the dispatch
   happened (reading it immediately after `beginStopView` races the executor — observed as
   `scan stop was not dispatched`). The domain reader still compares the full envelope, so the
   identity assertion survives at the domain boundary.
3. **Owner retirement is no longer a delivery error.** `nextObservation` maps `OwnerRetired` to
   `ended(reason: .ownerClosed)` — a lane terminal, not a failure. The test asserts that reason and
   that no failure/advertisement accompanies it. `delivery.owner_retired` still exists in the Rust
   code string table but is unreachable from this view, so it is no longer asserted here.

Two additional behaviours are now proven, both as real carriers rather than renames:

- **`detach()` cannot conceal an earlier terminal.** After owner retirement the lane keeps reporting
  `ended(.ownerClosed)`; this mirrors `ScanDelivery::fail`, which never rewrites an earlier failure
  (`scan_delivery.rs`: "A later close/stop must never conceal an earlier delivery failure"). The test
  states exactly that.
- **A detach-only lane reports `delivery.detached`.** New fixture scenario `.scanDetach`
  (`initialize` + `startScan`, no stop ever submitted) opens a view, starts it, proves
  `isScanning()`, detaches, and requires `domain=delivery, code=delivery.detached` twice and again
  after retirement.

The fixture gained one recorded value (`scanStopCommand` + `completedScanStopCommand()`) and one
scenario; its finite command-sequence discipline is unchanged (`record()` still enforces the exact
`expectedCalls` order, and `assertFinished`/`assertCommandIds` still run at the end).

Both consumers compile and run the same shared file:

```text
pixi run just apple consumer-bleng-macos        → supervisor_scan_proxy=passed
                                                  supervisor_scan_detach=passed
                                                  supervisor_typed_operations=passed (×2)
                                                  apple_bleng_artifact_consumer=passed
pixi run just apple consumer-bleng-ios-unsigned → ios-device passed, ios-simulator passed
```

## The loop run

`pixi run just freeze::closed-loop-execute .work/freeze-closed-loop.json`

| # | Step | Result |
|---|---|---|
| 1–5 | snapshots ×2, freeze inventory, api-docs, quickstart | passed |
| 6 | `consumer-android-backend` (`physical`) | passed |
| 7 | `consumer-android-bleng` | passed |
| 8–11 | `consumer-ios`, `consumer-macos`, `consumer-bleng-macos`, `consumer-bleng-ios` | passed |
| 12 | `android-native-contract` (3ac5cc09) | passed |
| 13 | `android-native-notification` (single) | passed |
| 14 | `android-native-multi-link` (DK-A v2-a + DK-B v2-b) | passed |
| 15 | `android-native-adapter-transition` | passed |
| 16 | `android-native-permission-transition` (`death_reason=8`) | passed |
| 17 | `android-sequence` | **passed, 20/20** |
| 18 | `ios-sequence` | **failed at scene admission** |

Summary: `.work/freeze-closed-loop/20261128T062942Z/summary.json` (`verdict=failed`).
Evidence roots carry the `2026-11-28-b` suffix.

### Android sequence: 20/20 on the current candidate

Root `.work/android-native-sequence/2026-11-28-b`. Every scene printed `started` → `passed`, and
each bundle was re-verified offline (`tools.react_native.bleng_scan_evidence`):

```text
status=passed integrity_status=passed cleanup_errors=[] phone_cleanup_errors=[] host_gate_status=pending
```

for all twenty scenes (`scan notification indication background io link-facts disconnect
descriptor-io devices-query devices-kinds adapter-control connect-failure auto-connect cancellation
write-reject ccc-enable-reject ccc-disable-reject passive-disconnect recovery recovery-ten`).
`host_gate_status=pending` is the declared design state, unchanged from previous runs.

### The four native lanes and the contract test

- `native_contract=passed` (instrumented, device `3ac5cc09`, root).
- `native_notification=passed`, `.work/android-native-notification/2026-11-28-b`.
- `native_multi_link=passed` with two declared peers, `.work/android-native-multi-link/2026-11-28-b`.
- `native_adapter_transition=passed`, `.work/android-native-adapter-transition/2026-11-28-b`.
- `native_permission_transition=passed scope=… host_gate=pending … death_reason=8 phases=active,denied,restored`,
  `.work/android-native-permission-transition/2026-11-28-b`.

## The iOS blocker (device-side, not code)

Three attempts, including one standalone retry outside the loop:

```text
RuntimeError: XCTest reported "The test runner failed to initialize for UI testing.
(Underlying Error: Timed out while enabling automation mode.)" (xcodebuild exit=65).
```

Attempt roots: `.work/ios-native-sequence/2026-11-28-b` (inside the loop) and `…-c` (standalone).

What was checked, so this is not a guess:

- host switches (`tools.react_native.xctest_unattended`): `automation_mode=unattended`,
  `developer_mode=unattended`, `keychain=unattended`, `host_unattended=yes`;
- phone display: lit (`awake=True`, luminance `237.383`) — not the sleeping-screen failure mode;
- device state: iPhone 14 Plus `00008110-000C61160C39401E`, iOS 27.2.1 (24B156), `Boot State: booted`,
  `Developer Mode Status: Enabled`, wired connection;
- App candidate: rebuilt for this run with `formal-host-ios-device-test-build --refresh-pods true`,
  signed, tree sha256 `70d70dcc6161b0afdca8300acb741422bc6ab4b871d6fc51459637c802d6fb3d`;
  `xctestrun` `BleHubBlengHost_iphoneos27.2-arm64.xctestrun`;
- no automation session is left over from a previous run (each attempt installs fresh and its
  `cleanup.*` phases all passed).

The previous occurrence of this exact error was cleared by rebooting the phone
([`2026-11-27-image-reverification.md`](2026-11-27-image-reverification.md)). A reboot leaves the
phone passcode-locked, which only a person can clear, so this is a **human step**: reboot the iPhone,
unlock it, keep the display awake (Auto-Lock: Never), then re-run step 18.

## Artifacts recorded for this candidate

| Item | Value |
|---|---|
| Android App APK sha256 | `da6cbf9f6c48a72f1ee502449614ba824daeac2d9299ab8983a0e49551254263` |
| Android test APK sha256 | `f41c7241b66139812d434c62396a00a4a362933dae750a76ea17a378fff16ffe` |
| iOS App tree sha256 | `70d70dcc6161b0afdca8300acb741422bc6ab4b871d6fc51459637c802d6fb3d` |
| Android device | `3ac5cc09` (OnePlus PHB110), rooted |
| iPhone | `00008110-000C61160C39401E` (iPhone 14 Plus, iOS 27.2.1 / 24B156) |
| DK-A | `jlink:1050252028`, `multifunction-rf-v2-a` (`BleHubMultiRfV2DKA`), `/dev/cu.usbmodem0010502520281` |
| DK-B | `jlink:1050251479`, `multifunction-rf-v2-b` (`BleHubMultiRfV2DKB`), `/dev/cu.usbmodem0010502514791` |

The Android APK is rebuilt by the contract step itself, so its sha256 must be taken from the build
the loop just made: pinning the pre-run hash fails closed with
`app APK does not match the authorized SHA-256`. A no-op re-run of `formal-host-android-build` keeps
the digest stable (`da6cbf9f…` verified twice).

## What is left

1. Reboot + unlock the iPhone (human), then re-run step 18 with a fresh root.
2. Re-run the whole loop so that every step belongs to **one** execution; the runbook's verdict is
   per candidate and per run, so a green step 18 alone does not close the loop.
3. Only then treat the readiness page's mechanical gates as satisfied, and only then discuss freeze.

Snapshot files were not touched: `binding snapshot-check` (`verified 3`) and
`binding bleng-snapshot-check` (`verified 6`) passed inside the loop, which is why the consumer was
ported to the reviewed surface rather than the surface bent to the consumer.
