# AGENTS.md

## Purpose and source of truth

Read this file before researching or changing BLEngine. It contains durable rules and navigation,
not a run log.

When sources disagree, use this order:

1. Current user conversation.
2. This file.
3. [`.plan/PLAN.md`](.plan/PLAN.md), the single approved architecture plan.
4. `docs/research/`, downloaded official evidence, local source, then narrow official online material.

Reports under `docs/testing/reports/` preserve candidate facts and failures; they do not change the
plan, freeze ABI, or turn a pending gate into a pass.

## Current baseline

- **Release order:** **Apple → Android → Apple + Android ABI freeze**. Windows/Linux desktop
  backends and old BLESS/QEMU/Android-Peripheral/RN-macOS lanes are historical or deferred unless
  explicitly re-admitted by the plan.
- **Release shape (`PLAN.md` §1.6)** — Leave the published `v0.3.0` assets unchanged. Starting
  with the next release, attach five archives (`react-native-bleng-<v>.tgz`,
  `tauri-bleng-<v>.tgz`, `flutter_bleng-<v>.tar.gz`, `bleng-android-maven-<v>.tar.gz`,
  `BlengFfiNative-<v>.xcframework.zip`) plus `SHA256SUMS` and `release.json`. Package IDs stay
  unchanged. No registry submission before ABI freeze and separate publish review. Apps and
  standalone Swift/Kotlin SDKs are outside this release. Integrators own app signing and
  notarization. Agents may sign development builds of test hosts using existing local credentials.
- **Local packaging** — `pixi run just package::all` packs `@blengine/react-native-bleng`,
  `@blengine/tauri-bleng` (guest only) and `flutter_bleng`. Keep pnpm's `blengine-` prefix on
  development tarballs under `dist/@blengine/<name>/<version>/`. RN and Flutter share the lean
  `dev.blengine:bleng` AAR (Java seam and native image) and the XCFramework ZIP. Keep generated
  Kotlin bindings and JNA in internal tests only. Keep the full SwiftPM tree in
  `dist/bleng-apple/<version>/` for local and CI tests only. Related recipes include
  `package::maven`, `package::apple`, `package::release`, `package::rn-spm-manifest`,
  `package::flutter-spm-manifest`,
  `package::verify`, `package::stale`, `package::smoke` and `package::gate`. `.work/` is governed
  by `tools/clean_work.py` (`just work-audit`, `just work-clean`, `just work-clean-orphans`).
  `VERSION` is the single version source of truth (read dynamically by build scripts/Gradle and
  enforced across manifests, lockfiles, and bilingual changelogs by `just package::version-check`
  and `tools/tests/packaging/test_versions.py`); license is MIT.
- **One backend per platform, in Rust:**
  - **Apple (`backends/apple`, `bleng-backend-apple`):** CoreBluetooth directly via `objc2` (no
    Swift backend, no UniFFI handoff). Shared by desktop (`bleng`), Tauri desktop/iOS, RN iOS, and
    Flutter iOS/macOS (shared static `BlengFfiNative.xcframework`, standalone tests may use `libbleng_ffi.dylib`). State restoration
    requests use bundle id only when `UIBackgroundModes` lists `bluetooth-central`
    (`backends/apple/src/restore.rs`).
  - **Android (`backends/android`, `bleng-backend-android`):** all BLE logic in Rust behind a
    thin mechanical Java seam (`BlengSeam.java`) plus platform-bound `CompanionDeviceService.java`
    (no `ndk-context`; JVM/Context initialized via `BlengSeam.initialize(Context)`). Shipped in the
    single `dev.blengine:bleng` AAR and in `integrations/tauri-plugin-bleng/android/`.
  - Both platform crates share watchdog, scan predicates, and locked callback delivery from
    `crates/bleng-backend-kit`.
