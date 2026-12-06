# Apple backend development and testing

## Status and scope

There is exactly **one** Apple BLE implementation: `backends/apple` (crate `bleng-backend-apple`), a Rust
`bleng_core::BleBackend` written directly against CoreBluetooth through `objc2`. It is linked by
`crates/bleng` behind the `apple-backend` feature and assembled by every shipped adapter — the
desktop CLI/daemon, the Tauri plugin on macOS/iOS, and the React Native image on iOS
(`Central.nativeApple`). The Swift `BleHubApple` backend, the Swift/UniFFI backend handoff and the
Swift HIL probe under `tests/hil/apple` were deleted on 2026-12-04; the single shipped two-component
image (`bleng_core` + `bleng_ffi`) is `BlengFfi`. See
[the single-backend consolidation report](reports/2026-12/2026-12-04-apple-single-backend-consolidation.md).

The maintained Apple execution host is the project Apple Silicon Mac mini (macOS 26.2, Xcode 26.2).
`apple-ci` names a local Pixi environment, not a hosted runner. The public ABI is not frozen; RF and
device results are candidate facts, not a Phase exit.

| Evidence | Where it lives |
| --- | --- |
| Real Mac controller, single-link GATT sequence | [Rust Apple backend P0](reports/2026-11/2026-11-30-rust-apple-backend-p0.md) |
| Fourteen shared `radio-*` scene plans, browser consumer | same report |
| Fourteen `radio-*` plans through the Tauri workbench window | same report |
| 22-scene managed sequence on a signed iPhone | [iOS RF gate](reports/2026-12/2026-12-04-ios-rf-gate-passed.md) |
| Watchdog expiry, peer-decided write faults | [P0](reports/2026-11/2026-11-30-rust-apple-backend-p0.md), [real-RF desktop](reports/2026-11/2026-11-28-desktop-real-rf-verification.md) |

## Gate map

Offline gates (no radio, no device, no signing):

| Command | Proves |
| --- | --- |
| `pixi run just check` / `just lint` | the workspace compiles; clippy, formatting, layering |
| `pixi run just test all` | the Rust workspace test suite |
| `pixi run just desktop check-apple` | `bleng` / `bleng-desktop` with `apple-backend` compiles on this host |
| `pixi run just tauri gate` | workbench/quickstart/plugin build and asset/test checks |
| `pixi run just ffi apple-bleng-package` | the two-component `BlengFfi` iOS XCFramework stages (slices + symbols) |
| `pixi run just test tools` | host-side tooling & Apple UniFFI iOS binary packaging tests (`tools.tests.packaging.test_package_uniffi` etc.) |
| `pixi run just react-native formal-host-ios-build` | the staged `BlengFfi` XCFramework compiles and links inside the RN iOS host |

Human/device gates (never part of `verify`):

| Command | Proves |
| --- | --- |
| `pixi run just react-native formal-host-ios-device-build <device>` / `formal-host-ios-device-test-build` | signed physical-iPhone RN host / test bundle built with local signing material |
| `pixi run just desktop apple-scan [seconds]` | a real unfiltered scan through the real Mac controller |
| `pixi run just desktop apple-scenes [filter]` | the shared `radio-*` plans in the browser consumer |
| `pixi run just desktop apple-faults` / `apple-two-peers` | peer-decided faults, two links, two peers |
| `pixi run just tauri apple-radio-scenes` / `apple-scene-coordinated` | the same plans in the workbench window |
| `pixi run just react-native formal-host-ios-managed-sequence …` | managed iOS RF sequence on a signed iPhone (`python -m tools.rf sequence --surface rn --platform ios`; supports `--tier gate|full` and `--only scan,io`) |
| `pixi run just tauri ios-managed-sequence …` | the same unified managed iOS RF sequence through the Tauri workbench (`python -m tools.rf sequence --surface tauri --platform ios`) |

