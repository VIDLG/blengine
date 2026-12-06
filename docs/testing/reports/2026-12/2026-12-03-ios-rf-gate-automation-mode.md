# iOS RF gate blocked by XCTest automation mode (2026-12-03)

This records a **blocked gate**, not a pass. The gate is `docs/research/cross-cutting/backend-ffi-seams.md`
§5: the Swift `platforms/apple` package may be deleted only after the Rust `platforms/apple-rust`
backend has passed the same RF scenes on a signed iPhone.

## What was ready

- Device `00008110-000C61160C39401E` (`vision’s iPhone`, iOS 27.2.1) attached and unlocked.
- Read-only preflight `ios_preflight --mode build-signing`: signing identity and team
  (`FWVYQ287W5`) verified, device and XcodeGen verified. It does not prove private-key usability.
- `formal-host-ios-device-test-build --device … --refresh-pods true` succeeded:
  - `formal_ios_device_app=…/BleHubBlengHost.app`
  - `formal_ios_device_app_tree_sha256=3a53f391142ea1b9c2e69538052c0364259f89edd8111c8d31d18139b9bbc75b`
  - `formal_ios_device_xctestrun=…/BleHubBlengHost_iphoneos27.2-arm64.xctestrun`
- Fixture `jlink:1050252028` on `/dev/cu.usbmodem0010502520281`, profile
  `blehub-nrf52840-multifunction-v2-a`.

## What failed

`formal-host-ios-managed-sequence` stopped at the first scene, `scan`, in both attempts:

```
RuntimeError: XCTest reported "The test runner failed to initialize for UI testing.
(Underlying Error: Timed out while enabling automation mode.)" (xcodebuild exit=65)
```

Evidence roots:

- `.work/ios-native-sequence/20261203-a/scan/13a2f515-9f77-44c9-84db-c441a09d04e5/`
- `.work/ios-native-sequence/20261203-b/scan/e28ebab8-37db-4453-bc75-1beb951fb0a0/`

In both runs: `phone.display=passed`, `phone.acquire=passed`, fixture lease/prepare/start/close
`passed`, `phone_status=passed`, `fixture_status=passed`. The App installed and launched
(`app.install-launch=passed`, 9 s). The failure is the XCTest UI-automation initialization, not BLE,
signing, the App or the fixture.

Before the second attempt the device reported `passcodeRequired=false` and
`unlockedSinceBoot=true`, and the formal App was terminated (it was still running from the first
attempt). The same automation-mode timeout returned.

## Conclusion and next step

This is the known device state recorded in `docs/testing/reports/2026-11-27-image-reverification.md`
and the mobile-lane notes: XCTest's automation channel refuses to enable and only a human reboot +
unlock clears it. No code change in `platforms/apple-rust`, the probe or packaging can reach that
state, and it is not evidence against the Rust backend.

The gate remains **blocked**, so `platforms/apple` is **not** deleted and the `bleng-apple` package
is unchanged. After a human reboot and unlock (phone awake at the home screen), rerun the same
sequence with a fresh output root, e.g. `.work/ios-native-sequence/20261203-c`, using the same signed
App, `xctestrun` and App-tree digest listed above.

The device was left clean: the formal App is not running, and the fixture reported
`nrf52840_fixture=stopped`.