- **Integrations & front ends:**
  - **React Native (`integrations/react-native-bleng`):** unified `ubrn` JSI bridge on both iOS
    (`ios/NativeBlengBridge.mm` TurboModule) and Android (`NativeBlengBridgeModule` + JNI) over
    `bleng-ffi` (`Central.nativeApple` / `Central.nativeAndroid`). Ships pure SwiftPM
    (`Package.swift` + `swiftpmConfig`, RN 0.89+ autolinking); CocoaPods is retired
    (`BlengReactNative.podspec` stays solely as a 14-line `@react-native-community/cli-config-apple`
    21.x autolinking discovery stub until upstream CLI detects `Package.swift` directly).
  - **Flutter (`integrations/flutter-bleng`):** Dart FFI plugin (`uniffi-dart` + `hook/build.dart`)
    over `bleng-ffi`. Ships pure SwiftPM on iOS (`ios/flutter_bleng/Package.swift` +
    `CBlengFfiAnchor` + `BlengFfiNative.xcframework`) and macOS
    (`macos/flutter_bleng/Package.swift`); CocoaPods is retired (zero `.podspec` files).
  - **Tauri (`integrations/tauri-plugin-bleng` + `@blengine/tauri-bleng`):** `init(BackendChoice)`
    assembles `bleng::Bleng` directly in Rust on macOS/iOS/Android. The guest bundles generated
    types. Pair it with the Rust plugin from the matching git tag or checkout path, select the
    backend (`apple-backend` on Apple, automatic on Android) and grant the required Tauri ACL
    permissions. Tauri uses no mobile UniFFI binary. Commands and failure projections
    stay mechanically aligned across RN, Tauri, and Flutter via `tools/abi/parity.py`
    (`just binding::api-parity`). Two apps: `examples/tauri-quickstart` (minimal sample, own `ui/`)
    and `tests/consumers/tauri-bleng` (automated workbench + mobile shells, consuming
    `frontends/dashboard`).
  - **Desktop CLI / daemon (`examples/desktop/cli`, `bleng-desktop`):** one-shot CLI and `serve`
    daemon over UDS/stdio/loopback HTTP+WS (`bleng-token.` subprotocol) serving
    `frontends/dashboard`. Apple-linked builds use dedicated target directories
    (`.work/cargo-target/apple` and `.work/cargo-target/tauri-apple`) so plain builds never
    overwrite them. Release `.app` bundling on this host currently hits a host `ld` LINKEDIT bug
    (use `--debug` for click-through bundles; see
    `docs/testing/reports/2026-11/2026-11-29-desktop-bundle-host-ld.md`).
- **Fixture ownership:** [repository boundaries](docs/research/peripheral/peripheral-provider-ownership.md).
  `nrfix` is pure-Rust single-track and owns the canonical COBS + CRC-32 protocol
  (`crates/nrfix-protocol`), board state machine (`embedded/nrfix-board`), Rust/Embassy DK firmware
  (`embedded/nrfix-dk`), physical lock, Rust native SDK/CLI (`crates/nrfix`), `probe-rs` SWD worker
  (`crates/nrfix-probe`), and the sole PyO3 `abi3` Python binding (`bindings/python`). Legacy pure
  Python `nrfix/src/nrfix/`, BTP, Zephyr setup/build/DFU/CLI paths, AutoPTS, and `socat` are
  retired. Use the reviewed test-only wheel under `tests/peripherals/wheels/<sha256>/`.
  Run `python -m tools.fixture_runtime` before installation and
  `pixi run just peripheral::profiles-check` afterwards. Never link to a sibling checkout or
  modify the wheel in place. Follow [the dependency update procedure](tests/peripherals/README.md).
  BLEngine owns the test hosts, scenario handoffs, frozen inputs and final evidence. Never run a
  second transport on a leased DK.
