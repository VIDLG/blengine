# Apple single-backend consolidation (2026-12-04)

This is the reviewed change that made `platforms/apple` (Rust, crate `blehub-apple`) the **only**
Apple BLE implementation and deleted the last Swift/foreign-session path. It supersedes the pending
retirement table in `docs/research/cross-cutting/backend-ffi-seams.md` §5 and closes the gate that
report deferred: the Swift backend may be deleted only after the Rust backend passed the same RF
scenes, which it did on 2026-12-04
([iOS RF gate](2026-12-04-ios-rf-gate-passed.md), plus the Mac controller and workbench runs in
[Rust Apple backend P0](../2026-11/2026-11-30-rust-apple-backend-p0.md)).

## What was deleted

| Area | Removed |
| --- | --- |
| Swift backend | `platforms/apple` (Swift, ~7 kLOC): `AppleBleBackend`, its serial queue, mapper, restore logic and tests |
| HIL | `tests/hil/apple` (probe apps, Swift `BleEventSink`, system-loss scenarios, `SceneHandoffMarkers` renderer), `tools/apple/native_hil.py`, `stage_backend.py`, `rf_fixture.py`, the macOS/iOS runtime probes, `tools/react_native/run_ios_rf_scan.py` |
| BleHub-only artifact consumers | `tests/consumers/apple/blehub/{ios,macos}` and `tools/apple/consumer_ios.py`; `tools/apple/consumer_bleng_ios.py` now owns the `run`/`executable`/`device_and_team` helpers it used to import |
| Recipes | every Swift-backend/HIL/RF recipe under `just/apple` (the lane keeps `prepare`, `prepare-ios-device`, `install-tools`, `enable-automation-mode`, `unlock-login-keychain`, `xctest-unattended`, `ios-device-doctor`, `test-tools`, `consumer-bleng-macos`, `consumer-bleng-ios-unsigned`, `consumer-bleng-ios-device`) |
| Freeze loop | the `consumer-ios` / `consumer-macos` artifact steps; `consumer-bleng-macos` + `consumer-bleng-ios` remain |

`BleHubApple` survives only as a **name**: `tools/react_native/stage_bleng_apple.py` writes a
one-file umbrella (`@_exported import BleHubUniFfi`) and a podspec with no Swift backend sources, so
an integrator's existing `pod 'BleHubApple'` keeps working.

## ABI change (reviewed)

`ForeignPlatformOwnerSession` and `ForeignPlatformOwnerSessionFactory` are no longer
`#[uniffi::export(foreign)]`; `Supervisor` lost the exported `new(factory:config:)` constructor. The
shipped image therefore accepts no foreign session: every owner is built in Rust by
`Supervisor.native_android` / `native_apple`. The traits and their adapter stay in
`crates/bleng-supervisor/src/ffi/adapter.rs` as Rust-only test seams, driven by
`Supervisor::from_foreign_factory`.

Regenerated with `pixi run just binding bleng-snapshot-update` and checked by
`bleng-snapshot-check` (`verified 6 reviewed API snapshots`) and `freeze-inventory-check`
(`freeze_inventory=fresh`):

- `api-snapshots/supervisor-kotlin.txt` / `-swift.txt`: the two protocols and their methods removed.
- `api-snapshots/supervisor-rust.txt`: `new` → `from_foreign_factory`, `native_apple` added.
- `tools/api_snapshots.py` and `tools/test_api_snapshots.py`: the declaration allowlists and the
  synthetic binding fixture lost the two names (a Rust-only seam is in the Rust snapshot, not in a
  generated binding).

The ubrn tree was regenerated from the rebuilt image (`ubrn_generated=written`, then
`ubrn_generated=fresh`); the generated C++ no longer contains
`uniffiCallbackInterfaceForeignPlatformOwnerSession*`.

## Rename

With one backend there is no reason to keep the "Rust" qualifier:

- `platforms/apple-rust` → `platforms/apple`; `crates/bleng-host/src/apple_rust.rs` → `apple.rs`.
- feature `apple-rust-backend` → `apple-backend` (host, server, uniffi, plugin, quickstart,
  workbench, CLI).
- `BackendChoice::parse` keeps `apple-rust` / `apple_rust` / `macos` / `rust` as accepted spellings;
  the **label** every receipt records is now `apple`, matching Android's `android`.
- recipes: `desktop::apple-build|apple-scan|apple-fixture|apple-scenes|apple-faults|apple-two-peers`,
  `tauri::apple-radio-scenes|apple-scene-coordinated|apple-radio-faults|apple-two-peers`; the
  Apple-linked CLI target directory is `.work/cargo-target/apple/`.
