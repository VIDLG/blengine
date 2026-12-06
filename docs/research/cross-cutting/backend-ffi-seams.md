# Backend and FFI seams: what is left, and what it costs

Date: 2026-12-01, updated 2026-12-05 (4-layer crate layout, slimmed `bleng-ffi` ABI, and multi-slot
owner-id retention).
This is the durable answer to "where does FFI still exist, and what would simplify it". It records
structure, not a run log.

## 1. The two seams, mapped

There are exactly two places where code changes language. Everything else is a Rust trait call.

| Lane | JS → Rust (top seam) | Rust → radio (bottom seam) |
|---|---|---|
| Tauri desktop / iOS / Android | **no FFI**: `integrations/tauri-plugin-bleng` is a Rust crate whose Tauri commands own `Arc<bleng::Bleng>` in Tauri state; the guest JS calls `invoke` | `bleng_core::BleBackend` trait impl: `backends/apple` (`bleng-backend-apple`), `backends/android` (`bleng-backend-android`), or `backends/in-memory` |
| React Native Android | JS → generated `ubrn` JSI → Rust (`NativeBlengBridgeModule` installs JSI, passes `Context` to `BlengSeam`, and retains `Central::owner_id`) | `bleng_core::BleBackend` trait impl: `backends/android`, assembled by `Central.nativeAndroid` |
| React Native iOS | JS → generated `ubrn` JSI → Rust (`NativeBlengBridge.mm` installs JSI and retains `Central::owner_id` across engine teardown) | `bleng_core::BleBackend` trait impl: `backends/apple`, assembled by `Central.nativeApple` |
| Desktop sample (`bleng-desktop`) | n/a (native binary, `bleng-server` over UDS/stdio/HTTP+WS) | `backends/apple` — a Rust trait object constructed via `bleng::provider` |

So the bottom seam is the simple one on every product lane: a Rust trait implemented in Rust.
Shared backend infrastructure (`CompletedHistory`, write/notification validation, watchdog, scan
predicates, locked callback delivery) lives in `crates/bleng-backend-kit`.

## 2. Runtime assembly takes the backend directly

`crates/bleng/src/runtime/` passes the `Arc<dyn BleBackend>` directly to `Bleng::open`, which binds
the event sink and performs bounded initialization. Both `backends/apple` and `backends/android`
depend strictly on L0 (`crates/bleng-core` and `crates/bleng-backend-kit`).

## 3. Finding — "who creates the backend" already has one answer per platform

| Platform | Owner creation | Rule |
|---|---|---|
| macOS desktop / iOS Tauri app | the app resolves a `BackendChoice`; the plugin assembles it in setup (`init(choice)` → `Bleng::open`; iOS links `backends/apple` in-process) | the choice is the app's, the construction the adapter's |
| Android Tauri app | the app names `BackendChoice::Android`; the plugin ships the Kotlin half | plugin setup registers `BlengPlugin` (passing `Context` to `BlengSeam.initialize`) before `Bleng::open` |
| React Native Android | `Central.nativeAndroid()` | Rust builds `backends/android` per owner generation |
| React Native iOS | `Central.nativeApple()` | Rust builds `backends/apple` per owner generation |

## 4. Finding — the top seam stays slim and mechanically aligned

Tauri and React Native are different bridges by construction:

- **Tauri (`integrations/tauri-plugin-bleng`):** `#[tauri::command]` + `bleng-core` DTOs (ts-rs
  generated) + `@blengine/tauri-bleng`. Commands are scoped to the active window/session, expose
  batched pulls (`scan_next_batch`, `subscription_next_batch`) and explicit local `detach_*`, and
  separate `shutdown` into an opt-in admin permission (`bleng:allow-shutdown` / `bleng:admin`).
- **React Native (`integrations/react-native-bleng`):** `ubrn` generates JSI wrappers from
  `crates/bleng-ffi` (strictly two UniFFI components: `bleng_core` + `bleng_ffi`, 24 Objects / 21
  Records & Enums / 2 Errors). All fallible operations throw `BlengFfiError::Operation`, timeouts
  are `u32`, GATT topology travels as plain records from `CentralGattSession::services()`, and
  process-level retention keys off `Central::owner_id()` in a multi-slot registry (zero raw pointer
  casting or `@ubjs/core` `pointerLiteralSymbol`).
- **Parity gate:** `tools/abi/parity.py` maps every RN capability method to its Tauri command, and
  `tools/tests/abi/test_api_parity.py` (`just desktop api-parity`) fails on drift.

## 5. Rules for new code

1. A platform's BLE work is a Rust `bleng_core::BleBackend` implementation under `backends/`. Do not
   add a second language to a backend; `backends/android`'s `BlengSeam.java` is the mechanical ceiling.
2. A host receives a backend, never a foreign handle. No raw pointer casting crosses FFI.
3. Framework adapters may depend on `crates/` and `integrations/`, never on `examples/` or
   `tests/consumers/`. `integrations/tauri-plugin-bleng` never depends on `bleng-wire` or
   `bleng-server`.
4. An FFI export exists only when a foreign implementation is unavoidable. Prefer returning plain
   value records (`ForeignGattService`) and throwing `BlengFfiError` over generating per-call
   Option-soup wrapper structs or per-item FFI object handles.

## 6. Related evidence

- `docs/testing/reports/2026-12/2026-12-05-second-pass-architecture-and-abi-refactor.md` — full
  P0/P1/P2 refactor and reviewed API snapshot update record.
- `docs/testing/reports/2026-12/2026-12-01-android-jni-audit.md` — the bottom seam's per-crossing
  audit.
- `docs/research/integrations/tauri-and-react-native-adapters.md` — the adapter split background.