- **Two-layer RF testing architecture:**
  - **Layer 1 — Direct Rust RF harness (`tests/rf-rust`, `bleng-rf-rust`):** drives `bleng::Bleng`
    in-process against `FakeBackend` (**18 offline contract scenes** via `just test::rf-rust`) and
    against real macOS CoreBluetooth + nRF52840 DK-A/DK-B (**21 live hardware RF scenes** via
    `just test::rf-rust-apple`, auto-discovering DK-A/DK-B from `blengine.local.toml`, including
    LE 2M PHY negotiation + large MTU + WriteWithoutResponse flow, Service Changed rediscovery,
    queued-read cancellation, mid-IO disconnect + `AbortFault`, standing `auto_connect`, and
    5 s Apple I/O watchdog retirement on held reads) over the single canonical full-duplex
    `nrfix gatt` protocol with zero hardcoded UUIDs, names, or handles.
  - **Layer 2 — Python cross-platform integration orchestration (`tools/rf/`, `tools/desktop/`):**
    shared single-protocol `nrfix gatt` controller
    (`tests/peripherals/nrf52840/nrfix_controller.py`) and pure-Rust PyO3 profile loader
    (`tests/peripherals/nrf52840/fixture_profile.py`), pinned to the pure-Rust PyO3 `abi3` `nrfix`
    wheel under `tests/peripherals/wheels/<sha256>/`. Desktop Python RF is narrowed to the thin
    UI/WebView/WebSocket smoke (`tools/desktop/native_basic.py` via
    `{desktop,tauri}::apple-native-basic-scenes`); full macOS BLE protocol/fault/recovery/dual-peer/watchdog
    RF runs directly in Layer 1 Rust. Mobile RF
    gates run through the unified single-protocol harness
    (`python -m tools.rf {scene,sequence} --surface {rn,flutter,tauri} --platform {ios,android}
    --fixture-backend native` via `tools/rf/managed_native.py` + `tools/rf/driver.py` +
    `tools/rf/evidence.py` v2 sealed `bundle.json` / `session.json` over `frontends/scene-contract/`
    and `tools/rf/plans.py`); cross-language scene data specs live under
    `tests/scenes/spec/{handoffs,receipts}.json`, static Dashboard plans under `tests/scenes/*.json`,
    and pure-Python validators/catalog under `tools/scenes/`. iOS and Android sequences share one
    App install/launch/lease per sequence, with preflight/postflight `nrfix inspect` and offline
    fail-closed verification via `python -m tools.rf.evidence`.
- **Active Peripheral & RF lanes:** standalone **nRF52840 Multifunction Fault v2** (`dk_a` /
  `dk_b` mapped in git-ignored `blengine.local.toml`) running Rust/Embassy firmware. Build/simulator/fake-backend passes are never
  RF evidence. `tools.rf scene` and `tools.rf sequence` require an explicit
  `--fixture-backend native` (`zephyr-v2` and `--reference-only` are retired); never rely on a default backend.
  For managed native development, `--tier quick` is the three-scene feedback loop; it is not a
  gate or release result. `--tier full` remains the complete 18-scene acceptance lane.
- **ABI status:** unfrozen. Review readiness or offline passes are not a freeze or release exit.

Use `BLEngine` for the product, `Bleng` for the Rust engine, `BackendGate` for synchronous backend admission, and `ObservationRouter` for internal event routing. Keep host-only settings under `BLENG_`. Keep fixture identities and test data brand-neutral. Preserve installed image contracts and wire markers. Derive advertised names, readback bytes and descriptor values from the frozen session profile. Changes to reviewed profiles must update static scene selectors and coverage without rewriting past evidence. `tools/tests/test_naming.py` checks active sources during lint.

## Architecture guardrails

