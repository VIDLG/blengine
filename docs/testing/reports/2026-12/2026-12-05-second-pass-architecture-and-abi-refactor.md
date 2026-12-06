# Second-Pass Architecture, Platform-Honesty, and ABI Refactor Report

- **Date:** 2026-12-05
- **Scope:** Full-stack P0 + P1 + P2 refactor across L0 (`bleng-core`, `bleng-backend-kit`), L1 (`backends/apple`, `backends/android`, `backends/in-memory`), L2 (`bleng`), L3 (`bleng-ffi`, `bleng-wire`, `bleng-server`, `examples/desktop/cli`), React Native (`integrations/react-native-bleng`, `tools/ubrn`), Tauri (`integrations/tauri-plugin-bleng`, `frontends/dashboard`), and consumer/tooling alignment.
- **Authorization:** User explicitly authorized Option 3 (full P0 + P1 + P2 refactor, aggressive `bleng-ffi` ABI slimming, reviewed `api-snapshots/` regeneration, honest platform capabilities, and de-hardcoding).
- **ABI status:** Remains **unfrozen** (snapshots updated as a reviewed breaking refactor; host-verified only).

## 1. Summary of Changes

### 1.1 P0 Code Regressions and Race/Leak Fixes

- **`crates/bleng-server`:**
  - Atomically finalized scan teardown in `complete_scan_locked` (clearing active scan, `lease.owner`, and `observing`, and emitting `ScanDone` together).
  - Replaced plain `AtomicBool` close signaling with `CloseFlag` (`AtomicBool` + `tokio::sync::Notify`) to prevent lost wakeups.
- **`integrations/tauri-plugin-bleng/src/host.rs`:**
  - `install_link` now preserves `HostState.subscriptions` across link teardown so buffered notification values and `Ended(ConnectionClosed)` drain cleanly to consumers.
- **`crates/bleng`:**
  - `select!` timeout arm respects `completed_before_close` so a completed submission never races into `TimedOut`.
  - `ScanDelivery` tracks `native_ended`, supports batched reads (`next_events(max)`), and exposes `is_ended()`.
  - Gated `route.is_invalidated()` cleanup on `result.is_err()`; added `DisconnectReservation::should_buffer_event`; fixed `DeliveryBusy` error wording.
- **`backends/apple`:**
  - Held `Arc<ProcessLease>` across unlocked `CBCentralManager` creation and captured `deferred_init_state` so early delegate callbacks during init are not lost.
  - `begin_discovery` rejects concurrent discovery while `orphan_discovery` / `orphan` is active; `active_resource_counts` includes `orphan_discovery`.
  - `connect` supersedes `CancellingConnect`; `clear_invalidated_peripherals` runs only on `Resetting | Unsupported`; `retain_peripheral` drops evicted `CBPeripheral` handles outside the mutex.
- **`backends/android` & `BlengSeam.java`:**
  - `discover_gatt` rejects when `orphan_discovery` / `orphan` is active and clears state on synchronous start failure; `active_resource_counts` includes `orphan_discovery`.
  - `startScan` assigns scanner/callback state before starting and rolls back cleanly on exception.
  - Guarded GATT topology cache updates with `topologyGenerations` + `TOPOLOGY_CACHE_LOCK` to prevent stale topology overwrite across reconnects.

### 1.2 L0 / L1 / L2 Architecture and Platform Honesty

- **Removed zero-implementation stub commands** (`SetAdapterEnabled`, `AssociateCompanionDevice`, `MAX_COMPANION_PROFILE_BYTES`, `OperationKind::{SetAdapterEnabled, AssociateCompanion}`) across L0–L3, Tauri, RN, Dashboard, CLI, and retired the permanently-refused `adapter-control` scene (shared managed sequence: 21 scenes, gate: 20).
- **Implemented real platform capabilities:**
  - **Apple:** Mapped `CBManagerState::Resetting` to new `AdapterState::Resetting` across L0, `bleng`, `bleng-ffi`, `bleng-wire`, Tauri, RN, and Dashboard.
  - **Android:** Implemented real `BluetoothAdapter.ACTION_STATE_CHANGED` broadcast observer (`watchAdapter` / `unwatchAdapter` / `nativeAdapterStateChanged` → `on_adapter_state_changed`) and real `BluetoothDevice.ACTION_PAIRING_REQUEST` PIN delivery (`createBond(Context, String, byte[])` + `pendingPins` + `setPin`) in `BlengSeam.java` and `backends/android`.