`desktop::apple-fixture` / `tauri::radio-fixture` arm the nRF52840 peer: physical control, its own
explicit command, released by `peripheral::nrf52840-stop`. A scene whose fixture mode does not match
the plan fails; that is a peer fact, not a backend failure.

A sequence opens **one** App session: one frozen tree, one install, one launch, one native boot,
one phone lease and one screen check for the whole run. Every scene keeps its own fixture session,
evidence root and verdict, records `session_id` + `run_id`, and reports `phone_status=borrowed`; the
session publishes the one release (`session.json`) and `verify_ios_session` proves it. Measured
2026-12-04: 22/22 in 1 143 s instead of 1 506 s. Design and shared-process rules:
[`ios-scene-batching.md`](../research/react-native/ios-scene-batching.md); evidence:
[the batching report](reports/2026-12/2026-12-04-ios-scene-batching.md).

## Controllers and peripheral providers

CoreBluetooth owns controller selection on macOS and exposes no public selection API; the Mac mini
uses its built-in `BCM_4388C2`. USB enumeration of the DK is not RF evidence — the nRF52840
Multifunction Fault v2 + BTP fixture is, and it is the only maintained peer
([firmware responsibilities](../research/peripheral/nrf52840-fault-firmware-v2.md)). Supply the
installed image's contract, matching profile and explicit BTP port. Never flash, reset or toggle the
DUT radio implicitly.

Before any RF run, state the selected Apple central, fixture provider, expected duration and the
exclusive resources, and wait for explicit confirmation that the fixture is ready. A missing or
misconfigured fixture is an infrastructure result.

## Signing and physical iPhone gates

### Scoped read-only preflight

[`preflight.py`](../../tools/platform/ios/preflight.py) separates inspection from preparation and
execution. It has no package/build prerequisites, does not generate a project, and does not install
tools, sign an App, unlock the keychain, start XCTest, launch an App, reset permissions or switch
radio:

```sh
pixi run just apple ios-device-doctor
pixi run just apple ios-device-doctor prebuilt "$SIGNED_IOS_APP"
pixi run just apple ios-device-doctor prebuilt "$SIGNED_IOS_APP" "$IOS_UDID"
```

| Mode | Required read-only observations | Deliberately not proved |
| --- | --- | --- |
| `build-signing` (default) | selected Xcode/SDK/Swift tools, version-checked XcodeGen, explicitly configured Team, visible matching Apple Development identity | private-key usability, a successful build, TCC, UI automation, RF |
| `prebuilt` | device-independent or explicit-device observation of the existing `.app`: content fingerprint, signature, Info/signer identity, signed App ID/team/`get-task-allow` compatibility with an unexpired development profile (and optional legacy `xctestrun` inspection when explicitly passed) | build setup, keychain private-key access, install/runtime, TCC, actual scene execution, RF |

Only an explicit device argument queries device availability and lock state; omitted means **no
auto-selection and no device query**. Hashes come from artifact contents, never a pinned candidate
hash. The profile may authorize a wildcard App ID, but the signed App's `application-identifier`
must still equal the profile's prefix plus the full Info bundle ID (Apple TN2415); malformed
wildcards are rejected.

Exit 0 means every **required observation for this mode** was verified. Private-key access,
CoreBluetooth TCC, XCTest execution and RF stay `not-checked`, and no result is a cached permission
grant.

### Unified in-process iOS runner and keychain authorization

```sh
pixi run just apple ios-device-doctor                     # read-only preflight of signing / device state
pixi run just apple enable-automation-mode                # human, root (only if running legacy Xcode UI tests)
pixi run just apple unlock-login-keychain                 # human: one password entry
```

Use `ios-device-doctor` for read-only preflight inspection (it changes nothing). The unified
in-process iOS scene harness (`tools/rf/inproc_driver.py` + `devicectl`) no longer requires an
`.xctestrun` UI test runner or XCTest automation mode for managed RF scenes; unlock the login
keychain explicitly when signing a new build. A sleeping iPhone display accepts every command and
answers none: check the screen before taking a lease.

