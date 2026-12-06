# Rust Apple backend, P0: the macOS backend runs on real RF

Date: 2026-11-30
Host: macOS, Rust 1.95.0 (pinned), `pixi` default environment
Fixture: nRF52840 DK slot A, multifunction image advertising `BleHubMultiRfV2DKA` on
`fd600000-0000-4000-8000-000000000000`
Status: **P0 passed on the Mac's own controller.** No iOS run, no mobile scene lane, and the Swift
backend is still the one wired into `bleng-host`.

## What was built

`platforms/apple-rust` (crate `blehub-apple`) is a direct Rust implementation of
`blehub::BleBackend` against CoreBluetooth through `objc2` 0.6.4, `objc2-foundation` 0.3.2,
`objc2-core-bluetooth` 0.3.2 and `dispatch2` 0.3.1. The crate compiles only for
`target_vendor = "apple"`; the workspace member is otherwise empty.

The Swift backend (`platforms/apple`, 7,084 lines) and the Swift/UniFFI handoff
(`platforms/apple-host`, `deliverBackend`, `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH`) are untouched.

### Structure

| Module | Responsibility |
| --- | --- |
| `native` | Retained Objective-C handles and the crate's own serial dispatch queue |
| `lease` | One CoreBluetooth controller owner per process (`BleHubError::ResourceBusy` for a second) |
| `mapper` | UUID canonicalization, advertisement fields, characteristic properties, error categories |
| `model` | Peripheral/attribute identity indexes, link lifecycles, one discovery in progress |
| `shared` | The mutex-guarded state and the `CBCentralManager`/`CBPeripheral` delegate |
| `backend` | `BleBackend` dispatch and shutdown |

CoreBluetooth delivers delegate callbacks on the crate's serial queue while commands may arrive
from any thread; both take one mutex, so there is a single serialization point. Events are
collected under the lock and pushed to the canonical ingress after it is released.

### Covered surface

Implemented: capabilities, adapter snapshot and availability, scan start/stop with the canonical
filter (name/exact name/company/manufacturer/min RSSI, `allowDuplicate`), connect (including the
standing `autoConnect` semantics CoreBluetooth already has), disconnect, GATT discovery, read and
write with/without response (with the write-capacity gate and deferral), notification
enable/disable with the selected actual mode, descriptor read/write (a direct `0x2902` write is a
typed `NotSupported`), RSSI, MTU query, connected-device inventory, platform-identity adoption and
shutdown.

Refused as `NotSupported`, matching the Swift backend: radio power control, explicit MTU requests,
connection priority, bonding, GATT-cache invalidation and companion associations.

Not implemented yet: operation timeouts/watchdogs, per-link GATT I/O serialization, iOS
`willRestoreState` beyond retaining restored peers, and the scene parity harness.

## Evidence

All commands ran from `/Users/vision/projects/blengine` on the current worktree.

### Static

```text
pixi run cargo check -p blehub-apple                     ok
pixi run cargo clippy -p blehub-apple --all-targets -- -D warnings
                                                         ok
pixi run cargo test -p blehub-apple                      3 unit tests passed
pixi run cargo check --workspace                         ok
pixi run python -m pytest tools/tests/test_layering.py -q  3 passed
pixi run cargo fmt --all -- --check                      ok
pixi run just --fmt --check                              ok
```

### Real controller, unfiltered scan

`pixi run just apple rust-backend-smoke`:

```text
adapter=PoweredOn scan_authorization=Authorized
first advertisement: name=Some("MX 8.3 - BT3") services=0 rssi=Some(-77)
advertisements=130 first_rssi=Some(-77)
test scans_real_advertisements ... ok
```

This is a real 5 s scan through `BleHub` around `AppleBackend`; 130 advertisements were observed
and the process had Bluetooth authorization for the test binary.

### Real fixture, full GATT sequence

`pixi run just apple rust-backend-gatt a` arms DK A with the fixture's persistent-advertising
session and its notification handshake, runs the sequence, and releases the fixture.

```text
fixture name=Some("BleHubMultiRfV2DKA") rssi=Some(-41)
  services=[fd600000-0000-4000-8000-000000000000]
connected: ConnectionStateChanged { command_id: 6, connection_id: 5, result: Ok { state: Connected } }
services=2 characteristics=[...15, including fff10000, fff20000, fff30000, fff40000, fff50000]
read-only=[42, 6c, 65, 48, 75, 62]
read-back=[5a]
subscription: NotificationStateChanged { command_id: 12, ..., state: Enabled { actual_mode: Some(Notification) } }
notification=[ef]
rssi=RssiRead { command_id: 14, connection_id: 5, rssi: -41 }
mtu=MtuRead { info: MtuInfo { mtu: None, maximum_write_with_response: Some(512), maximum_write_without_response: Some(248) } }
connected inventory=[DeviceRecord { key: "0", platform_id: Some("748e9289-..."), local_name: Some("Tester"), connected: true, bonded: false }]
test drives_the_multifunction_fixture ... ok
```