- **Shared backend infrastructure (`crates/bleng-backend-kit`):**
  - Added 256-slot `CompletedHistory` ring buffer and `notifications::{validate_write_type, select_notification_mode}` helpers, adopted by both `backends/apple` and `backends/android`.
- **Unified L0 UniFFI DTOs (`crates/bleng-core`):**
  - Derived `uniffi` directly on `ConnectionEndReason`, `NotificationEndReason`, `ScanOptions`, and `ManufacturerDataFilter`; fixed `NotificationEndReason::Disabled` wire tag to `"disabled"`; regenerated `crates/bleng-core/ts/index.ts`.

### 1.3 `bleng-ffi` ABI Slimming, Multi-Slot Retention, and Reviewed Snapshots

- **Unified error channel:** Replaced 30+ `Option`-soup result structs (`*View`, `*Result`) with `BlengFfiError::Operation { failure: OperationFailure }`; submission `wait`/`cancel` methods return domain values or `CancelOutcome` directly.
- **Idiomatic scalar & option types:** Normalized timeout parameters to `u32` (ms), MTU to `u16`, and passed `bleng_core::ScanOptions` directly to `Central::begin_scan`.
- **Flattened GATT tree:** Replaced 3 live GATT FFI handle classes (`CentralGattService`, `CentralGattCharacteristic`, `CentralGattDescriptor`) with plain data records (`ForeignGattService`, `ForeignGattCharacteristic`, `ForeignGattDescriptor`) and dispatched all GATT I/O directly on `CentralGattSession` by `u64` handle ID.
- **Observation & cancellation parity:**
  - Switched observation streams to tagged enums (`ForeignAdapterObservation`, `ForeignScanObservation`, `ForeignNotificationObservation`, `ForeignBondProgress`, `ForeignCompanionPresenceObservation`).
  - Added `CentralScan::next_observations(max_events, timeout_ms)` batching and `CentralNotifications::cancel()`.
- **Safe multi-slot native retention:** Replaced raw-pointer / single-slot retention with monotonic `Central::owner_id() -> u64` backed by `HashMap<i64, T>` on iOS and Android (zero raw pointer casting, zero ABA risk).
- **Reviewed `api-snapshots/` update:** Regenerated all 6 snapshots under `api-snapshots/` and `docs/research/abi-freeze/abi-freeze-inventory.md`:
  - `bleng-core`: 28 symbols (Rust / Kotlin / Swift)
  - `bleng`: 47 Rust / 71 Kotlin / 71 Swift symbols

### 1.4 React Native & `ubrn` C++ Thread-Safety Patch

- **Patched `ubrn` (`tools/ubrn/ubrn-0.31.0-8-callback-thread-safety.patch`):**
  - `CallbackFunction.cpp`: per-runtime `CallbackSlot` destroying `std::unique_ptr<jsi::Value>` strictly on the owning JS thread inside `cleanup(jsi::Runtime*)`, eliminating cross-thread JS value UAF on reload/teardown.
  - `UniffiCallInvoker.h`: `PromiseGuard` preventing `invokeBlocking` deadlock during runtime teardown.
  - Rebuilt `uniffi-bindgen-react-native` and regenerated `integrations/react-native-bleng/src/generated/` and `cpp/`.
- **Native bridges & packaging:**
  - `ios/NativeBlengBridge.mm` & `android/.../NativeBlengBridgeModule.kt`: strict base-10 `ownerId` parsing, synchronous `hold(ownerId)`, lock released before blocking `retire`, removed `@ubjs/core` `pointerLiteralSymbol` raw-pointer hack.
  - Removed hardcoded `react-android:0.88.1` and `resolutionStrategy` override from `integrations/react-native-bleng/android/build.gradle`; cleaned legacy `BleHub` metadata from `BlengReactNative.podspec` and deleted stale XCFramework symlinks.
