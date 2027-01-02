# Changelog

English | [简体中文](CHANGELOG.zh-CN.md)

All notable changes to BLEngine are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning](https://semver.org/).

> During release packaging (`just package::release`), the matching section of this file and
> [`CHANGELOG.zh-CN.md`](CHANGELOG.zh-CN.md) are automatically assembled into GitHub Release notes
> (`dist/release/<version>/RELEASE.md`).

## [Unreleased]

## [0.8.0] - 2027-01-02

### Added

- Unified cross-platform `BlengCentral` TypeScript surface (`createBlengCentral`, `getBlengCentral`, `closeBlengCentral`, `BlengOperationError`, `BLENG_ERROR_CODES`, `BlengErrorCode`, `failureReason`, `shareLane`, `watchAdapter`, `watchEnd`, `run`, and all `Bleng*` contract types) across both `@blengine/react-native` and `@blengine/tauri`, verified by compile-time mutual assignability (`exactOptionalPropertyTypes: true` and `skipLibCheck: false`) and runtime consumer tests.
- Added `Symbol.asyncDispose` (`BlengCentral`) and `Symbol.dispose` (`BlengScan`, `BlengSubscription`, `BlengAdapterObservation`, `BlengCompanionPresence`) with `Symbol.for` fallback for Hermes and older WebViews, plus the `@blengine/react-native/react` subpath and optional `react` peer metadata.
- Added downstream integration skill [`skills/blengine/SKILL.md`](skills/blengine/SKILL.md).

### Changed

- Precompiled both `@blengine/react-native` and `@blengine/tauri` to standard ESM `dist/*.js` + `dist/*.d.ts` declarations with `"types"`-first `exports` (and zero dangling `.js.map` files), retiring raw TypeScript source distribution.
- Moved `BlengProvider` and `useBlengCentral` exclusively to `@blengine/react-native/react` so root `@blengine/react-native` has zero runtime or type dependency on `react` and matches `@blengine/tauri` 1:1 on every root export.
- Scoped `@blengine/tauri` primary exports exclusively to the unified cross-platform `BlengCentral` surface and moved low-level Tauri IPC commands (`COMMANDS`, `PLUGIN_NAME`, `checkPermissions`, `requestPermissions`, string-handle operations) to `@blengine/tauri/commands`.
- Mechanically aligned `BLENG_ERROR_CODES` and `BlengErrorCode` to the exact Rust wire codes in `crates/bleng/src/failure.rs` (`bleng.operation.*`, `bleng.not_ready.*`, `bleng.busy.*`, `bleng.dispatch_rejected.*`, `delivery.*`, `central.*`).

## [0.7.0] - 2027-01-02

### Changed

- Unified npm package IDs and GitHub Release archive filenames across platforms: renamed `@blengine/react-native-bleng` to `@blengine/react-native` (`bleng-react-native-<v>.tgz`) and `@blengine/tauri-bleng` to `@blengine/tauri` (`bleng-tauri-<v>.tgz`), aligning all release deliverables to `<product>-<platform>` naming (`BlengFfiNative-<v>.xcframework.zip`, `bleng-android-maven-<v>.tar.gz`, `bleng-react-native-<v>.tgz`, `bleng-tauri-<v>.tgz`, `flutter_bleng-<v>.tar.gz`, `bleng-desktop-<v>-macos-arm64.tar.gz`).

## [0.6.0] - 2026-12-31

### Added

- `bleng-desktop mcp` is a native Rust BLE client entry point: scan, connect, discover GATT, read and receive notifications on one lease. The `ble_*` tools default to Apple diagnostics without Python. Fake is explicit. Grant scanning independently or scope connections and reads by service; subscriptions and writes have separate grants. Upgrade the daemon, Dashboard and CLI together for wire v13 backend identification. Operations have scoped tickets, typed results and errors. `doctor` and `status` support JSON. The macOS arm64 CLI is a permanent sixth release archive with the Dashboard and MCP built in. Laboratory tools require a separate developer build. DSH, Zed and Rust client examples are included in the repository.
- Shared React Strict DOM views for the RN quickstart, RN test host and Web/Tauri workbench cover scanning, GATT, notifications, session controls and evidence. Native BLE, browser WebSocket and Tauri IPC remain separate; the browser still needs the local daemon.

### Changed

- The RF harness uses the reviewed `nrfix 0.4.0` wheel and checks both host languages against the same NDJSON contract examples. Fault scenes use a single nonpersistent link. Offline replay checks the operation, dynamic handle, connection, generation and terminal result, then rebuilds App observations from the frozen profile and raw steps. Older evidence is not rewritten.

### Fixed

- A failed terminal after accepted initialization now consistently faults the owner before the waiter can observe an ordinary operation error.
- Deferred backend batches wait for their own release. Late advertisements and stale stop callbacks no longer consume or end another scan's observations. Restored operation results respect deadlines and transport faults; cancellation has its own bounded queue budget.
- RN scene reset retains cleanup failures. RN and Tauri discard stale descriptor results after a target change. Tauri no longer offers an unavailable manual restart after shutdown and creates its exit timeout inside the runtime.
- Bound fixture event queues and report overflow explicitly. Direct Apple RF tests now cover aborting a captured ATT read and independently delayed write commands.

## [0.5.3] - 2026-12-25

### Fixed

- **Core engine, contracts, FFI & server (`bleng`, `bleng-core`, `bleng-backend-kit`, `bleng-ffi`, `bleng-wire`, `bleng-server`)**:
  - Made `EventIngressState::push` deliver sink callbacks outside the ingress state lock while `close()` waits for in-flight deliveries; enforced bounded service-UUID filters and redacted bond PINs from command/wire `Debug` output.
  - Hardened runtime reservation/publication ordering and cancellation: consolidated disconnect reservations, deferred child state events behind pending dispatch, prevented stale delivery guards from overwriting newer claims, fixed dropped-wait retry unwinding, purged dead post-disable notifications before sibling eviction, and added a publication-order regression suite.
  - Split `bleng-ffi` `Central` into `central/{state,rollback,retire}.rs` with crate-wide `#![deny(unsafe_code)]` and stronger forced-retirement/rollback barriers; split server session operation tracking into `serve/operation.rs`, enforced daemon-wide auto-connect caps, and released HTTP connection permits on WebSocket upgrade.
- **Platform backends (`backends/apple`, `backends/android`, `backends/in-memory`)**:
  - Extracted Android `SeamLifetime` (process lease, reentrant command/scan gates, ordered disposal) and split adapter/GATT handlers; serialized GATT priority/cache refresh with generation+command settlement, handled disconnect during connect races, mapped JNI security exceptions to permission errors, normalized scan MAC casing, and hardened bond token/pin and OEM-null callback paths.
  - Extracted Apple `recovery.rs`/`watchdog.rs`, hardened reentrant and external disposal plus manager recovery, made watchdog expiry retire links fail-closed with queued-work aborts, fixed GATT cache refresh with held reads, rejected malformed CBUUIDs without Objective-C exceptions, and settled disconnecting/cancelling links after panics.
  - Aligned the in-memory backend lifecycle and tests with the hardened contract behavior.
- **Integrations, frontends, CLI & quickstarts (`react-native`, `flutter`, `tauri`, `frontends`, `examples`)**:
  - RN and Flutter share bounded single-pull cursor behavior for terminal and detached events, validate write/filter byte inputs, and harden Teardown/Hot Restart barriers; Flutter detaches Dart owner finalizers in favor of plugin-owned lifecycle.
  - Tauri guest JS was split into `types`/`errors`/`codec`/`transport`/`lanes`/`watch` modules; plugin lifecycle was extracted, and scan/GATT/subscription/owner-retirement and permission paths were hardened.
  - Dashboard Tauri transport gained terminal-state draining and retired-error handling; scene-contract gained descriptor normalization helpers; desktop CLI was split into `unix_cli/*` modules with signal/shutdown handling; all three Quickstarts received lifecycle and teardown fixes.
- **Tooling, packaging security & RF automation (`tools/*`, `tests/rf-rust`, `.github/workflows`)**:
  - Hardened packaging and archive validation against symlink, traversal, hardlink and ZIP-slip attacks; verified npm/pub/Maven/SwiftPM archive interiors; added release-smoke and packaging regression coverage.
  - Reworked RF driver/evidence/session orchestration into smaller ledger and peer-hold helpers, enforced strict handoff/evidence ordering, redaction checks and lease/cleanup guards; split Layer 1 Rust RF tests into offline-contract and Apple-hardware suites.
  - Hardened bounded tool I/O capture/timeout cleanup, platform Android/iOS lease and candidate tooling, and fixed shell quoting plus workflow environment interpolation in Just recipes and CI.
  - Fixed an iOS scene-bridge `resolveSafePath` stat/lstat race that misclassified a just-created handoff `.ack` file as a dangling symlink, and made `tauri::ios-build` resolve the Apple development team from `APPLE_DEVELOPMENT_TEAM` or `blengine.local.toml`.

### Changed

- **Structural simplification & documentation**:
  - Split oversized Android, Apple, FFI, server, CLI and Tauri modules into focused files and unified contract validators; synced `api-freeze-inventory` with newly permitted error codes.
  - Rewrote `AGENTS.md`, added `AGENTS.zh-CN.md`, and documented the release runbook (bump → check → verify → tag) in packaging §6 with links from AGENTS, README and documentation indexes.

## [0.5.2] - 2026-12-24

### Fixed

- **Core Rust engine, FFI lifecycle & platform backends (`bleng`, `bleng-ffi`, `bleng-backend-kit`, `backends/apple`, `backends/android`)**:
  - Split `bleng` ingress permits into independent control, advertisement, and per-subscription notification budgets so noisy scans or flooding peers cannot starve healthy subscriptions; preserved ready operation handles across aborted `wait()` calls via `SlotState` + `DeliveryGuard`, ensured shutdown drain never skips backend disposal on publish errors, and isolated `ScanDelivery::wait_native_ended()` onto its own notification channel.
  - Hardened `crates/bleng-ffi` cross-language owner retirement and reload barriers: enforced crate-wide `#![deny(unsafe_code)]`, moved the C-ABI retention entry points (`bleng_central_{retain,retire,finalize_owner}`, 349 Apple FFI anchor symbols and Android AAR JNI audits) into unconditional `src/retention/abi.rs`, added `InFlightStart`/`InFlightShutdown` force-retire with shared `watch` disposal barriers (`ForceRetireGuard`) and bounded off-thread rollback disposal, and removed stale `LIVE_CENTRALS` entries immediately upon shutdown admission.
  - Fixed `TimerService::shutdown()` in `crates/bleng-backend-kit` so a re-entrant shutdown call from the timer thread does not discard the worker join handle before external teardown.
  - Hardened `backends/apple`: rejected oversized `WriteWithoutResponse` payloads before CoreBluetooth dispatch, guarded `cancelPeripheralConnection:` when the adapter is not `PoweredOn` (quarantining disconnected links until drain/recovery), cleared invalidated restored scan state before evaluating manager replacement, and serialized `dispose_inner()` with delegate-queue draining and re-entrancy protection.
  - Hardened `backends/android` & `BlengSeam.java` (`33` R8-kept static JNI entry points): enforced cache-only GATT characteristic lookup on active sessions, serialized legacy API < 33 writes onto `gattCallbackHandler` with cancellation claims, fenced concurrent `refreshGattCache` against discovery/I/O, queued post-invalidation discovery behind in-flight notification cleanup, added monotonic `removeBond` tokens and bounded LRU bond token watermarks, added `closeAllGatts`/`stopAnyScan`/`drainGattCallbacks` teardown before lease release, and guarded OEM null callbacks.
- **Cross-platform integrations, server, CLI, Dashboard & Quickstarts**:
  - **Flutter & React Native**: Added per-isolate Flutter Hot Restart retirement barriers across Android/iOS/macOS plugins, closed an iOS `NativeBlengBridge.mm` teardown race by entering `retireGroup_` under `tokensMutex_`, preserved explicit buffered/post-await native terminal events on owner teardown in RN and Flutter scan/subscription facades (unified under `BatchedPullCursor`), fixed Swift Release ARC deinit ordering, and fell back cleanly when `BLENG_MACOS_DYLIB` is empty in `hook/build.dart`.
  - **Tauri (`tauri-plugin-bleng` + `@blengine/tauri-bleng`)**: Added `beginStopScan` + webview reload fallback, switched Android permission caching to a 5 s TTL, resolved `BackendChoice` before Android plugin/permission setup (so `dev-fake-backend` skips OS dialogs), retired open lanes as `OwnerRetired` on shutdown, guarded `adapter_next` against missing state, and bounded `RunEvent::Exit` shutdown waits.
  - **Server, CLI, Dashboard & Quickstarts (`bleng-server`, `bleng-desktop`, `frontends/dashboard`, `examples/*`)**: Enforced `BoundedHttpStream` deadlines across HTTP write/flush/shutdown to prevent slow-reader permit exhaustion, broke `Arc<Daemon>` reference cycles on dropped server futures, preserved client grace leases on abrupt channel closes and capacity reconnects, unlinked HTTP token files on shutdown, skipped `--no-socket` default token clobbering, validated CLI `scan` options before opening Bluetooth, validated Dashboard WS tokens and all `ServerFrame` variants recursively with prototype-safe lookups, and fixed scan/connect/subscription teardown races across all three Quickstart examples (and aligned `examples/flutter-bleng-quickstart` to `flutter: '>=3.44.0'`).
- **Packaging security, CI/Release & RF tooling (`tools/packaging`, `tools/rf`, `tools/platform`, `.github/workflows`)**:
  - Repacked `@blengine/react-native-bleng` and `@blengine/tauri-bleng` npm archives to include root `LICENSE` (verified by `verify_npm`), banned `.kotlin` caches from pub archives, verified exact per-slice `_uniffi_`/`_ffi_` header parity and retention symbols in `apple_uniffi.py`, hardened symlink/traversal/ZIP64/stale-lease checks across packaging and platform tooling, and added Apple FFI anchor and checked-in binding `SHA256SUMS` verification to CI and Release workflows.
  - Hardened mobile RF session orchestration and offline verification (`tools/rf/{evidence,ios_runner,managed_native}.py`, `tools/platform/{ios,android}/candidate.py`) with strict ordered `host_actions`, recursive raw-identifier redaction checks, bounded `Info.plist` reads, pre-copytree `.app` fingerprinting, foreign bundle process isolation, and live per-scene identity checkpoints.

### Changed

- **Cross-platform conditional compilation & crate hygiene**:
  - Consolidated scattered platform `#[cfg]` gates into single platform seams across `crates/bleng-ffi` (`retention/abi.rs`), `crates/bleng-server` (`serve/{transport,unix}.rs`, abort-on-drop session writers, tracked cancellation tasks), `examples/desktop/cli` (`signal.rs` + `unix_cli.rs`, restoring non-Unix compilation and `--stdio`/`--no-socket --http` serving), `backends/apple/src/restore.rs`, and `integrations/tauri-plugin-bleng` (`platform` seam); unified `bleng` bounded event buffering, zero-clone notification payload delivery, and single-dispatch lane routing with zero public ABI changes.
- **Recipe unification & documentation alignment**:
  - Unified Layer 1 and Layer 2 RF recipes under `just/rf/mod.just`, retired legacy `mutagen` helpers and obsolete recipes, and aligned 28 live English and Simplified Chinese testing, ABI-freeze, integration, API, and Quickstart documents with the current single-protocol architecture (`BlengSeam` 33/33, wire `v12`, 47 Tauri commands, SwiftPM-only Apple delivery).

## [0.5.1] - 2026-12-23

### Fixed

- **Core engine, FFI & platform backends (`bleng`, `bleng-ffi`, `backends/android`, `examples/desktop/cli`)**:
  - Fixed Path-B reordered disconnect errors (`CommandCompleted(Err)` arriving before `ConnectionStateChanged(Some(cmd), Err)`) in `crates/bleng`: preserved `last_failed_disconnect` provenance across pre-dispatch child buffering (`gatt` / `io` / `subscriptions` / retry `disconnect`), sibling waiter settlement (`WaiterError::Disconnected`), rejected-child replay classification, and `ConnectionLane` `ConnectionEndReason::Requested` attribution while keeping unsolicited drops `Unrequested`; broadened `has_earlier_subscription_terminal` to avoid spurious `ValueOverflow`.
  - Dropped the upgraded `Arc<Bleng>` before `.await` inside `crates/bleng-ffi` `pull_observation` so dropping `Central` immediately settles pending adapter observations with `OwnerClosed`.
  - Synchronized Android pairing PIN staging under `BOND_PIN_LOCK` with process-monotonic `latestBondTokens` in `BlengSeam.java`, tightened `latest >= token` in `createBond`, stopped `clearAllPendingPins()` (`unwatchBonds`) from erasing high-water tombstones, and emitted `clear_pending_pin` for drained `Create` bonds during `AndroidBackend::dispose_inner()`.
  - Fixed `examples/desktop/cli` `Session::exchange` and `resolve_peer` timeout overflow validation prior to frame dispatch, ignored non-terminal `ConnectionEnded` / `StopRequested` frames in subscription/expect loops, and raised `resolve_peer` `ScanStop` drain budget.
- **Frontends & mobile consumer hosts (`frontends/dashboard`, Tauri, React Native, Flutter)**:
  - Fixed `tests/consumers/flutter-bleng` `WorkbenchController` async fencing and settlement order: added `_disposed`, `_runEpoch`, `_ledgerGen`, and `_ActionRef` so `disconnect-wait` settles even when `awaitEnd` wins the race, stale `connectSelected` / `queryDevices` / `adoptPlatformId` completions across `startScan` resets cannot clobber active runs, and `dispose()` while pending never throws.
  - Detached prior/abandoned scan and subscription lanes in `frontends/dashboard` (`tauri.ts`, `sceneHarness/controller.ts`), narrowed `platformAdopt` error attribution in `useDaemon.ts`, switched `examples/tauri-quickstart` to `watchEnd`, fixed Tauri `scene.rs` IIFE & compound `background`+`activate` JS eval return shape, replaced `AtomicBool` with monotonic `AtomicU64` in `tests/consumers/tauri-bleng/src/lib.rs`, guarded Android `MainActivity.onStop()` keep-alive start, and serialized Darwin notification callbacks in `NativeProcessIdentity.swift`.
- **RF harness, peripheral controller & packaging security (`tools/rf`, `tools/packaging`, `tests/peripherals/nrf52840`)**:
  - Replaced hardcoded `MAX_SCENE_SECONDS` with platform session caps in `tools/rf/managed_native.py`, split scene-boundary checkpoints from per-handoff authority checks, preserved `.absolute()` paths so symlink rejection guards remain effective, enforced strict integer checks and mandatory `host_actions` in `tools/rf/evidence.py`, published failed `result.json` before raising on nonzero Tauri shutdown resources in `inproc_driver.py`, and propagated fatal `BaseException` cleanup errors via `BaseExceptionGroup` in `probe.py`.
  - Hardened `tests/peripherals/nrf52840/nrfix_controller.py` (`_connected` reset, response queue draining, `resolve_fault` ACK consumption, `BaseException` child-process cleanup across `stdin.write` and `wait`) and deferred `pyserial` import inside `inventory.py::enumerate_serial_ports()`.
  - Hardened `tools/packaging/{dist,android_audit,fingerprint}.py`: rejected symlinks and traversal (including `"."`) across `_safe_child`, `check_tree`, `_copy_pub_entry`, `_deterministic_tarball`, `_deterministic_zip`, `verify_{npm,pub,maven,swiftpm}`, `_write_release`, and `audit_maven`; caught `PackageError` inside `stale_release`; and added `tools/packaging/release_assets.py` to `PROFILE_INPUTS["apple-bleng"]`.

### Changed

- **Structural simplification, SSOT consolidation & acyclic tooling DAG**:
  - Updated the pinned pure-Rust PyO3 `abi3` fixture wheel to **`nrfix 0.3.1`**.
  - Centralized L0 input validators (`validate_timeout_ms`, `validate_mtu`, `validate_phy_preference`) in `bleng-core`, shared `att_error_category` in `bleng-backend-kit`, shared `formatAdvertisementSummary` in `frontends/scene-contract/scanFilter.ts`, unified `SHUTDOWN_RESOURCE_KEYS` / `is_zero_shutdown_resources` in `tools/scenes/receipts.py`, collapsed 12 Flutter async handlers onto `_runTwoPhase`, and dropped unused `async-trait`/`getset` dependencies and `backends/apple/src/lease.rs`.
  - Removed 8 dead Python tooling modules and retired DUT radio-toggle methods from `tools/platform/android/state_control.py`, and eliminated all 7 hidden circular/upward lazy imports by extracting `tools/rf/spec.py` and `tools/packaging/android_audit.py` (enforced by `tools/tests/test_layout.py`).

## [0.5.0] - 2026-12-22

### Added

- **Full-stack BLE connection PHY query & negotiation API (L0–L3, `BLENG_CONTRACT_VERSION` `8 → 9`,
  `PROTOCOL_VERSION` `11 → 12`)**:
  - **L0 (`bleng-core`) & L2 (`bleng`)**: Added `BlePhy` (`Le1m`, `Le2m`, `LeCoded`),
    `CodedPhyOption` (`NoPreferred`, `S2`, `S8`), `PhyMask`, `PhyPreference`, `PhyInfo`, dual-mode
    `PhyCommand` / `BleCommand::Phy`, `BleEvent::PhyRead`, `OperationKind::Phy`, `PhyOperation`,
    `Bleng::begin_query_phy`, and `Bleng::begin_request_phy` on the serialized link I/O lane
    (`IoKind::Phy`).
  - **L1 backends**: Added Android `BluetoothGatt.readPhy()` / `setPreferredPhy()` support behind
    `BlengSeam.java` (`30/30` R8-guarded JNI methods) with isolated `IoKey::{PhyRead, PhyUpdate}`
    and unsolicited `onPhyUpdate` filtering; Apple CoreBluetooth honestly rejects both with typed
    `CommandDispatchError::NotSupported`; `bleng-backend-in-memory` tracks per-link TX/RX PHY.
  - **L3 integrations, CLI, Dashboard & mobile RF**: Added `CentralPhy` (`bleng-ffi`),
    `ClientRequest::{QueryPhy, RequestPhy}` / `ServerFrame::Phy` (`bleng-wire` / `bleng-server`),
    `bleng-desktop phy [--request 1m|2m|coded-s2|coded-s8]`, Tauri `begin_query_phy` /
    `begin_request_phy` (47 commands), React Native & Flutter `beginQueryPhy` / `beginRequestPhy`
    with synchronized `validatePhyPreference` input guards, regenerated `ubrn` / `uniffi-dart` /
    Apple C anchors (`348` symbols) / 6 reviewed `api-snapshots/` / `abi-freeze-inventory.md`, and
    wired LE 2M PHY query/request verification into the shared mobile `link-facts` scene (42-field
    `run-status`) across React Native, Flutter, and Tauri as well as the desktop `tests/scenes/link-facts.json`
    Tauri/Playwright scene.
- **Two-layer RF testing architecture — Layer 1 direct Rust RF harness (`tests/rf-rust`, `bleng-rf-rust`)**:
  Added a Tokio-native, profile-driven Rust RF test crate speaking solely the canonical full-duplex
  `nrfix gatt` COBS + CRC-32 protocol with role-based handle resolution from live board
  `Hello.handles`, zero-dependency `blengine.local.toml` DK-A/DK-B auto-discovery, and clean `Drop`
  `finish` handshake:
  - `just test::rf-rust` runs **18 offline `FakeBackend` contract scenes** aligned with
    `tools/scenes/catalog.py` covering profile loading, `blengine.local.toml` discovery, scan &
    negative service filtering, GATT & descriptor I/O, notifications/indications,
    `IndependentSnapshots` vs `Exclusive` conflict matrix, stale GATT session invalidation,
    pending-connect & held-read cancellation + lane recovery, connect refusal, `auto_connect`,
    passive disconnect, multi-link peer loss, `adopt_platform` reconnect without scan,
    MTU/RSSI/priority/cache-refresh/bonds, canonical `nrfix gatt` schema & burst PRNG verification,
    and `shutdown_checked()` resource-zero cleanup.
  - `just test::rf-rust-apple` (`--features apple-backend`) runs **21 live macOS CoreBluetooth +
    nRF52840 DK-A/DK-B RF scenes** covering basic I/O + write reject, write commit + read reject,
    CCC enable/disable reject, notify/indicate streams, concurrent read during active subscription,
    descriptor I/O + link facts, held-read cancel (`NotCancellable` + `ResolveFault`) & lane
    recovery, queued-read cancel behind held read (`CancelOutcome::Requested`), 5 s Apple I/O
    watchdog retirement on held reads, mid-IO peripheral disconnect (`disconnect_on_capture`) &
    `AbortFault`, Service Changed GATT invalidation & rediscovery (add/remove dynamic service),
    LE 2M PHY negotiation + large-MTU read/write/notify + 16-packet `WriteWithoutResponse` flow,
    standing `auto_connect` on advertising resume, non-connectable advertising + cancel connect,
    `adopt_platform` reconnect without scan, lease renewal + burst cancellation, passive disconnect
    recovery, repeated recovery cycles, dual-DK peer loss, 32-packet hardware burst throughput/
    integrity, and dynamic advertising + GATT mutation.
- **Layer 2 shared single-protocol controller & profile loader
  (`tests/peripherals/nrf52840/nrfix_controller.py`,
  `tests/peripherals/nrf52840/fixture_profile.py`)**: Extracted the canonical full-duplex `nrfix gatt` NDJSON
  controller (`NrfixGattController` / `NativeGattOwner`, covering `arm-fault`, `resolve-fault`,
  `publish`, `end-link`, `renew-lease`, `update-advertising`, `mutate-gatt`, and clean `finish`)
  and a pure-Rust PyO3-ready profile loader (`load_slot_profile` / `load_profile_view`) shared
  across desktop and RF orchestrators, backed by dedicated unit tests in
  `tools/tests/rf/test_nrfix_controller.py`.

### Changed

- **Pure-Rust PyO3 `nrfix` wheel cutover & unified single-protocol mobile RF evidence chain**:
  - Replaced the legacy pure-Python `nrfix-0.2.0-py3-none-any.whl` and `nrftest-0.2.0-py3-none-any.whl`
    wheels with the pure-Rust PyO3 `abi3` wheel (`nrfix-0.3.0-cp312-abi3-macosx_11_0_arm64.whl`
    pinned under `[target.osx-arm64.pypi-dependencies]` in `pixi.toml`). Zero production Python
    modules in `blengine` now import legacy `nrfix.btp`, `nrfix.fixture`, `nrfix.profile`, or
    `nrfix.resource_lease`.
  - Unified `tools/rf/driver.py`, `tools/rf/targets.py`, `tools/rf/managed_native.py`,
    `tools/rf/probe.py`, `tools/rf/ios_runner.py`, `tools/rf/android_runner.py`, and
    `tools/rf/evidence.py` onto the single-protocol `nrfix gatt` + `nrfix inspect` controller and
    schema-v2 sealed evidence chain (`bundle.json` per scene + `session.json` per batched sequence
    with preflight/postflight idle checks, SHA-256 artifact pins, fault terminal verification, and
    hashed device identifiers).
  - Deleted 25 retired BTP / DirectFixture / P0–P5 migration modules (`tools/rf/{runner,fixture,
    fault_evidence,peer_hold,probe_fixture,probe_service_changed,probe_subscribed,manual_bonding,
    apple_watchdog,candidate_replay,candidate_apple,candidate_compare,native_apple,native_compare,
    native_boundary,native_binding,native_advertising,native_reconnect,native_recovery,native_dual,
    native_mobile,verify_native_mobile,managed_evidence}.py`, `tests/peripherals/nrf52840/support/
    {hold_fixture,session_receipts}.py`) and their obsolete test suites, plus retired
    `manual-bonding` and `apple-watchdog` recipes.
- **Single-protocol desktop slim-down, `bleak` removal & readiness alignment**: Narrowed desktop
  Python RF to the thin UI/WebView/WebSocket smoke (`tools/desktop/native_basic.py` + trimmed
  `tools/desktop/scene_host.py`), retiring the 5 duplicate desktop Python BLE fault/subscription/
  recovery/dual-peer runners (`tools/desktop/{native_faults,native_subscription,native_recovery,
  native_two_peers,native_peer_loss}.py`), 9 orphaned `tests/scenes/radio-*.json` plans, thin
  re-export shims (`tools/desktop/native_fixture.py`, `tools/rf/android_runner.py`), and redundant
  Just recipes in favor of the 16-scene Layer 1 Rust RF suite (`tests/rf-rust`); removed the
  legacy third-party `bleak` dependency from `pixi.toml` along with `tools/rf/{scan_ble,
  verify_fixture}.py`; and deleted the 1,848 lines of orphaned legacy file-marker Apple RF tests
  (`backends/apple/tests/{rf_gatt,rf_scan,rf_timeout}.rs` + `common/`). Upgraded
  `tests/peripherals/nrf52840/native_readiness.py` to speak canonical single-protocol
  `nrfix gatt` / `nrfix inspect`, retired the broken `nrf52840-attestation` (`nrfix.fixture.capture`)
  recipe, and prepared `tools/rf/check_profiles.py` for pure-Rust PyO3 `nrfix.load_profile` with
  BLEngine-owned slot identity drift checks.
- **Cleaner BLEngine / `nrfix` fixture boundary**: Extracted Central-only desktop scene host helpers
  into `tools/desktop/scene_host.py`, shared native digest/document helpers into
  `tools/rf/native_codec.py`, and multi-DK local endpoint validation into
  `tests/peripherals/nrf52840/device_config.py`, removing legacy DirectFixture desktop runners
  (`tools/desktop/faults.py`, `tools/desktop/peer_loss.py`) and decoupling active native RF runners
  from retired migration scaffolding.

### Removed

- **Retired DirectFixture / legacy BTP wrappers, migration experiments & dead handoff markers**:
  Deleted `tests/peripherals/nrf52840/{direct_fixture,provider,multi_fixture,multi_fixture_peer_loss,desktop_fault,desktop_ccc_fault,candidate_peer}.py`,
  retired P0–P5 migration/comparison runners (`tools/rf/{candidate_stream,mobile_compare,native_ack,native_change,native_retirement,native_stream,probe_ios_loss,probe_ios_restore,pyo3_apple,pyo3_held,pyo3_worker}.py`),
  their 23 obsolete test suites, the duplicate `tests/rf-rust/src/wire_fixture.rs` adapter, and
  unreferenced `peer-withdraw` / `peer-return` handoff markers from `tests/scenes/spec/handoffs.json`.
  Aligned `tests/peripherals/nrf52840/inventory.py` with the pure-Rust `nrfix._native.dk_inventory()` schema.
- **P7 Zephyr fixture backend retirement**: Retired `--fixture-backend zephyr-v2` and
  `--reference-only` from `python -m tools.rf`, and removed the legacy manual Zephyr/DirectFixture
  Just recipes (`desktop::apple-fixture`, `tauri::radio-fixture*`, `tauri::apple-radio-scenes`,
  `tauri::apple-scene-coordinated`, `tauri::apple-peer-loss`, `peripheral::nrf52840-zephyr-readiness`,
  `peripheral::nrf52840-direct-*`, `peripheral::nrf52840-{doctor,ready,status,stop,desktop-session}`).
  All active mobile and macOS desktop/Tauri RF commands route exclusively to the pinned Rust/Embassy
  `nrfix` native fixture (`--fixture-backend native`).

## [0.4.0] - 2026-12-21

### Changed

- **Streamlined five-archive GitHub Release layout**: Releases now export five archives
  (`react-native-bleng-<version>.tgz`, `tauri-bleng-<version>.tgz`, `flutter_bleng-<version>.tar.gz`,
  `bleng-android-maven-<version>.tar.gz`, and `BlengFfiNative-<version>.xcframework.zip`) plus
  `SHA256SUMS` and `release.json`. The npm filenames drop the `blengine-` prefix; package IDs are
  unchanged.
- **Self-contained Tauri guest**: `@blengine/tauri-bleng` now bundles its own generated types
  (`guest-js/core-types.ts`). Remove any separate `@blengine/bleng-core` tarball or package manager
  override and pair with `tauri-plugin-bleng` from the matching tag or checkout.
- **Lean shared mobile binaries**: React Native and Flutter share the Apple XCFramework ZIP and the
  lean `dev.blengine:bleng` Android AAR. The AAR no longer pulls in JNA or Kotlin coroutines; the
  full SwiftPM project and generated Kotlin bindings remain internal test inputs only.
- **Rust/Embassy native RF fixture cutover**: Production RF commands (`tools.rf`, ABI freeze
  closed-loop device steps, and public macOS desktop/Tauri RF lanes) now route explicitly to the
  pinned Rust/Embassy `nrfix` native fixture (`--fixture-backend native`), with legacy `zephyr-v2`
  restricted to explicit `--reference-only` historical replay.
- **Pinned native wheel admission**: `tools/fixture_runtime.py` verifies SHA-256-pinned `nrfix`
  wheels including per-platform `cp312-abi3` native wheels with host OS/architecture and macOS
  Mach-O CPU checks. Mobile fault replay requires the matching fixture runtime, firmware ticket,
  terminal status, and App receipt; use historical inventory mode for older records.

### Fixed

- Aligned native RF runner `connected` event validation (`expect_connected`) across stream, mobile,
  dual-DK, Service Changed, and PyO3 runners with the `nrfix gatt` `binding_sha256` event schema.
- Hardened native desktop peer-loss, indication, custom ATT reject code, and recovery coordination
  with explicit snapshot chaining and verified idle cleanup.

## [0.3.0] - 2026-12-15

### Upgrade notes

- **Upgrade the bindings and native binaries together.** GATT invalidation adds native symbols.
  React Native and Flutter release archives now pin the Apple XCFramework URL and checksum.
  The XCFramework adds macOS 12+ support (arm64 and x86_64). Flutter macOS links it statically,
  just like iOS. If an incremental build still bundles `bleng_ffi.framework` or `libbleng_ffi.dylib`,
  clean the app build and rebuild.
- **Upgrade the desktop daemon and client together.** Protocol 11 rejects older peers. Pass the
  same `requestId` to `connect` and `cancel` to target a specific connection attempt. Notification
  values now carry `subscription`. On `gattInvalidated`, discard the services and attributes for
  the matching `connection` and `session`. The link may still be live.
- **Drain scan results promptly.** The native scan queue now holds 64 advertisements, down from
  256. The 256 KiB byte limit still applies. Overflow ends observation. If the native scan is
  still running, stop it explicitly before starting another.

### Added

- React Native and Flutter add `session.awaitInvalidated()`. Tauri adds
  `awaitGattInvalidated(connection, session)`. Both detect a stale GATT database without a
  notification subscription. Retry a timed-out wait on the same session. After invalidation,
  rediscover services on a live link and explicitly resubscribe. Custom Tauri ACLs need
  `bleng:allow-gatt-invalidated` for this call. The default and read-only sets include it.
- Android 13+ supports reads on a characteristic with a stable subscription. Apple and Android
  API 31–32 require exclusive access. During notification enable or disable, all platforms reject
  reads on that characteristic and allow writes to queue.

### Changed

- Android `reportDelayMs` now accepts the full unsigned 32-bit range. The previous cap was 5,000 ms.
  Tauri starts the scan timer when the engine confirms startup. Delaying `waitUntilStarted()`
  no longer extends a timed scan.
- React Native and Tauri validate numeric scan options before native calls. React Native also
  checks MTU values before conversion. Flutter rejects fractional-millisecond timeouts with
  `invalid_timeout`.

### Fixed

- Apple can replace the CoreBluetooth manager after adapter loss when safe. Reacquire the peer,
  reconnect and resubscribe explicitly. If the OS retains the old manager, a new owner may be needed.
- After disabling notifications on Apple, reads on the same native characteristic stay blocked
  to prevent late values from satisfying a read. If rediscovery reuses that object, reconnect
  and discover again.
- Android handles observed loss of scan and connect permissions separately while Bluetooth is on.
  Notification cleanup blocks further native I/O only on the affected link.
- Overlapping pulls on the same scan or notification cursor report `delivery.pull_busy` without
  detaching the first reader. Flutter pauses new pulls and idle retries when a stream is paused.

### For contributors

- Rename `blehub.local.toml` to `blengine.local.toml`, migrate overrides to `BLENG_` and set a
  profile for each DK. RF tests now use the pinned `nrftest` direct BTP runtime. AutoPTS and
  `socat` are no longer required.
- The new maintainer guide traces a GATT read through the engine. Shared facade tests cover all
  three integrations. Release checks build the packed SwiftPM tree and exercise the final npm
  archives in isolated consumers.

## [0.2.1] - 2026-12-11

### Added

- **Flutter SwiftPM support (iOS & macOS)**: Added `ios/flutter_bleng/Package.swift` and
  `macos/flutter_bleng/Package.swift` (Flutter `>= 3.44.0`) with a mechanically generated
  `CBlengFfiAnchor` C symbol table so all 336 Dart FFI and lifecycle retention symbols survive
  static linking and Release `DEAD_CODE_STRIPPING = YES` without `-force_load` or SwiftPM
  `unsafeFlags`.
- **SwiftPM Apple packaging (`dist swiftpm`)**: Added `just package::flutter-spm-manifest` alongside
  `just package::rn-spm-manifest` to render release-ready `.binaryTarget(url:, checksum:)` manifests
  pointing at `BlengFfiNative-<version>.xcframework.zip`.

### Changed

- **React Native 0.89.0 + SwiftPM**: Upgraded `@blengine/react-native-bleng`, quickstart, and the
  formal iOS consumer host to React Native `0.89.0` (`@react-native/community-cli-plugin@0.89.0`,
  `@react-native-community/cli@21.1.2`) and migrated the formal iOS host to RN 0.89 SwiftPM
  autolinking (`BleHubBlengHost.xcodeproj` + `ReactNativeSPM`).
- **Unified Apple staging**: Namespaced static-library XCFramework headers under
  `Headers/BlengFfiNative/` to prevent Xcode `ProcessXCFramework` modulemap collisions with
  `ReactNativeHeaders.xcframework`, and staged `BlengFfiNative.xcframework` directly from
  `.work/staged/apple-bleng` for both React Native and Flutter.
- **Release pipeline**: Replaced `dist podspec` with `dist swiftpm` in `tools/packaging/dist.py`,
  `just/package/mod.just`, and `.github/workflows/release.yml`.

### Removed

- Retired CocoaPods across Flutter (`ios/flutter_bleng.podspec`, `macos/flutter_bleng.podspec`,
  `Podfile`, `Runner.xcworkspace`) and React Native host tooling (`Podfile`, `Podfile.lock`,
  `Gemfile`, `ios_pod_*.{py,rb}`, `BlengFfi.podspec`, `.work/staged/apple-bleng-react-native`).
  `integrations/react-native-bleng/BlengReactNative.podspec` is reduced to a 14-line discovery stub
  solely for `@react-native-community/cli-config-apple@21.x` autolinking discovery.

## [0.2.0] - 2026-12-10

### Added

- **Developer gate hooks (`lefthook`)**: Added `lefthook.yml` with parallel `pre-commit` checks
  (Rust/Python/Just formatting, Ruff lint, Mermaid validation, version sync, API parity, ABI freeze
  inventory) and `pre-push` checks (full lint + 6-file ABI snapshot verification).
- **Single-source version sync**: Derived build-script and Gradle publication versions dynamically
  from the root `VERSION` file (`android_aar.py`, `stage_apple.py`, `build.gradle.kts`, host
  `build.gradle`), guarded by `just package::version-check` in CI and Release workflows.

### Changed

- **Cross-platform API unification (RN / Tauri / Flutter)**:
  - **React Native**: Flattened `UbrnCentral` + `CentralFacade` into `CentralOwner`, converted
    zero-arg getters to readonly properties, moved public types into `src/types/`, unified `close()`
    on `Promise<void>` + `isClosed`, added `events()` `AsyncIterable` on all pull lanes, and aligned
    closed-owner refusals on `central.closed` / `bridge_failure`.
  - **Tauri**: Aligned `DEFAULT_TIMEOUT_MS` to `10_000` ms, renamed `adopt_platform` to
    `begin_adopt_platform`, unwrapped `CancelOutcome` on cancel helpers, aligned discriminated
    `BondProgress`, `Subscription.cancelEnable()`, `ScanLane.isScanning`, `events()`,
    `isBlengError`/`isBlengTimeout`, and default `beginSubscription` mode (`platformDefault`).
  - **Flutter**: Aligned `beginAdoptPlatform`, `Subscription.cancelEnable()`, sealed
    `BlengBondProgress`, `central.closed` / `bridge_failure`, and `10 s` default timeout.

### Fixed

- **Tauri connection teardown race**: Eliminated a `connection_end`/subscription race condition and
  stabilized the `submission_cap` CI test pacing.
- **Pre-push sccache race**: Serialized Rust lint and ABI snapshot jobs in `lefthook.yml` `pre-push`.

### Removed

- Removed legacy Nitro bridge artifacts (`BlengObject`, `FacadeObject`, `BlengCloseResult`,
  `src/pending.ts`, `src/create-central.ts`, `BLEHUB_NITRO_RUNTIME`) across code, tests, and docs.

## [0.1.1] - 2026-12-08

### Changed

- **Idiomatic 3-surface API polish**:
  - **Flutter (`flutter_bleng`)**: Unified errors on `BlengOperationException`, collapsed single-shot
    operations into generic `BlengOperation<T>`, adopted Dart 3 sealed event classes + `.events()`
    `Stream` views, `Duration` timeouts, `BlengScanOptions`/`BlengServiceData`, and removed
    redundant `BlengCentral.initialize()`.
  - **Tauri (`@blengine/tauri-bleng`)**: Switched errors to `BlengError` (`extends Error`), unified
    binary payloads on `Uint8Array`, returned `CompanionPresenceLane` from
    `beginCompanionPresence()`, and added `run(capability, { timeoutMs, signal })`.
  - **React Native (`@blengine/react-native-bleng`)**: Unified binary payloads on `Uint8Array`, made
    `beginScan()` options optional, made `watchAdapter`/`watchEnd` synchronous, and detached the
    underlying lane on `shareLane().close()`.
- **Structured version bumper**: Added `tools/packaging/bump_version.py` (`just package::bump-version`)
  and `just package::version-check` to structurally update manifests and lockfiles without touching
  third-party dependency versions.

### Fixed

- Restored third-party dependency versions in the RN host `package-lock.json` and added lockfile
  version parity assertions in `tools/tests/packaging/test_versions.py`.
- Fixed CI determinism on clean checkouts (empty dashboard asset table clippy warning, run-window
  mtime tie-break, macOS-only recipe test guard, and Tauri `MockRuntime` tests on macOS).

## [0.1.0] - 2026-12-07

### Added

- **Initial cross-platform release** over the 4-layer Rust BLE architecture (`L0 bleng-core` +
  `bleng-backend-kit`, `L1 backends/{apple,android,in-memory}`, `L2 bleng`, `L3 bleng-ffi` +
  `bleng-wire` + `bleng-server`):
  - **React Native (`@blengine/react-native-bleng`)**: Unified `ubrn` JSI bridge over `bleng-ffi` on
    iOS and Android.
  - **Flutter (`flutter_bleng`)**: Direct `dart:ffi` plugin (`VIDLG/uniffi-dart` + `hook/build.dart`)
    across Android, iOS, and macOS with thin lifecycle plugins.
  - **Tauri 2 (`tauri-plugin-bleng` + `@blengine/tauri-bleng`)**: Direct Rust integration for macOS,
    iOS, and Android.
  - **Desktop CLI / Daemon & Dashboard**: `bleng-desktop` CLI/daemon and shared React dashboard.
- **Automated CI, Release & Pages**: Multi-platform GitHub Actions CI, tagged GitHub Release
  packaging (`npm` tarballs, `flutter_bleng` pub archive, `dev.blengine:bleng` Android AAR Maven
  repo, `BlengFfi` Apple XCFramework, `SHA256SUMS`), and bilingual EN/zh-CN GitHub Pages site.
- **Bilingual documentation**: Paired English and Simplified Chinese READMEs, API references,
  architecture Mermaid diagrams, and testing runbooks across the repository.