The notification is not a local echo: the harness wrote `subscription-enabled` into the fixture's
coordination directory, the peer performed an ATT `set-value`, wrote `value-applied`, and the
engine delivered `NotificationReceived { value: [ef] }`. The test asserts both facts.

Notes:

- DK A was already powered and enumerated. Its advertisement matched the A contract
  (`BleHubMultiRfV2DKA`, `fd600000`). Installed-image attestation is a separate evidence step and is
  **not** claimed here.
- The fixture's default advertising policy is one-shot; the session used for this run declares
  `persistent`, which is why a second connection could be made without re-flashing.
- `query_devices(Connected)` answered with the linked peer; `platform_id` is the CoreBluetooth UUID
  string, lowercase, and the record is inventory, not a capability.

## P0.1: serialized I/O, watchdogs and prompt shutdown (same day)

Added after the first milestone:

- Every link owns a queue plus at most one active GATT operation. Commands enqueue; the lane is
driven after enqueue and after each native callback. Cancelling a **queued** operation now answers
`CancelOutcome::Requested` and publishes its own `cancelled` terminal; a submitted ATT request or a
pending connect still answers `NotCancellable`.
- A write without response waits for CoreBluetooth's `canSendWriteWithoutResponse` capacity instead
of being sent or dropped blindly.
- Every active operation and every discovery arms a 30 s watchdog on one OS thread. Expiry is
fail-closed: active → `Timeout`, queued → `OperationAborted`, subscriptions dropped, link retired,
`cancelPeripheralConnection` issued. A late callback cannot complete a new operation.
- `AppleBackend::with_io_timeout` exposes the duration; `new()` keeps 30 s.

### Evidence

`pixi run just apple rust-backend-gatt a` re-passed the whole fixture sequence after the refactor
(same facts as above: `BleHub`, `[5a]` read-back, `[ef]` notification with `value-applied`,
RSSI -40, MTU 512/248, connected inventory, disconnect, and `disposed` within the same run).

```text
pixi run cargo test --workspace                753 passed, 3 ignored (40 suites)
pixi run cargo clippy -p blehub-apple --all-targets -- -D warnings   ok
pixi run cargo fmt --all -- --check             ok
pixi run python -m pytest tools/tests/test_layering.py -q  3 passed
pixi run just package::gate                    dist_packages=5 verified=5 release_assets=5
```

New regression test: `platforms/apple-rust/tests/shutdown.rs` assembles and disposes the backend
without touching the radio, so a shutdown join can never hang a gate again.

### Defect found and fixed by this step

The first watchdog service kept its channel sender alive in a `let _sender = …` binding while
joining the thread, so the channel never disconnected and `BleHub::dispose` blocked forever. The
real-RF run hit it after `disconnected`; the new shutdown test reproduces it without a radio. The
fix drops the sender before the join.

### Still unverified on real RF

The watchdog **expiry** path has no RF run. Exercising it needs the fixture's read-hold image under
an attested session (`arm_read_hold`), which is a separate fixture-provider flow. Until then the
timeout path is code-reviewed against the Swift orchestration, not measured.

## P0.2: the host can assemble it (same day)

`bleng-host` gained an opt-in `apple-rust-backend` feature and `BackendChoice::AppleRust`
(`"apple-rust"`): `provider::backend` constructs `blehub_apple::AppleBackend` directly, with no
Swift package, no `@_cdecl` launcher and no `deliver_backend` handoff. `bleng-server` and the
`bleng-desktop` CLI forward the feature, so the daemon can serve it too. The Swift path remains the
default; the desktop build for the Rust backend gets its own target directory
(`.work/cargo-target/apple-rust`) so it can never replace the Swift-linked product.

### Evidence