- **TypeScript facade:** Eliminated all 8 hand-coded numeric enum tables in favor of generated `bleng_core` / `bleng_ffi` enums, flattened GATT facade over `CentralGattSession`, added `BlengScan.detach()` and `BlengSubscription.cancel()`, and aligned package tests, consumer host, and `API.md` / `API.zh.md`.

### 1.5 Tauri Plugin, Wire Protocol, Server, Dashboard, and CLI

- **`integrations/tauri-plugin-bleng`:**
  - Added session-scoped scan/subscription batching and detach commands (`scan_next_batch`, `detach_scan`, `subscription_next_batch`, `detach_subscription`, `detach_companion_presence`); removed `begin_adapter_control` and `begin_companion_association` (44 commands total).
  - Made `allow-shutdown` opt-in (`default.toml` excludes it) and added `permissions/{observe-only,read-only,admin}.toml`; added automatic `.on_event(RunEvent::Exit)` shutdown.
  - Bounded `submissions` (256) and `bond_lanes` (32), pruned ended unwaited scans, and removed hardcoded relative Gradle path in `android/build.gradle.kts`.
- **`crates/bleng-wire` & `crates/bleng-server` & `examples/desktop/cli`:**
  - Bumped `PROTOCOL_VERSION = 10`; decoupled `MAX_REQUEST_FRAME_BYTES` (64 KiB) from `MAX_RESPONSE_FRAME_BYTES` (4 MiB) via per-direction `FrameSizeLimit`; added optional `timeout_ms` on `Connect` and `CreateBond`; regenerated `crates/bleng-wire/ts/index.ts`.
  - Hardened `bleng-server`: atomic exclusive symlink-refusing `write_token`, 64-session `Semaphore` cap on HTTP/WS and UDS, OS-random `c-<32hex>` client IDs, 10 s pre-`Hello` handshake timeout, non-blocking cancellable `auto_connect: true` background connect tasks, `BOND_TIMEOUT_MS = 60_000`, tracked task abort in `shutdown_host()`, poison-tolerant `lock_state()`, and `serve_config_with_ready` callback eliminating `println!` from library code.
  - Updated `frontends/dashboard` (`PROTOCOL_VERSION = 10`, removed stub radio/companion controls) and `examples/desktop/cli`.

### 1.6 Third-, Fourth-, and Fifth-Pass Adversarial Convergence Hardening

Three subsequent adversarial audit passes (5-way full-stack Round 3, 3-way Round 4, and 2-way Round 5 final convergence gate) drove defects down monotonically (**5C/17H/19M → 0C/6H/5M → 0C/1H/0M → 0C/0H**):

- **Round-5 final closure (`bleng-server`):** Replaced the three `Orphan*Guard` drop reapers (`ScanStart`, foreground `Connect`, `Subscribe`) with one linearized `Daemon::wait_operation_with_reaper` helper (`oneshot::Receiver::close()` + `try_recv()` vs. sole waiter task `send()`), eliminating the completion-vs-drop `BlengError::OperationResultConsumed` physical-resource leak, and gated out-of-band `requests.next()` in `session.rs` on `allow_oob` so pipelined `Hello + Cancel/Quit` cannot preempt `Hello`.

- **UBRN C++ & RN Bridges:**
  - Fixed `UniffiCallInvoker::invokeBlocking` `PromiseGuard` temporary-copy premature settle / `std::terminate()`, replaced non-owning `CMutableBuffer` allocations on error/string paths with `COwnedMutableBuffer`, and eliminated cross-runtime future hijack, multi-root teardown hang, `Runtime*` ABA, dangling `*slot->rt`, unlocked `*slot->callbackValue`, GC self-deadlock, and static destruction order fiasco in `CallbackFunction.cpp` (verified with `clang++ -std=c++20 -fsyntax-only -Wall -Wextra` and byte-exact `patch -p1` round-trip).
  - Changed `NativeBlengBridge.hold(ownerId: string): boolean` so Android TurboModule codegen dispatches synchronously (not `VoidKind` `invokeAsync`), upgraded iOS/Android/TS bridges to multi-slot per-`ownerId` token maps matching Rust's multi-slot `REGISTRY`, and configured Android's `retireExecutor` with `corePoolSize = 4` + `allowCoreThreadTimeOut(true)`.
  - `bleng-ffi`: unregistered closed centrals immediately via `unregister_live_now`, normalized `hold(u64)`, added off-runtime `StartGuard` abort disposal, and preserved structured `CentralFfiError` details in `ForeignOwnerClose`.