- **4-Layer Rust Architecture:**
  - **L0 (`crates/bleng-core`, `crates/bleng-backend-kit`):** `bleng-core` owns canonical
    `BackendGate`, commands/DTOs/events/`BackendError`, `BleBackend`, shared observation/failure
    facts (`OperationKind`, end reasons, `OperationFailure`), and the internal TypeScript source
    `@blengine/bleng-core` shared by wire and dashboard. Core has no separate tarball or packaging
    recipe. Keep it out of the guest's dependency graph. `bleng-core` owns no runtime, worker,
    timer, mailbox, or canonical BLE state. Only pure value DTOs derive `uniffi` behind `ffi`.
    `bleng-backend-kit` owns shared backend infrastructure
    (watchdog, scan predicates, locked callback delivery). Neither L0 crate may depend upward.
  - **L1 (`backends/apple`, `backends/android`, `backends/in-memory`):** implement
    `bleng_core::BleBackend` and depend only on L0.
  - **L2 (`crates/bleng`):** unified Tokio-native engine, per-command reservations, bounded
    observation lanes, resource-zero cleanup, canonical `failure.rs`, and off-by-default
    `provider` (`BackendChoice`).
  - **L3 (`crates/bleng-ffi`, `crates/bleng-wire`, `crates/bleng-server`, `integrations/*`):**
    `bleng-ffi` is the sole foreign FFI image exporting strictly two UniFFI components (`bleng_core`
    + `bleng_ffi`) plus mobile retention glue. `bleng-wire` (`@blengine/bleng-wire`) owns the daemon
    wire schema (`ClientRequest`/`ServerFrame`); `bleng-server` owns multi-client leases, carriers,
    and per-operation cancellation. `integrations/tauri-plugin-bleng` depends on `bleng` +
    `bleng-core`, never on `bleng-wire`, `bleng-server`, or `examples/`.
- **Tier boundaries (enforced by `tools/tests/test_layering.py`):**
  - `crates/` (6 crates) and `backends/` (3 crates) are `publish = false`.
  - `frontends/` uses React + TypeScript + Astryx; may depend on `crates/` and `integrations/`,
    never on `examples/` or `tests/consumers/`.
  - `examples/` holds runnable samples (never released); `tests/consumers/` holds self-contained
    test hosts consuming packages only; `examples/` and `tests/consumers/` never depend on each
    other.
  - `testkits/` (`bleng-testkit`) is reachable **only** from `[dev-dependencies]` and may depend
    only on `crates/`, `backends/in-memory`, and `testkits/`. No package tier reaches into `tests/`.
- **Generated projections:** `bleng-core` and `bleng-wire` generate checked-in TypeScript types
  (`cargo test -p bleng-core --features ts -- --ignored`, `cargo test -p bleng-wire -- --ignored`);
  `ubrn` bindings are verified by `integrations/react-native-bleng/scripts/check-ubrn-generated.sh`;
  Flutter `uniffi-dart` bindings and both Apple `CBlengFfiAnchor/bleng_ffi_anchor.c` files are verified by
  `integrations/flutter-bleng/scripts/check-dart-generated.sh` (`just flutter::generated-check`).
  `just binding::shared-js-update` copies the private RN/Tauri helper from `tools/abi/shared-js.ts`
  and generates Tauri's `guest-js/core-types.ts` from `crates/bleng-core/ts/index.ts`.
  Verify both with `just binding::shared-js-check`.
  Never hand-maintain a second copy of generated schemas or symbol anchors.
- **SwiftPM-only Apple delivery:** Never reintroduce CocoaPods (`Podfile`, `Podfile.lock`,
  `*.xcworkspace`, `flutter_bleng.podspec`, `BlengFfi.podspec`, or `dist podspec`). Keep static
  `BlengFfiNative.xcframework` headers and `module.modulemap` namespaced under
  `Headers/BlengFfiNative/` to avoid Xcode `ProcessXCFramework` collisions.
- **Execution & failure contracts:**
  - Commands are fire-and-forget. `begin_*` is a bounded submission boundary with async wait and
    independent cancel. Streams are pull cursors with bounded fail-closed backlogs.
  - Backends own native handles, callback correlation, serialized GATT I/O, and watchdogs. Native
    submission ≠ remote delivery; platform cancellation ≠ rollback; process death ≠ resource-zero.
  - Failures project from one table (`crates/bleng/src/failure.rs`) across RN, Tauri, and Flutter.
  - Keep command outcome, resource lifetime and observation delivery distinct. `Requested` records
    disconnect intent. Suppress a retained end only when its delivery is accounted for. Use
    `Bleng::shutdown_checked()` or `verify_resource_zero` on the raw receipt before owner replacement.
    An interrupted replacement cannot borrow a previous generation's successful receipt.
  - L0 `GattAccess::conflicts_with` owns the characteristic conflict matrix. L1 and L2 apply it
    independently. Only `ValueCallbackMode::IndependentSnapshots` permits reads on a stable
    subscription. Keep native FIFO, CCCD ownership, late-value fences and watchdogs intact.
  - Observe each database through `begin_discover_gatt_lane` and its retained validity signal.
    A late operation result can describe a retired session. Never reinstall it or recreate a link
    from an attribute receipt. See [the read walkthrough](docs/architecture/read-path.md).