```text
pixi run just desktop::apple-rust-scan 5
  -82 dBm <unnamed> [] peripheral=16
  -78 dBm MX 8.3 - BT3 [] peripheral=5
  ...
  cleanup: {"callbacks": 0}

pixi run cargo run -q -p bleng-desktop-cli --bin bleng-desktop \
    --features apple-rust-backend -- doctor --backend apple-rust
  backend: apple-rust
  platform: Apple
  contract version: 7
  duplicate scan results: true ... reports actual notification mode: true
  adapter state: PoweredOn
  scan authorization: Authorized
  connection authorization: Authorized
  owner context: ... backend_id: BackendId("apple-rust") ...
  cleanup: {"callbacks": 0}
```

That is the whole stack — CLI → `bleng-server`/`bleng-host` → `SessionSupervisor` → `Bleng` →
`BleHub` → `AppleBackend` → CoreBluetooth — observing real advertisements and shutting down with
zero callbacks.

The daemon/client split the product is meant to ship also works with this backend:

```text
bleng-desktop serve --backend apple-rust --socket .work/apple-rust.sock --verbose
bleng-desktop status --socket …      → client id: c1 / platform: apple / adapter: powered_on /
                                        contract version: 7 / scan: idle
bleng-desktop discover --socket … --timeout 4
                                     → 159 advertisement(s), peripheral ids allocated per peer
```

The daemon accepted a client, ran the scan through the Rust backend, released the client and
exited on SIGTERM.

Still not done: the macOS **scene** lane has not been run against this backend (the dashboard's
scenes all drive the Swift path today), and iOS is untouched. Those are the next gates before the
Swift path can be retired.

## P0.3: the shared radio scenes through the real dashboard (same day)

The desktop consumer now selects its daemon backend (`BLENG_DESKTOP_BACKEND`) and its plan family
(`BLENG_DESKTOP_SCENES`); a `handoff` step writes into `BLENG_RADIO_COORDINATION` instead of being
refused. `just desktop::apple-rust-scenes` runs the `radio-*` family against the Rust backend.

Results, in a real Chrome over the daemon's browser carrier (dashboard → `bleng-server` →
`bleng-host` → `Bleng` → `AppleBackend`):

| Scene | Fixture condition | Result |
|---|---|---|
| `radio-ready` | none (Mac controller) | passed |
| `radio-scan` | none (Mac controller) | passed |
| `radio-connect` | DK A advertising | passed |
| `radio-gatt` | DK A advertising | passed |
| `radio-io` | DK A advertising | passed |
| `radio-write-commit` | DK A advertising | passed |
| `radio-reconnect` | DK A, persistent advertising | passed |
| `radio-indication` | DK A, `indication` coordination | passed; peer receipt `value-applied` + `post-disable-triggered` |
| `radio-recovery` | DK A, `passive-disconnect` coordination | passed; peer receipts `fault-triggered` + `recovery-ready` |
| `radio-write-reject` | DK A, `desktop-write-reject` | passed; peer receipt `INJECTED_REJECT before=00 after=00` |
| `radio-ccc-enable-reject` | DK A, `desktop-ccc-enable-reject` | passed; peer receipt `before=0000 after=0000` |
| `radio-ccc-disable-reject` | DK A, `desktop-ccc-disable-reject` | passed; peer receipt `before=0100 after=0100` |
| `radio-two-links` | DK A + DK B advertising | passed; two simultaneous links, per-link GATT |
| `radio-two-peers` | DK A + DK B advertising | passed; connect/disconnect each peer in turn |

The fake family still passes unchanged: `pixi run just desktop::desktop-e2e` → 28 passed.

Commands: `just desktop::apple-rust-fixture a [mode]`, `just desktop::apple-rust-scenes [filter]`,
`just desktop::apple-rust-faults`, `just desktop::apple-rust-two-peers`.

All fourteen `radio-*` plans now pass against this backend through the browser carrier.
`mobile-radio-*` still belongs to the phone lanes.

## P0.4: the Tauri workbench window, same day

The workbench lane (`tests/consumers/tauri-bleng`) now selects the Rust backend too
(`apple-rust-backend`, `BLENG_DESKTOP_BACKEND=apple-rust`, its own target directory
`.work/cargo-target/tauri-apple-rust`). Its carrier is the plugin, not the daemon: every plan is
driven through `integrations/tauri-plugin-bleng`, whose commands become the same `bleng-host`
operations. All fourteen `radio-*` plans pass, in the same order as the browser lane:

| Scene | Fixture condition | Result |
|---|---|---|
| `radio-ready`, `radio-scan` | none (Mac controller) | passed |
| `radio-connect`, `radio-gatt`, `radio-io`, `radio-write-commit` | DK A advertising | passed |
| `radio-reconnect` | DK A, persistent advertising | passed |
| `radio-indication` | DK A, `indication` coordination | passed |
| `radio-recovery` | DK A, `passive-disconnect` coordination | passed |
| `radio-write-reject` | DK A, `desktop-write-reject` | passed; peer receipt `INJECTED_REJECT before=00 after=00` |
| `radio-ccc-enable-reject` / `radio-ccc-disable-reject` | DK A, matching mode | passed; receipts `before=0000 after=0000` / `before=0100 after=0100` |
| `radio-two-links` / `radio-two-peers` | DK A + DK B advertising | passed |

Every run reported `bleng: resources at exit: {}`.

Commands: `just tauri::apple-rust-radio-scenes`, `just tauri::apple-rust-scene-coordinated
<name>` (after `just desktop::apple-rust-fixture a <mode>`), `just tauri::apple-rust-radio-faults`,
`just tauri::apple-rust-two-peers`.

### The one defect this lane found (and the fix)

The three peer-fault plans wait for `log-line` to contain the ATT code the peer answered
(`att 14`). They failed in the window while passing in the browser, for the same failure and the
same peer receipts. The cause was a display asymmetry, not a dropped fact:

- `PlatformErrorDetails::identity()` (`crates/blehub`) renders `Apple CBATTErrorDomain/14, att 14`,
  and `BleEventError`'s `Display` appends it. The daemon carrier's `message` is that `Display`
  (`HostError` → `BlengError::Operation` → `BleEventError`), so the browser lane got the ATT code
  in the sentence for free.
- The projection every adapter branches on (`bleng-supervisor`'s `OperationFailure`, carried by
  `bleng-protocol`'s `PlatformDetailsDto` and the plugin's `Failure`) deliberately keeps `message`
  identity-free and the platform record structured — the RN bridge exposes the same split. The
  window's transport printed `message` and dropped `platform`, so nothing in its log named `att 14`.

The fix is at the rendering edge, where the structured record already lives:
`frontends/dashboard/src/failure.ts` mirrors `PlatformErrorDetails::identity()` once, and the Tauri
transport appends it to the log line. Both carriers now print the same sentence for the same
failure, and the RN App's own `failureIdentity` derivation reads the same information from the same
fields. Covered by `frontends/dashboard/src/failure.test.ts` (the platform wording) and a
`transport.test.ts` case that a rejected write's frame carries `att 14`.

## P0.5: the watchdog expiry path on real RF (same day)

Until this run the fail-closed GATT watchdog had only code-level alignment. It cannot be observed
with a peer that is merely *slow*: the maintained firmware caps a held operation at 20 s
(`att-fault-hold-timeout-20000`), which is shorter than the backend's production 30 s budget, so a
production-budget run always sees the peer answer first. The watchdog guards a callback that never
arrives, so the lane has to create that condition and shorten *its own* budget:

- `Tests/peripherals/nrf52840/read_hold.py` is a new attested fixture mode (`desktop-read-hold`):
  the host declares the target role in a control document, the fixture binds one ARM to the live
  peer, parks the Central's next read in the firmware's single non-blocking ATT slot, and never
  resolves it. It publishes `read-hold-armed` / `read-hold-held` / `read-hold-dropped` markers for
the Central (in any language) and a receipt stating what the peer captured, held and lost.
- `platforms/apple-rust/tests/rf_timeout.rs` constructs `AppleBackend::with_io_timeout(4 s)`, waits
  for the peer's arm, dispatches exactly one read, and requires the operation terminal to be a
  `Timeout` naming the watchdog, the link to be retired (the next dispatch is refused with
  `InvalidState`), and the peer to have lost the link while holding the read.

Result on the Mac controller + DK A (2026-11-30):

```text
adapter=PoweredOn watchdog=4s
connected
discovered the hold target
watchdog terminal: BleEventError { category: Timeout, message: "the Apple GATT operation watchdog expired", platform_details: None }
dispatch after retirement: Err(InvalidState { detail: "connection lifecycle is not connected" })
disposed
test retires_a_link_whose_read_never_completes ... ok          (5.61 s)

desktop-read-hold=held-and-dropped role=read-write handle=0x0027 before=00 peer_dropped=True
```

The 5.61 s total is the proof that the **watchdog** ended the operation: the fixture's own hold
would have expired at 20 s, and its receipt says the link was lost while the read was still parked.

Commands: `just apple rust-backend-watchdog a` (starts and stops its own fixture). Unit coverage
for the executor is `tests/peripherals/nrf52840/test_desktop_read_hold.py` (control validation,
ARM→HELD→detach, and receipts that claim more than they saw).