### Explicit preparation and physical evidence

Use Xcode and `xcrun devicectl` as the build, signing, installation, launch and device-log path.
Never write account credentials, certificate private keys, provisioning profiles, pairing records or
team-specific secrets into tracked files.

Before recording a physical-device pass, capture: Xcode/Swift/macOS/iOS/device/architecture; the
selected team and signing mode (no secrets); package or candidate identity and contract version;
install and launch result; Bluetooth authorization and `CBCentralManager` state sequence; the
peripheral profile ID and service UUID; the executed command/event matrix and cleanup evidence.

For a new signed build the configured Team needs a matching Apple Development identity with access
to its private key; the `build-signing` doctor correlates each identity fingerprint with its public
certificate and compares the certificate subject's Team OU (`2.5.4.11`) — the parenthesized suffix of
the Common Name is **not** assumed to be the Team ID
([`signing_identity.py`](../../tools/platform/ios/signing_identity.py) reads public material only). An
already signed prebuilt App does not need the signing key unlocked merely to be inspected or run.

Read-only diagnostics:

```text
security find-identity -v -p codesigning
defaults read com.apple.dt.Xcode IDEProvisioningTeamByIdentifier
```

If the Team has no visible matching identity, the build-signing preflight is blocked even when Xcode
remembers the account: create/download the Apple Development certificate in Xcode, unlock the
keychain once with `pixi run just apple unlock-login-keychain`, then rerun the doctor.

## BLeng iOS binary channel (non-RF)

Standalone native Swift SDK consumers (`consumer-bleng-macos`, `consumer-bleng-ios-unsigned`,
`consumer-bleng-ios-device`) were retired on 2026-12-06 under the cross-platform package scope
(`PLAN.md` §1.6). `just ffi apple-bleng-package` now stages the iOS-only two-component
`BlengFfiNative.xcframework` solely as React Native's precompiled binary channel, checked offline
by `just test tools`, `just react-native formal-host-ios-build`, and `just package::gate`.

The radio answer on a physical iPhone is the unified managed RF sequence
(`just react-native formal-host-ios-managed-sequence` and `just tauri ios-managed-sequence`), not
packaging or simulator builds: artifacts prove packaging and linking, never RF. macOS evidence never
proves iOS, and Simulator evidence never proves CoreBluetooth.

### Background restoration

`backends/apple/src/restore.rs` decides whether a central may be created with a restore identifier:
the bundle id, and only when `UIBackgroundModes` lists `bluetooth-central` (asking without the mode
makes CoreBluetooth abort). Both halves are now checked:

- the decision is a Rust unit test (mode present/absent/misspelled, bundle id missing);
- the **bundle** declaring the mode is
  `tools/tests/platform/ios/test_ios_restoration_contract.py`, which reads the Info.plist of every
  shipped iOS app — a plist edit that drops the mode turns restoration off silently otherwise.

What is still **unverified**: a real relaunch adopting a restored state. iOS delivers
`centralManager(_:willRestoreState:)` when *the system* relaunches the app after terminating it;
a developer-initiated termination (`devicectl device process terminate`) does not trigger it, and
memory-pressure termination cannot be provoked on demand. The backend adopts whatever the system
hands it (each restored peripheral enters the same identity index `query_devices` / `adopt_platform`
read), but no lane can make that callback happen. Do not read the contract test as restoration
evidence, and do not add a "terminate then launch" scene that expects a restored state: it would
fail by construction.

## Historical

Pre-2026-12-04 Apple Swift backend, backend-handoff and HIL results are preserved as written in
`docs/testing/reports/` (start with
[the 2026-12-01 Apple-only flip](reports/2026-12/2026-12-01-desktop-apple-rust-only.md) and
[the 2026-12-03 RN ubrn migration](reports/2026-12/2026-12-03-rn-ios-ubrn-migration.md)). Those commands no
longer exist; do not treat them as a current checklist, and do not read an old report's pass as a
current pass.
