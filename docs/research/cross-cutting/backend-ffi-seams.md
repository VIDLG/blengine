# Backend and FFI seams: what is left, and what it costs

Date: 2026-12-01, updated 2026-12-05 (4-layer crate layout, slimmed `bleng-ffi` ABI, and multi-slot
owner-id retention).
This is the durable answer to "where does FFI still exist, and what would simplify it". It records
structure, not a run log.

## 1. The two seams, mapped

There are exactly two places where code changes language. Everything else is a Rust trait call.

| Lane | Host → Rust (top seam) | Rust → radio (bottom seam) |
|---|---|---|
| Tauri desktop / iOS / Android | **no FFI**: `integrations/tauri-plugin-bleng` is a Rust crate whose Tauri commands own `Arc<bleng::Bleng>` in Tauri state; the guest JS calls `invoke` | `bleng_core::BleBackend` trait impl: `backends/apple` (`bleng-backend-apple`), `backends/android` (`bleng-backend-android`), or `backends/in-memory` |
| React Native Android | JS → generated `ubrn` JSI → Rust (`NativeBlengBridgeModule` installs JSI, passes `Context` to `BlengSeam`, and retains `Central::owner_id`) | `bleng_core::BleBackend` trait impl: `backends/android`, assembled by `Central.nativeAndroid` |
| React Native iOS | JS → generated `ubrn` JSI → Rust (`NativeBlengBridge.mm` installs JSI and retains `Central::owner_id` across engine teardown) | `bleng_core::BleBackend` trait impl: `backends/apple`, assembled by `Central.nativeApple` |
| Flutter iOS / macOS / Android | Dart → generated `uniffi-dart` bindings → `bleng-ffi` | `Central.nativeApple` or `Central.nativeAndroid` uses the same Rust backend as RN on that platform |
| [Desktop CLI](../../../apps/bleng-cli/README.md) (`bleng-desktop`) | n/a (native binary, `bleng-server` over UDS/stdio/HTTP+WS) | `backends/apple` — a Rust trait object constructed via `bleng::provider` |

So the bottom seam is the simple one on every product lane: a Rust trait implemented in Rust.
Shared backend infrastructure (`CompletedHistory`, write/notification validation, watchdog, scan
predicates, locked callback delivery) lives in `crates/bleng-backend-kit`.

## 2. Runtime assembly takes the backend directly

Rust callers can pass `Arc<dyn BleBackend>` to `Bleng::open` for assembly and bounded
initialization. On the mobile FFI path, `Central::start` creates `Bleng`, assembles the backend
and waits for initialization. Both paths bind one Rust sink through `BackendGate::new` in
`bleng-core`. The L2 actor drives the private `ObservationRouter`. See the
[ownership and recovery boundaries](../../architecture/README.md) for the lifetime of each identity.
Both platform backends depend strictly on L0 (`crates/bleng-core` and `crates/bleng-backend-kit`).

## 3. Finding — "who creates the backend" already has one answer per platform

| Platform | Owner creation | Rule |
|---|---|---|
| macOS / iOS Tauri app | the app resolves a `BackendChoice`; the plugin assembles it in setup (`init(choice)` → `ResourceScope::open`; iOS links `backends/apple` in-process) | the choice is the app's, the construction the adapter's |
| Android Tauri app | the app names `BackendChoice::Android`; the plugin ships the Kotlin bootstrap | plugin setup registers `BlengPlugin` (passing `Context` to `BlengSeam.initialize`) before `ResourceScope::open` |
| React Native / Flutter Android | `Central.nativeAndroid()` | Rust builds `backends/android` per owner generation |
| React Native iOS / Flutter iOS and macOS | `Central.nativeApple()` | Rust builds `backends/apple` per owner generation |

## 4. Finding — the top seam stays slim and mechanically aligned

The three frameworks use these integration boundaries.

- **Tauri (`integrations/tauri-plugin-bleng`):** `#[tauri::command]` + `bleng-core` DTOs (ts-rs
  generated) + `@blengine/tauri-bleng`. Commands are scoped to the active window/session, expose
  batched pulls (`scan_next_batch`, `subscription_next_batch`) and explicit local `detach_*`, and
  separate `shutdown` into an opt-in admin permission (`bleng:allow-shutdown` / `bleng:admin`).
- **React Native and Flutter** share the `bleng_core` and `bleng_ffi` UniFFI components. RN uses
  `ubrn` JSI and Flutter uses Dart FFI. `CentralFfiError` covers lifecycle failures. Operations
  project `BlengFfiError::Operation`. `CentralGattSession::services()` returns value records.
  The host retains and retires the correct instance by `Central::owner_id()`.
- **Parity gate** runs `pixi run just binding::api-parity` to compare the RN, Tauri and Flutter
  inventories. `pixi run just test::facade-contract` checks shared behavior.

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