## P0.6: iOS — restoration support and the simulator lane (same day)

Two things were missing for iOS: the platform-specific behaviour, and any proof that the crate runs
inside an iOS app. Both are now in place; a phone RF run is still absent.

**Platform behaviour.** The crate already adopted restored peripherals
(`centralManager:willRestoreState:` keeps them native, emits no canonical event, and leaves
`query_devices` + `adopt_platform` as the explicit way to claim one — the same shape as the Swift
backend). What it never did was *request* restoration: iOS only restores a central created with
`CBCentralManagerOptionRestoreIdentifierKey`, and CoreBluetooth raises
`NSInternalInconsistencyException` when that option is passed without the app declaring the
`bluetooth-central` background mode. `src/restore.rs` now owns that rule: the bundle identifier is
the restore identity, and only when the bundle's `UIBackgroundModes` lists `bluetooth-central` —
read from `Bundle.main` on iOS, never on macOS (a Mac app is not relaunched for Bluetooth work).
The manager options are built from that decision. The rule itself is a pure function with four
unit tests, so the "missing mode must mean no option, not a default identifier" case is checked on
the host.

**Assembly proof.** With a Rust backend there is no app-provided native object to hand over, so the
workbench app lets the plugin assemble the owner in its own setup on iOS (`init(Backend::AppleRust)`) exactly as on desktop; the deferred handoff stays for Android and the Swift backend, and a
launch that asks for the in-memory backend keeps it (`BLENG_SCENE_BACKEND=fake`). Built for the
simulator with the system toolchain (the pinned pixi toolchain has no iOS std; `apple-ci` does):

```text
cargo tauri ios build --debug --target aarch64-sim --no-sign --features apple-rust-backend
→ gen/apple/build/arm64-sim/BleHub.app

pixi run just tauri::ios-bootstrap
→ ios_bootstrap=installed adapter=unavailable device=633606C2… app=dev.blengine.workbench

receipt: bleng: backend=apple-rust / bleng: bootstrap=installed / bleng: adapter=unavailable
```

All four iOS-relevant build shapes compile (`cargo check`): host default, host +
`apple-rust-backend`, iOS simulator + `apple-backend` (Swift path), iOS simulator +
`apple-rust-backend`. The same binary still runs the in-memory scene lane
(`just tauri::ios-scene scan` → `ios_scene=passed backend=fake`), which is what a simulator can
prove.

What this is not: a radio run. A simulator has no `bluetoothd`, so `adapter=unavailable` is the
platform's own answer, not the Rust backend's failure. iOS RF, background restoration across a real
relaunch, and the iPhone scene sequence all still need the signed phone.

The Android half of the all-Rust direction starts in its own report:
[`2026-11-30-rust-android-backend-p0.md`](2026-11-30-rust-android-backend-p0.md)
(Rust core + one Java seam; adapter snapshot and one active scan; no device lane yet).

## What this does not prove

- iOS: no device run of this backend, and no radio answer. What iOS does have now is compile
  coverage for both iOS targets, an in-app assembly proof on the simulator, and the bundle rule
  that decides whether restoration is requested at all.
- iOS/Android scene lanes on a device: the Swift/Kotlin backends still serve them; the in-memory
  iOS scene lane runs in the same simulator binary that assembles the Rust backend.
- Cancellation of a submitted ATT request answers `NotCancellable` by design, and GATT-cache
  invalidation, bonding and connection priority answer `NotSupported`.
- The watchdog lane uses a 4 s budget to beat the firmware's 20 s hold cap; the production 30 s
  budget itself is not exercised on RF (it has no reachable peer-side trigger by construction).
- Any packaging or ABI change: the crate is a workspace member and an optional host dependency;
  nothing is packaged, and `platforms/apple-host` / the Swift path remain the default.

## Next

1. iOS on a signed phone: the same rail scenes and the 22-scene sequence against the Rust backend,
   then a real background restoration across a relaunch.
2. Android: the equivalent Rust backend (options recorded in
   `docs/research/platform/rust-android-backend-options-2026-11-30.md`); the RN and Tauri mobile
   lanes are the last Swift/Kotlin consumers.
3. Only after the Rust backend passes the same sequences as Swift on every lane: delete
   `platforms/apple-host`, `deliverBackend`, the bindings-only flavor and the unused Swift backend,
   and review the API snapshots once.

## Defect found in passing

`just peripheral::nrf52840-desktop-session` called `provider desktop-session`, a subcommand the
provider does not have. It now calls the `desktop_session` module that owns the command, which is
what the recipe's own comment promises.