- **L0 / L2 (`bleng-core`, `bleng-backend-kit`, `bleng`):**
  - Fixed `DisconnectReservation::resolve_dispatch` (replay `Connect` failure without faulting runtime), `actor.rs::settle_event_waiters` (settle `disconnect_command` on any `ConnectionStateChanged`), `OperationControl::cancel` (respect `cancellable: bool`), `WaiterTicket::wait_until` + explicit `confirm_completed()` (removed `CommandProgress::drop` false positive), `ScanDelivery` `ended_before_bind` + `is_native_ended()`, `SeenAdvertisement::merge_enrichment` deduplication, `BondProgressDelivery` ordering, and `ConnectionLane::operator_disconnects`.
- **Platform Backends (`apple`, `android`, `in-memory`):**
  - Apple: parked `PendingReconnect` inside `CancellingConnect` with `CancelConnectDrain` watchdog (eliminating stale callback misattribution), acquired `ProcessLease` before first lock in `initialize()` (returning `Err(Closed)` on dispose race), moved `stopScan()` under state lock, and added unwind `InitGuard`.
  - Android: reconciled `ADAPTER_WATCH` & `BOND_WATCH` against the live registered `BACKEND` slot and guarded process-global side effects (`ClearPendingPin`, `StopScan`) with `is_current_backend(...)`; added `clearPendingPin`, `zeroPin`, `SYSTEM_HIGH_PRIORITY`, `isOrderedBroadcast()` guard, `orphan_discovery` fencing in `Link::is_free()` with `DriveIo`, `PendingScanFailure`, and `topologyGenerations` guard.
  - In-Memory: embedded `CompletedHistory`, enforced `require_gatt_session` after `refresh_gatt_cache`, and aligned `active_resource_counts` on `initialized`.
- **Tauri Plugin (`integrations/tauri-plugin-bleng`):**
  - Eliminated AB-BA deadlock between `self.scan` and `lane.stop_timer` via `StopTimer` state machine; replaced incompatible RN AAR fallback in `android/build.gradle.kts` with explicit/vendored/monorepo Java seam resolution (`compileSdk = 36`, safe `intProperty`); added pre-submit `SubmissionReservation`, TTL pruning, and `wait_epoch`-guarded `WaitGuard` `finish_submission`; preserved control metadata across `detach_scan` / `detach_subscription` while retiring detached natively-ended scans via `is_natively_ended()`; bounded draining disconnected subscriptions (`MAX_DRAINING_SUBSCRIPTIONS = 64`) and filtered them from `status()`; made `RunEvent::Exit` panic-free/bounded (`try_shared` + 10 s timeout) and serialized `reopen()`; added `guest-js` `requireSession()` and `validateOptionalBatchLimit`.
- **Wire / Server / CLI / Dashboard / `scene-contract`:**
  - Added monotonic `Lease.lease_id` across reattach & cross-lease isolation, non-secret `Busy.owner` (`lease-<id>`), atomic `hello_completed` gating across adapter/scan/lease fan-out, atomic synchronous ack enqueue + pump/watcher spawn before `.await` (`StartOutcome::Won`/`Lost`, `Connect`, `Subscribe`), timeout late-completion reaping with `Handle::try_current()` `Drop` guards, `BoundedHttpListener` / `BoundedHttpStream` with `Connection: close` on non-101 responses and armed HTTP read deadlines, `MAX_TOTAL_LEASES = 128`, `accept_uds` backoff, `SocketCleanup`, fail-closed `generate_client_id`, zero-polling POSIX self-pipe `SIGINT`/`SIGTERM` handler restoring `SIG_DFL` in `bleng-desktop serve`, CLI `cmd_bond` 65 s timeout & unsolicited `Adapter` skipping, Dashboard `fatalRef` / `minRssi` / `timeoutMs` / Cancel fixes, and complete removal of dead `adapter-control` / `radioPhase` contract fields.