- current docs (`AGENTS.md`, `docs/testing/apple.md` — rewritten, `docs/testing/README.md`,
  `README*.md`, the adapters' READMEs) describe the one backend; `docs/testing/reports/` keeps the
  historical Swift-era text unchanged.

## Consumer changes and the coverage that moved

- **Android artifact consumer** (`PublishedBlengTest.kt`, 10 tests on ART). The six
  supervisor-level tests drove `Supervisor(factory:)` with a fake foreign session; that constructor
  is gone. Their deterministic semantics remain covered by
  `crates/bleng-supervisor/src/ffi/tests/ffi_scan.rs` (scan proxy, waits, cancel receipts, delivery
  budget) and `tests/ffi/*.rs`; what the artifact consumer now proves is the *published shape*:
  `Supervisor`, `ForeignOwnerContext`, `ForeignResourceCount` present, both foreign-session classes
  **absent** (`Class.forName` throws), and `nativeAndroid`/`nativeApple` on the companion. The
  eleven `Bleng`-level tests (typed handles, events, shutdown, cancellation) are unchanged and still
  run against a fake `BleBackend`, which is still a shipped foreign trait.
- **macOS artifact consumer**: `TypedOperations.swift` (1 489 lines of foreign-factory regressions)
  deleted; `main.swift` keeps the `Bleng` lifecycle/typed-handle suite and adds a
  compile-time check that the shipped module declares
  `nativeApple(config:) throws -> Supervisor`.
- **iOS artifact consumer**: no longer compiles the shared Swift fixture; it reports
  `native_owner=published` instead of `typed_operations=passed`, and the host verifier
  (`tools/apple/consumer_bleng_ios.py`) and its tests were updated with it. The radio claim stays
  where it belongs: the 22-scene managed iPhone sequence, not an artifact consumer.

A packaging defect surfaced by the iOS consumer and fixed in the same change: the staged
`BleHubUniFfi` `Package.swift` and the `BleHubApple` SwiftPM manifest did not declare
`CoreBluetooth`. A static archive cannot carry its framework dependency, so any SwiftPM integrator
referencing `nativeApple` failed to link the moment the constructor was referenced. Both now carry
`linkerSettings: [.linkedFramework("CoreBluetooth")]` (the podspec already had
`spec.frameworks = "CoreBluetooth"`).

Two more sources of hidden coupling to the deleted probe had to move rather than disappear:

- the formal RN iOS host compiled `tests/hil/apple/support/RfFixtureConfiguration.swift` **by source
  reference** for its native launch identity (run id + challenge, used by `ios_sdk.py`'s takeover
  rule). That mechanism is the host's, not the probe's: it now lives at
  `tests/consumers/react-native-bleng/ios/BleHubBlengHost/NativeProcessIdentity.swift`, and the
  stale `project.pbxproj` reference was removed.
- `BleBackend`'s `adoptPlatform` had been added after the artifact consumers' fakes were written;
  the Swift fakes (macOS + iOS) were missing the stub, which only showed up once the consumer was
  rebuilt.

## Verification

Offline, on this tree:

| Command | Result |
| --- | --- |
| `pixi run just check` | ok |
| `pixi run just lint` | ok (fmt, clippy `-D warnings`, ruff, profiles, layering) |
| `pixi run just test all` | 828 passed, 4 ignored |
| `pixi run just desktop test` | 90 passed, 1 ignored |
| `pixi run just tauri gate` | passed (fake scenes, plugin, bundle, quickstart, tool tests) |
| `pixi run just react-native tools-test` | 1065 passed, 21 skipped, 3514 subtests |
| `pixi run just react-native formal-host-test` | 237 passed (22 suites) |
| `pixi run just react-native bleng-check` | typecheck + `ubrn_generated=fresh` |
| `pixi run just binding bleng-snapshot-check` | `verified 6 reviewed API snapshots` |
| `pixi run just binding freeze-inventory-check` | `freeze_inventory=fresh` |
| `pixi run just package gate` | `dist_packages=5 verified=5` |
| `pixi run just apple test-tools` | 24 tests ok |

Artifacts and devices:

| Command | Result |
| --- | --- |
| `pixi run just ffi android-bleng-build` | AAR + APK, single-image ELF audit on both ABIs |
| `pixi run just ffi android-bleng 3ac5cc09` | `android_instrumentation=passed`, `OK (10 tests)` on ART |
| `pixi run just apple consumer-bleng-macos` | `apple_bleng_artifact_consumer=passed` |
| `pixi run just apple consumer-bleng-ios-unsigned` | device + simulator builds passed |
| `pixi run just react-native ubrn-generated-check` | `ubrn_generated=fresh` |
| signed device test build (`formal-host-ios-device-test-build`) | `** TEST BUILD SUCCEEDED **`, app tree `13915f57…` |
| iPhone managed sequence (`.work/ios-native-sequence/20261204-final`) | **22/22 scenes passed** (`scene_sequence=passed`) |
| `--only devices-kinds,devices-query` (`.work/ios-native-sequence/20261204-only-subset`) | 2/2 passed, run in the sequence's own order |

The whole order passed on the consolidated tree, each scene with its own run id, phone lease,
fixture session and bundle: `scan`, `notification`, `indication`, `background`, `io`, `link-facts`,
`disconnect`, `descriptor-io`, `devices-query`, `devices-kinds`, `adopt`, `adopt-platform`,
`adapter-control`, `connect-failure`, `auto-connect`, `cancellation`, `write-reject`,
`ccc-enable-reject`, `ccc-disable-reject`, `passive-disconnect`, `recovery`, `recovery-ten`
(207 s). This is the scene-parity re-proof after the Swift backend's deletion, the ABI change and
the `apple-rust` → `apple` rename.

The sequence now prints one line per scene (`[ 7/22] descriptor-io passed 78s`) and keeps each
scene's own console output in `<scene>/console.log`, replayed on failure only. The progress journal
is unchanged, so a harness still polls one file; the change is what a human sees.

### Where a sequence's time goes

Measured on the 22/22 run (1 506 s wall):

| Part | Total | Per scene |
| --- | --- | --- |
| scene's own plan (peer waits, dwell, cycles) | 1 094 s | 22–207 s |
| the plan's UI steps themselves (`step_seconds_total`) | — | 13–34 s |
| `app.install-launch` (install + launch + identity challenge) | 193 s | 8–9 s |
| XCTest attach + App cold start (inside the scene phase) | ~90 s | ~4 s |
| pre-admission release + device display check + finalize | 219 s | ~10 s |

Two conclusions follow from the numbers, and they point in opposite directions:

- **Three quarters of the sequence is the scenes' own work.** A plan's UI steps are the evidence —
  `setText` is one keyboard-driven entry (≈3.8 s: focus 1.0, type 1.1, verify 0.15, dismiss 0.7),
  each `tap` is ≈0.7 s, and the absent-prompt probes wait their declared 0.6/2.0 s. Removing them
  would remove assertions, not overhead.
- **The fixed part is a device round-trip floor**, not a sleep. The duplicate release was removed
  in this change: the sequence used to run three `devicectl` inventories before every scene, and
  the producer already refuses a copy it did not start and reclaims this bundle's own copy before
  installing. That is now one owner (net ≈3 s/scene, because the candidate's own inventory was
  already there), and it removed the last piece of pre-admission state the engine had to carry.

What is left of the floor — install + launch + identity (9 s), XCTest attach (4 s), display check
and finalize (4 s) — was paid once per sequence **after this report**, by the batching change:
22/22 in 1 143 s instead of 1 506 s, with the identity split (`session_id` + `run_id`) and a
session receipt that proves the one release. See
[the batching report](2026-12-04-ios-scene-batching.md). XCTest attach is still paid per scene
until the plan-queue stage.

`--only` selects a subset for an iteration (single-scene recipes exist for the same purpose), and
the whole selected list always runs in the sequence's own dependency order.

## Background restoration

The request side is now mechanical. `platforms/apple/src/restore.rs` requests the bundle-identifier
restore option only when `UIBackgroundModes` lists `bluetooth-central` (its decision has Rust unit
tests), and `tools/tests/react_native/test_ios_restoration_contract.py` reads the Info.plist of every
shipped iOS app so a plist edit cannot turn restoration off silently. The two Tauri samples gained
the mode in the same change; the RN host already declared it.

A real relaunch adopting a restored state remains **unverified**, and the reason is a platform fact:
iOS delivers `centralManager(_:willRestoreState:)` when *the system* relaunches an app it terminated,
while a developer-initiated `devicectl device process terminate` does not trigger a relaunch and
memory-pressure termination cannot be provoked. The backend adopts whatever the system hands it
(each restored peripheral enters the same identity index `query_devices` / `adopt_platform` read),
but no lane can make that callback happen — so this is recorded as a boundary, not simulated.
