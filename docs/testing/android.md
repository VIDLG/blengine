# Android lanes

## Scope and evidence boundary

Android has exactly one BLE implementation, `backends/android` (crate `bleng-backend-android`), a
Rust core behind one mechanical Java seam (`BlengSeam.java` + `CompanionDeviceService.java`). The Kotlin backend, its artifact consumer
and the `android-native-hil` host were retired on
2026-11-30; there is no second implementation to compare against and no ticket/UniFFI handoff lane.

What exists now:

| Lane | Entry | Proves |
|---|---|---|
| Precompiled BLeng AAR | `pixi run just ffi android-bleng-build` (re-audit: `pixi run just ffi android-bleng-audit`) | the `dev.blengine:bleng` AAR carries one audited native image (`bleng_core` + `bleng_ffi`) + `BlengSeam.java` for React Native (the standalone ART consumer `ffi android-bleng` was retired with standalone native SDKs on 2026-12-06) |
| Managed scenes (RN App) | `pixi run just react-native formal-host-android-managed-scene <scene> …` / `formal-host-android-managed-sequence …` (`python -m tools.rf {scene,sequence} --surface rn --platform android`) | real RF through the app's own process, one sealed bundle per scene |
| Managed scenes (Tauri workbench) | `pixi run just tauri android-managed-scene …` / `android-managed-sequence …` (`python -m tools.rf {scene,sequence} --surface tauri --platform android`; fake software gate: `just tauri android-scenes`) | the same unified scene catalog through the plugin adapter |

Scene admission, leases, fixtures, cleanup and evidence bundles are described once in
[mobile scene lanes](mobile-scene-lanes.md). Build and run stay separate: compiling an APK or
running `ffi android-bleng-build` is not RF evidence.

## What an RF run requires

- A physical phone with the package under test already installed, its Bluetooth permissions granted,
  and no other project process running. The runners refuse to take over a running App or an occupied
  phone/DK lease instead of adopting it.
- The managed nRF52840 Multifunction Fault v2 fixture on the requested BTP port, with the installed
  image attested under a live lease before canonical profile/advertising setup. The reviewed
  [v2 contracts](../../tests/peripherals/nrf52840/firmware/contracts/) and
  [profiles](../../tests/peripherals/nrf52840/firmware/profiles/) are the authorization; historical
  attestation files are not.
- No flashing, firmware reset, radio change, permission mutation, SDK installation or destructive
  retry happens inside a scene run.

`--use-root` and the `--authorize-*` flags are how a host action that needs them is scoped; the
scene runners never grant permissions themselves. Android also throttles one app to five scans per
30 s, so back-to-back plans are spaced rather than retried.

## Verdicts

A scene bundle is `passed` only when the App's own pinned surface reached the plan's declared
states, the fixture's half matched (including the fault ticket the host armed), and cleanup
completed with no errors. `skip` is not a pass, and a pushed plan with no verdict at all is a
failure. Only a complete, cleanup-successful hardware attempt may report
`formal_android_managed_scene=passed`.

Bundle contents live under the ignored run root the runner prints (`result.json`, the driver's
`record.json` and receipt, the snapshotted APKs with their SHA-256, the fixture request/receipt and
the phone observation).

## Hardware-free validation

```sh
pixi run cargo test -p bleng-backend-android      # lane, cancellation and mapper tests
pixi run just ffi android-bleng-build             # static build, ELF single-image audit, consumer compile
pixi run just test tools                          # scene plans, fixture protocol and runner guards
pixi run just peripheral nrf52840-test            # fixture hosts: the peer the scenes drive
```

Synthetic output never contributes to RF evidence: it proves host ownership and failure gating, not
a phone, a radio or a peer.