## 2. Host Verification Matrix

All checks below were executed on the macOS host after the final Round-4 edits.

| Check | Command | Result |
| --- | --- | --- |
| Rust formatting | `pixi run env -u RUSTC_WRAPPER cargo fmt --all -- --check` & Tauri plugin `--check` | **PASS** (0 diffs) |
| Rust workspace clippy | `pixi run env -u RUSTC_WRAPPER cargo clippy --workspace --all-targets -- -D warnings` | **PASS** (0 warnings, 11 crates) |
| Rust workspace tests | `pixi run env -u RUSTC_WRAPPER cargo test --workspace --no-fail-fast` | **PASS** (all 11 crates green, 0 failed) |
| Tauri plugin lint & tests | `pixi run env -u RUSTC_WRAPPER just tauri::plugin-lint` & `just tauri::plugin-test` | **PASS** (0 warnings; 43 passed, 1 ignored, 0 failed) |
| Android Java seam compile | `javac -Werror -Xlint:all,-deprecation` on `BlengSeam.java` | **PASS** (0 warnings, 0 errors) |
| Generated UBRN C++ compile check | `clang++ -std=c++20 -fsyntax-only -Wall -Wextra` on `bleng_core.cpp` & `bleng_ffi.cpp` | **PASS** (0 errors) |
| API snapshots & tests | `pixi run env -u RUSTC_WRAPPER just binding::snapshot-check` | **PASS** (6 snapshots verified, 8/8 unit tests) |
| Freeze inventory | `pixi run env -u RUSTC_WRAPPER just binding::freeze-inventory-check` | **PASS** (`freeze_inventory=fresh`) |
| RN/Tauri API parity | `pixi run env -u RUSTC_WRAPPER just desktop::api-parity` | **PASS** (9/9 passed) |
| UBRN generated bindings | `pixi run env -u RUSTC_WRAPPER just react-native::ubrn-generated-check` | **PASS** (`ubrn_generated=fresh`) |
| RN package & consumer TS + Jest | `npm --prefix integrations/react-native-bleng run typecheck`, `npm --prefix tests/consumers/react-native-bleng run typecheck`, `npm --prefix tests/consumers/react-native-bleng test`, `just react-native::quickstart-typecheck` | **PASS** (0 TS errors; 22/22 suites, 234/234 tests) |
| Dashboard TS & Vitest | `tsc --noEmit` & `vitest` in `frontends/dashboard` | **PASS** (7/7 files, 91/91 tests) |
| Core Python suites | `test_versions` (13), `test_layering` + `test_scene_catalog` + `test_api_parity` (21), `tools/tests/tauri_mobile` (60), `tools/tests/android` (29), `tools/tests/binding` (8), `tools/tests/packaging` (115), `tools/tests/react_native` (766, 1 skipped) | **PASS** (1,012 passed, 1 skipped, 0 failed) |
| Ruff lint & format (touched Python) | `ruff check` & `ruff format --check` on modified Python files | **PASS** |
| Markdown & Mermaid | `pixi run just docs-check-mermaid` | **PASS** (22 diagrams / 355 files) |

## 3. Unverified / Deferred Hardware Lanes

- **Unverified on real hardware / RF:** No physical macOS CoreBluetooth RF lane, physical iPhone XCTest lane, physical Android instrumented / AAR Gradle build lane, or nRF52840 peripheral RF sequence was run in this host-only refactor.
- **Pre-existing unrelated lint note:** 4 pre-existing `ruff` issues in untouched `tools/android/permission_control.py` and `tools/tauri_mobile/ios_device_scene.py` were intentionally left untouched.