- **Logging:** library, backend, and adapter crates emit `tracing` records and install **no**
  subscriber; applications install `tracing-subscriber`. `eprintln!` is reserved for CLI output and
  machine-parsed receipt lines (`bleng: ` prefix), never diagnostics.
- **Layered Rust test organization:**
  - **White-box unit tests (sibling `*_tests.rs` or `src/tests/`):** keep production `.rs` files
    free of inline `#[cfg(test)] mod tests { ... }` blocks. Attach white-box tests at the bottom of
    the owning module via `#[cfg(test)] #[path = "..."] mod tests;`, and place test-only `impl`
    helpers inside those test modules rather than scattering `#[cfg(test)]` methods or variants
    across production types.
  - **Black-box contract & integration tests (`<crate>/tests/*.rs`):** exercise only the crate's
    public API, wire fixtures, and cross-module scenarios (`bleng-testkit` / `FakeBackend`).

### API snapshots are the freeze's mechanical stand-in

Six reviewed snapshots live under `api-snapshots/` (`bleng-core-{rust,kotlin,swift}.txt` and
`bleng-{rust,kotlin,swift}.txt`), generated from `crates/bleng-ffi` and checked by
`just binding::snapshot-check` (with human inventory checked by
`just binding::freeze-inventory-check`).

Updating snapshots is a **reviewed act**, never a repair:

- **Allowed:** a deliberate public-API change reviewed, compiled by all consumers, and recorded in
  a report under `docs/testing/reports/`.
- **Never:** running `snapshot-update` to turn a red gate green or hide incidental refactor drift.
- Snapshot diffs must land with the causing change; re-adding a removed symbol after freeze is an
  unfreeze, not a fix.

## Research, safety and change discipline

- Use `rg` (ripgrep), not `grep`, for content searches.
- Inspect local source, tests, and docs first. Label conclusions as verified, inferred, or
  unverified. Keep scenario policy above generic helpers.
- Change code in its owning repository. Check existing owners, Just recipes, and test discovery
  before adding helpers; do not create duplicate codecs, registries, or runners.
- Preserve identity, lease, deadline, permission, error, watchdog, rollback, cleanup, and
  sealed-failure contracts. Never weaken them to make tests pass.
- **Hardware / RF safety:** a request to run managed device tests authorizes the complete requested
  workflow on the designated test devices without repeated confirmation. Run preflight, development
  signing with the configured team, candidate verification, install, launch, fixture startup,
  scene execution, evidence verification and owned cleanup using the existing recipes and fresh
  leases. Keep any authorized Android root use scoped to test-host permissions and scene IPC.
  Never run silent firmware flashes,
  adopt unknown sessions, kill foreign ADB daemons, toggle DUT radio, or close unknown Apps.
  Destructive actions require explicit scope and a fresh lease.
- Use `pixi run just <recipe>`. Ordinary runs do not install tools, accept licenses, request
  passwords, or replace SDK/Xcode. Keychain unlock, `sudo`, system consent prompts and distribution
  signing remain human-only. If a system prompt blocks one lane, preserve its evidence and continue
  independent work. Never collect credentials or bypass OS approval.

## Git, validation and documentation

- Inspect `git status` first. Preserve unrelated changes; never stash, reset, clean, commit, push,
  or create branches unless explicitly requested.
- **Git hooks (`lefthook`):** Respect `lefthook.yml` `pre-commit` and `pre-push` gates
  (`pixi run just hooks-install`). Never bypass hook failures with `--no-verify` or `LEFTHOOK=0`;
  fix the underlying issue instead.
