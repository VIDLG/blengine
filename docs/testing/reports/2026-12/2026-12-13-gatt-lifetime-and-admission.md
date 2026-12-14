# 2026-12-13 GATT lifetime, admission and owner retirement

Working-tree candidate based on `6946b350`, version `0.2.1`. ABI review remains open.

## Public surface review

The deliberate UniFFI addition is one asynchronous method on `CentralGattSession`. A check of all six rendered snapshots against the previous files found only the following three additions. Core DTOs, the platform enum, command types and existing methods were unchanged.

| Projection | New method |
|---|---|
| Rust FFI | `await_invalidated(&self, timeout_ms: u32) -> Result<(), BlengFfiError>` |
| Kotlin | `suspend fun awaitInvalidated(timeoutMs: UInt)` |
| Swift | `func awaitInvalidated(timeoutMs: UInt32) async throws` |

A wait observes the lifetime of the original database even without a subscription. Timeout allows another wait. A revocation stays observable after native invalidation, successful rediscovery or refresh, disconnect or owner retirement. Failure of a replacement discovery leaves an otherwise valid database intact. A discovery result and its continued validity are distinct facts.

RN and Flutter project `awaitInvalidated`. Tauri projects `awaitGattInvalidated` over `gatt_invalidated`, with a bounded history for old session pairs. The daemon sends `gattInvalidated` with decimal connection and session ids in the pending wire revision 11. The dashboard discards unverified topology across transport gaps. Rust adds `begin_discover_gatt_lane`, `shutdown_checked`, `verify_resource_zero`, a callback-mode field on `BackendCapabilities` and `BlengError::RollbackWorkerStopped`. Rust clients using struct literals or exhaustive matches should review those changes. Rebuild native binaries and wrappers together. The internal Android scan delay argument is now a Java `long` carrying a Rust `u32`.

## Evidence before snapshot acceptance

- `pixi run --frozen --no-install just binding::generate` and a unified diff of `tools.abi.snapshots._all_entries()` against the previous files produced the reviewed signatures above. The JSI and Dart generators and both Apple anchors were regenerated. `just binding::api-parity` passed 12 tests and `just binding::ts-check` verified both schemas.
- `just ffi::apple-bleng-package` verified the device, simulator and macOS slices. `just ffi::android-bleng-build` audited both Android ABIs. React Native linked for iOS Simulator and Android Debug including the Android test APK. After an initial offline cache miss, normal Gradle resolution supplied the declared React and Hermes debug dependencies. Flutter linked the macOS host with 338 process exports and the minified Android APK with 28 JNI methods. These binary checks covered the added symbol before the final Rust-only change to avoid retaining the runtime from a GATT session.
- `cargo test -p bleng-ffi --lib gatt_view --locked --quiet` passed 11 tests, including independent invalidation, timeout retry, wrong session and link, repeated waiting, replacement and owner shutdown. `just desktop::test` passed 536 tests with 4 ignored. `just desktop::web-test` passed 134 tests. The Tauri plugin suite passed 83 tests with 3 ignored. The two offline stress cases also passed individually.
- New fault cases exercise successful disposal with nonzero counts, simultaneous primary and rollback failures, cancellation during replacement, command failure concurrent with link loss, real socket EOF and reattachment, and stale connection and GATT receipts. Native queue tests distinguish admission from physical execution and retain orphan fences.

## Final checks after review

Review identified two additional lifetime issues. A GATT session now holds only its revocation token and borrows the live executor during a pending FFI wait. Transport loss discards unverified dashboard topology because a client may miss an invalidation during lease grace. Reattachment can still restore surviving subscriptions.

The first desktop E2E run passed 26 of 27 cases. In `notify`, an early `notificationEnded(disabled)` removed the route before the unsubscribe receipt arrived. Both orders now display one unsubscribe and are covered by a reducer regression. After rebuilding the quickstart assets against the new guest API, the combined Tauri gate passed as well.

All commands below used `pixi run --frozen --no-install`.

| Command | Observation |
|---|---|
| `just fmt`, `just lint`, `just verify` | Passed. Workspace 947 passed, 10 ignored. Tauri plugin 83 passed, 3 ignored. Six reviewed snapshots matched and the inventory was current. |
| `just test::offline-stress`, `just tauri::gate` | Passed, including the two targeted Tauri stress cases. |
| `just desktop::web-test`, `just desktop::desktop-e2e` | 135 dashboard tests and 27 browser cases passed. |
| `just test::tools-fixture` | 1,517 tests passed. |
| `just package::release-smoke --offline`, `just package::apple-smoke` | 82 external consumer tests passed. The isolated SwiftPM build succeeded. |
| `just ffi::apple-bleng-package`, `just ffi::android-bleng-build` | Rebuilt from the revised Rust implementation. The Apple fingerprint was rebuilt again after adding the final reservation test. |
| `just package::verify package::stale-strict` | Six packages verified and fresh, seven local release assets verified. No publication. |

## Evidence boundaries

[Android RF probe](2026-12-13-tauri-android-read-while-subscribed.md) records a subscribed characteristic read and independent notification delivery on one API 36 phone. The first candidate exposed a stale close label. The second passed the stricter check. Neither probe triggered native Service Changed, established exact callback timing or exercised other Android versions. Apple keeps its exclusive read rule. The candidate is not a release, ABI freeze, or full hardware matrix pass.
