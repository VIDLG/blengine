# iOS RF gate passed on the Rust backend (2026-12-04)

This supersedes the blocked report `2026-12-03-ios-rf-gate-automation-mode.md`. The gate is
`docs/research/cross-cutting/backend-ffi-seams.md` §5: the Swift `platforms/apple` package may be
deleted only after the Rust `platforms/apple-rust` backend has passed the same RF scenes on a
signed iPhone.

## Device and build

The iPhone was made a lab device so the gate can run without a human unlock:

- `passcodeRequired=false`, `unlockedSinceBoot=true` after a full reboot (no lock-screen passcode)
- `developerModeStatus=enabled`, `ddiServicesAvailable=true`
- auto-lock `Never`, `Enable UI Automation` on
- after the reboot the CoreDevice pairing was re-established with
  `xcrun devicectl manage pair --device 00008110-000C61160C39401E`

Signed device build (local signing material only, Team `FWVYQ287W5`):

- `formal_ios_device_app_tree_sha256=3a53f391142ea1b9c2e69538052c0364259f89edd8111c8d31d18139b9bbc75b`
- `formal_ios_device_xctestrun=…/BleHubBlengHost_iphoneos27.2-arm64.xctestrun`

## Why the first attempts failed

1. **XCTest automation mode.** The first two sequences failed at `scan` with
   `Timed out while enabling automation mode`. This was the known device state; a human reboot and
   removing the passcode cleared it. It is recorded in the blocked report above.
2. **A host verifier false negative, not a BLE failure.** After automation mode worked, `scan`
   reported `the scene never rendered an advertisement`, but the receipt showed the App had
   received the fixture:

   ```
   scan-latest: name="BleHubMultiRfV2DKA"; rssi=-53; connectable=true
   services=fd600000-0000-4000-8000-000000000000
   manufacturer=company=89: 2 bytes [b1 eb]
   service data=service=0000fe00-0000-1000-8000-00805f9b34fb: 2 bytes [b1 eb]
   ```

   The ubrn iOS XCTest executor publishes flat rows (`op`, `observed`) like the Android executor,
   while the old iOS receipts carried a nested plan `step`. `scene_native._advertisement` only read
   `step.op`, so it never found the `tapUntil` row.

## Fix

- `NativeSceneDriver._attach_plan_steps` re-attaches the plan step to each flat receipt row by
  index, preserving an already-present `step`.
- `NativeIosSceneNativeDriver._run_phase` applies it before the scene derivations run, so the
  verifier reads the plan's `id`, `enabled`, `for` and `waitAny` fields again.
- Regression test: `test_a_flat_executor_receipt_gets_its_plan_steps_back` in
  `tools/tests/react_native/test_scene_semantics.py` (165 scene tests passed).

No change was needed in `platforms/apple-rust`: the Rust iOS scan path had already delivered the
fixture advertisement, including manufacturer and service-data sections.

## Result

`pixi run just react-native formal-host-ios-managed-sequence …` with the signed App, `xctestrun`
and fixture `jlink:1050252028`:

```
scene_sequence=passed scenes=scan,notification,indication,background,io,link-facts,disconnect,
descriptor-io,devices-query,devices-kinds,adopt,adopt-platform,adapter-control,connect-failure,
auto-connect,cancellation,write-reject,ccc-enable-reject,ccc-disable-reject,passive-disconnect,
recovery,recovery-ten
```

Evidence root: `.work/ios-native-sequence/20261203-f` (22 bundles, each `host_gate=pending`,
`fixture_status=passed`, cleanup empty). `recovery-ten` ran ten cycles in 189 s.

## What this unblocks, and what remains

The iPhone RF scene set is now Rust-verified, so the **scene-parity** half of the `platforms/apple`
deletion gate is satisfied. Still to do before the deletion is a reviewed change:

- the Apple HIL probe's system-loss/restoration scenarios still use the Swift backend through
  `ForeignPlatformOwnerSession`/`Supervisor(factory:config:)`; they must be re-pointed at
  `Supervisor.nativeApple` or retired with a stated reason;
- the `bleng-apple` pod has to be redefined without `platforms/apple/Sources/BleHubApple` (the Rust
  backend already lives in the UniFFI image);
- the `Foreign*` API snapshots change with that deletion (a reviewed act);
- only then: delete `platforms/apple`, rename `platforms/apple-rust` to `platforms/apple`, and
  rename the `apple-rust-*` feature/recipes.

The device is now remote-capable: `xcrun devicectl device reboot --device <udid> --style full
--wait-for-device` returns it to an unlocked home screen, because it has no lock-screen passcode.