- **Version bumps & Release Notes:** Whenever bumping `VERSION` or cutting a release (`vX.Y.Z`):
  1. Run `pixi run just package::changelog-draft <X.Y.Z>` (and inspect `git log <prev_tag>..HEAD`)
     to synthesize concise, user-facing release notes (Added / Changed / Fixed / Removed / Breaking).
  2. Prepend matching `## [<X.Y.Z>] - YYYY-MM-DD` sections to both `CHANGELOG.md` (English) and
     `CHANGELOG.zh-CN.md` (Simplified Chinese).
  3. Run `pixi run just package::bump-version <X.Y.Z>` and `pixi run just package::version-check`
     (never hand-edit version strings across manifests; keep build scripts/Gradle reading root
     `VERSION` dynamically).
  4. `just package::release` / `.github/workflows/release.yml` automatically embeds the English notes
     and collapsible Chinese `<details>` notes + `Full Changelog` link into `RELEASE.md`.
- **Bilingual documentation parity:** Keep paired English (`README.md`, `API.md`, `<topic>.md`,
  `CHANGELOG.md`) and Simplified Chinese (`README.zh-CN.md`, `API.zh.md`, `<topic>.zh-CN.md`,
  `CHANGELOG.zh-CN.md`) files synchronized whenever user-facing behavior or workflows change.
- Keep one architecture plan (`.plan/PLAN.md`), durable designs in `docs/research/`, candidate run
  facts in `docs/testing/reports/`, and consumer ownership in `tests/consumers/README.md`.
- Start with targeted checks, then combined gates (`just verify`, `just tauri::gate`,
  `just desktop::desktop-e2e`). Report exact commands and observed results; never infer current
  passes from old reports, package builds, or synthetic tests.
- For tooling, pick `test::tools` (optionally with a pytest `-k` expression) or the broader
  `test::tools-fixture` that includes nRF host tests. Avoid running overlapping suites for counts.
  Keep quiet test summaries in the conversation. Inspect the named `.work/logs/` file on failure
  or set `BLENG_VERBOSE=true` for a targeted live rerun. Preserve device-observed regressions.
- Run `pixi run just fmt` and `pixi run just lint` after code/tooling changes, and
  `pixi run just docs-check-mermaid` for Markdown changes. Authored Markdown must be UTF-8, fenced,
  conflict-free, and free of trailing whitespace.

## Evidence entry points

- Architecture plan: [`.plan/PLAN.md`](.plan/PLAN.md)
- Testing layers & ownership: [`docs/research/cross-cutting/testing-layer-responsibilities.md`](docs/research/cross-cutting/testing-layer-responsibilities.md), [`tests/README.md`](tests/README.md), [`tests/consumers/README.md`](tests/consumers/README.md)
- FFI & backend seams: [`docs/research/cross-cutting/backend-ffi-seams.md`](docs/research/cross-cutting/backend-ffi-seams.md)
- ABI freeze readiness & runbook: [`docs/research/abi-freeze/abi-freeze-readiness.md`](docs/research/abi-freeze/abi-freeze-readiness.md), [`docs/research/abi-freeze/abi-freeze-closed-loop-runbook.md`](docs/research/abi-freeze/abi-freeze-closed-loop-runbook.md)
- Platform & mobile testing guides: [`docs/testing/apple.md`](docs/testing/apple.md), [`docs/testing/desktop.md`](docs/testing/desktop.md), [`docs/testing/mobile-scene-lanes.md`](docs/testing/mobile-scene-lanes.md)
- React Native architecture & batching: [`docs/research/react-native/react-native-host-tooling-architecture.md`](docs/research/react-native/react-native-host-tooling-architecture.md), [`docs/research/react-native/ubrn-bridge.md`](docs/research/react-native/ubrn-bridge.md), [`docs/research/react-native/ios-scene-batching.md`](docs/research/react-native/ios-scene-batching.md)
- Packaging & native channels: [`docs/research/integrations/packaging.md`](docs/research/integrations/packaging.md), [`docs/research/integrations/native-package-channels.md`](docs/research/integrations/native-package-channels.md), [`docs/research/integrations/package-naming.md`](docs/research/integrations/package-naming.md)

Detailed candidate reports remain under `docs/testing/reports/`; do not duplicate their timelines here.
