# Android companion presence and full-lane re-verification (2026-12-03)

Candidate: the current tree, Android device `3ac5cc09` (OnePlus PHB110, screen on/unlocked),
fixture `jlink:1050252028` on `/dev/cu.usbmodem0010502520281` with profile
`blehub-nrf52840-multifunction-v2-a`.

This round finished the last missing observation lane on the Rust Android backend — platform
companion presence — and re-ran every Android lane that can be run on the attached phone.

## What changed

Companion presence is not a command: Android delivers it only to the app's own
`CompanionDeviceService`, which the system may bind in this process. The service therefore lives in
the platform crate's Java source root (`platforms/android/java/dev/blengine/blehub/rust`) beside
`BleHubSeam`, and ships wherever that source root is compiled:

- `CompanionDeviceService.java` — `onDeviceAppeared`/`onDeviceDisappeared` (API 33-35) and
  `onDevicePresenceEvent` (API 36, resolved through `getMyAssociations()`). It normalizes the
  platform address and forwards `(address, label, present)`; it decides nothing.
- `BleHubSeam.publishCompanionPresence` → `nativeCompanionPresence` → `companion::publish`.
- `platforms/android/src/companion.rs` reuses `State::peripheral_id`, so a presence key is the id
  scanning and `adopt_platform` already use. A transition before the backend is ready is dropped;
  there is no lane to deliver it to and no stale fact to replay.
- The AAR manifest (`tests/ffi/runtime/android-bleng/bindings`) and the Tauri plugin manifest
  declare the service (`BIND_COMPANION_DEVICE_SERVICE`) and the optional
  `android.software.companion_device_setup` feature. The host still owns
  `REQUEST_OBSERVE_COMPANION_DEVICE_PRESENCE` and the `notifyOnDeviceNearby` opt-in.
- `tools/package_bleng_android.py` now requires both seam classes in the AAR;
  `tools/tests/test_plugin_minify.py` pins the class-wide keep rules for the seam and the service.

`associate_companion_device` remains a typed `not_supported`; this round implements presence
delivery, not the chooser/association flow.

## Results

| Lane | Command | Result |
| --- | --- | --- |
| Rust unit tests | `pixi run cargo test -p blehub-android --lib` | 41 passed (5 new companion tests) |
| Tooling tests | `python -m unittest tools.tests.test_plugin_minify tools.test_package_boundaries tools.test_package_bleng_android` | 18 passed |
| AAR build + audit | `pixi run just ffi android-bleng-build` | single-image audit both ABIs; `CompanionDeviceService.class` present |
| AAR on ART | `pixi run just ffi android-bleng 3ac5cc09` | passed |
| BleHub ABI fixture on ART | `pixi run just ffi android` | passed (`UniFfiAndroidRuntimeTest`) |
| RN presence | `pixi run just react-native formal-host-android-companion-presence 3ac5cc09` | 1/1 passed; non-empty key, same key for appear/disappear |
| RN minify | `pixi run just react-native formal-host-android-minify` | `minified_seam=passed class=dev.blengine.blehub.rust.BleHubSeam methods=26/26` |
| RN engine reload | `pixi run just react-native formal-host-android-engine-reload 3ac5cc09` | `engine_reload_gate=passed` |
| RN tooling | `pixi run just react-native tools-test` | 1138 passed, 21 skipped, 3645 subtests |
| Tauri offline | `pixi run just tauri::gate` | passed |
| Tauri fake scenes | `pixi run just tauri android-scenes` | 21/21, recipe exit 0 |
| Tauri real RF | `pixi run just tauri android-radio` | `radio_sequence_status=0` (3 fixture sessions, 8 plans) |
| RN managed scenes | `formal-host-android-managed-sequence` + single-scene resume | 22/22 (see below) |
| Format / lint | `pixi run just fmt`, `pixi run just lint` | passed |
| Package tooling | `pixi run just package::test` | 103 passed |

The minified release APK was also read with `dexdump`: `CompanionDeviceService` is present and its
`onDeviceAppeared`, `onDeviceDisappeared` and `onDevicePresenceEvent` overrides survived R8. On the
installed workbench, `dumpsys package dev.blengine.workbench` lists
`dev.blengine.blehub.rust.CompanionDeviceService` under `android.companion.CompanionDeviceService`
with `BIND_COMPANION_DEVICE_SERVICE`.

## Managed 22-scene sequence

The first full sequence (`sequence-20261203-b`) failed at `scan` step 1 (`activate` timed out): the
Tauri workbench from the preceding RF lane was still foreground, and the launcher's in-flight
"to home" transition won the launch race. Nothing BLE-related failed. With the workbench and the
RN host force-stopped and the device at the launcher, the retry
(`.work/rn-managed/sequence-20261203-c`) passed the first 15 scenes:

```
scan, notification, indication, background, io, link-facts, disconnect, descriptor-io,
devices-query, devices-kinds, adopt, adopt-platform, adapter-control, connect-failure, auto-connect
```

That run was stopped by the operator while `cancellation` was executing. The interrupted run left
a phone lease whose owner pid was already gone; it was removed as stale, and the remaining seven
scenes were run individually (`.work/rn-managed/resume-20261203/<scene>`), each with the same
candidate/authorization/fixture arguments:

```
cancellation, write-reject, ccc-enable-reject, ccc-disable-reject, passive-disconnect, recovery, recovery-ten
```

All seven passed, so the candidate has 22/22 scene passes across the two runs (15 + 7). One
standalone nuance: `recovery-ten` declares a 1500 s scenario floor, which the sequence engine raises
automatically; the single-scene entry needs `--timeout 1600`, and the scene itself then completes in
about 100 s.
