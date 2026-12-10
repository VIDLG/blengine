# `tauri-plugin-bleng`

[English](README.md) · [简体中文](README.zh-CN.md)

A Tauri 2 plugin that gives a webview **typed BLE commands** over one BLeng owner, plus a
`guest-js` package that is the JavaScript face of those commands.

It is an **adapter**, not a backend and not a daemon: it adds no BLE logic, no protocol and no
frame tunnel. Its setup hook assembles `bleng::Bleng` directly via `bleng::provider` (the same
engine the `bleng-desktop` CLI and daemon use), and each command calls one engine operation directly.

Two repository apps consume it, and they have different jobs:

- [`examples/tauri-quickstart`](../../examples/tauri-quickstart/README.md) — the usage
  **quickstart**: one desktop window.
- [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.md) — the automated
  **workbench**: the same plugin on macOS, iOS and Android, driven by scene plans.

The JavaScript surface (every command, lane, event, failure and type) is documented in
[`API.md`](API.md) and [`API.zh.md`](API.zh.md); both are pinned to `commands.txt` by
`tools/tests/tauri/test_api_docs.py`.

```ts
import * as bleng from "@blengine/tauri-bleng";

const start = await bleng.initialize();                    // adapter state, links, subscriptions
const scan = await bleng.beginScan();                      // a cursor, not a callback
await scan.waitUntilStarted(5_000);                        // the start receipt
const event = await scan.nextEvent(5_000);                 // one advertisement / the lane's end
const connect = await bleng.beginConnect("1");             // a submitted capability
const { connection } = await connect.wait(5_000);          // …and its typed terminal
const gatt = await (await bleng.beginDiscoverGatt(connection)).wait(5_000);
const sub = await bleng.beginSubscription({ ...where, connection }, "platformDefault");
await sub.waitUntilEnabled(5_000);
const value = await sub.nextEvent(5_000);
```

## Why not a request/frame tunnel

The obvious shape — one `send(request)` command and one `bleng://frame` event — pushes a process
protocol into an adapter that has no process boundary. It makes the JS side demultiplex frames,
re-implement `begin/wait/cancel`, and depend on a wire format that exists for *another* process.
Tauri already provides that boundary: `invoke` calls a Rust function. So the plugin keeps the BLE
answers typed (a promise per terminal) and the streams bounded (: `begin*` returns a cursor whose
`nextEvent` pulls one item at a time, exactly like `react-native-bleng`'s lane objects. See
[`docs/research/integrations/tauri-and-react-native-adapters.md`](../../docs/research/integrations/tauri-and-react-native-adapters.md).

## Surface

- **Package**: `@blengine/tauri-bleng` (the `guest-js` directory). Its scope matches
  `@blengine/react-native-bleng`; the name says which framework's adapter it is. The dashboard
  consumes it by source (an alias in `tsconfig`/`vite.config.ts`), and `just package::tauri-guest`
  packs the same directory into `dist/@blengine/tauri-bleng/0.2.0/` for an integrator. Its shared
  types come from `@blengine/bleng-core` by **package name**, so the packed file has no
  checkout-relative import.
- **Plugin / ACL key**: `bleng` — the crate name minus `tauri-plugin-`.
- **Commands**: `commands.txt`, one per line (41 today). `build.rs` turns exactly that list into
  the ACL (`allow-<command>`, `_` → `-`), `permissions/default.toml` names the same set, and
  `lib.rs` reads the same file, so the runtime surface and the permissions cannot drift. `guest-js`
  pins the same names in `COMMANDS`. A command's name is its JS function in snake_case, with the
  same word order as React Native (`begin_scan` ↔ `beginScan`, `begin_connect` + `wait_connect`,
  `begin_subscription` + `wait_subscription_enabled`), so the two lists are diffable line by line.
- **No event topics.** Everything a stream produces is a pull: `scan_next`, `subscription_next`,
  `companion_presence_next`, `bond_next`, `adapter_next` and `connection_end`. A push would move the
  backlog into an unbounded channel and hide the moment a consumer fell behind.
- **One cancel.** `cancel_operation` takes any submission id; `wait_operation` takes any plain one.
- **Permission sets**: `bleng:default` → standard BLE commands (excluding `shutdown`), plus least-privilege presets `bleng:observe-only`, `bleng:read-only`, and `bleng:admin` (which includes `allow-shutdown`).

A resolved `begin*` is a **submission**, and the matching `wait*` is the **BLE fact**. A rejected
promise is a `BlengError` (`extends Error implements Failure`, with `{ domain, code, message, platform? }`),
the same structured projection the React Native and Flutter surfaces report. `code` is stable and
`message` is display only; `domain` is `input`, `submission`, `operation`, `observation`, `delivery`
or `lifecycle`. Use `run(capability, { timeoutMs, signal })` to forward an `AbortSignal` to
`capability.cancel()`.

| Command | Answer |
|---|---|
| `initialize`, `status` | `StartView` (platform, adapter, live links, subscriptions, scan session) |
| `shutdown` (JS `close`) | `Record<string, number>` — the resources the owner retired; every value must be zero (opt-in via `bleng:allow-shutdown` or `bleng:admin`) |
| `begin_scan` → `wait_scan_started` | `{ session }`; advertisements + end pulled with `scan_next` / `scan_next_batch`; `detach_scan` detaches locally |
| `begin_scan_stop` | the stop command's typed terminal |
| `begin_connect` / `begin_auto_connect` → `wait_connect` | `{ connection }` |
| `connection_end` | the retained end, `reason` included |
| `begin_disconnect` | the disconnect command's terminal |
| `begin_discover_gatt` | `{ session, services }` — a new session per discovery |
| `begin_read_/begin_write_characteristic`, `begin_read_/begin_write_descriptor` | `Uint8Array` (decoded/encoded across IPC base64 automatically) |
| `begin_read_rssi`, `begin_query_mtu`, `begin_request_mtu` | the platform's own values, never an echo |
| `begin_set_connection_priority`, `begin_gatt_cache_refresh` | acceptance only |
| `begin_bond`, `begin_remove_bond` (+ `bond_next`) | the platform's bond receipt, plus progress |
| `begin_device_query`, `adopt_peripheral`, `begin_adopt_platform` | inventory records / adopted peripheral |
| `begin_companion_presence`, `companion_presence_next`, `detach_companion_presence` | presence transitions |
| `begin_subscription` → `wait_subscription_enabled` | `{ subscription, actual_mode }`; values on `subscription_next` / `subscription_next_batch` |
| `begin_disable_subscription`, `detach_subscription` | the disable command's terminal / local detach |
| `wait_operation`, `cancel_operation` | the terminal of any plain submission / the typed cancel receipt |

## Dependency direction

```toml
bleng = { path = "../../crates/bleng" }         # assemble one owner + typed operations
bleng-core = { path = "../../crates/bleng-core" }   # canonical BLE DTOs and scan filter types
```

It never depends on `examples/desktop/*`, and it depends on **neither** `bleng-wire` **nor**
`bleng-server`: daemon wire framing, leases, carriers and multi-client policy belong to the daemon
lane, while a Tauri plugin is already inside the process.

```mermaid
flowchart LR
    Web["@blengine/tauri-bleng"] -->|"41 ACL commands"| Cmd["tauri-plugin-bleng"]
    Cmd -->|"direct Rust calls"| Eng["L2: crates/bleng"]
    Cmd -.->|"Android setup"| Kt["BlengPlugin + Seam"]
    Eng --> Core["L0: bleng-core"]
    Eng --> Back["L1: BLE Backends"]
```

## Host app integration

The app selects **one owner**; the plugin assembles it during `setup` and installs it. The
selection is the app's policy (a flag, its environment, the build's default) and the assembly is
the plugin's, so no host has to link a backend crate just to name one:

```rust
let app = tauri::Builder::default()
    .plugin(tauri_plugin_bleng::init(choice))   // the app's own choose/default
    .build(tauri::generate_context!())?;
app.run(|app, event| {
    if matches!(event, tauri::RunEvent::Exit) {
        let snapshot = tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(app))?;
        eprintln!("bleng: resources at exit: {snapshot:?}");
    }
});
```

### Owner names

| Name | Owner | Needs |
|---|---|---|
| `android` | the Rust Android Framework backend, `backends/android` | linked automatically on Android targets |
| `apple` (also `apple-rust`, `macos`, `apple_rust`, `rust`) | the Rust CoreBluetooth backend, `backends/apple` | feature `apple-backend` on an Apple target |
| `fake` (also `in-memory`, `in_memory`) | the simulated radio in `backends/in-memory`: no radio, not RF evidence | feature `dev-fake-backend`, which links `bleng`'s `in-memory-backend` |

All names parse on every target. An unlinked
choice fails at assembly with `NotLinked`, which names the feature to rebuild with. The spellings,
the construction **and the type** belong to `bleng::provider::BackendChoice`, and this crate
re-exports it (`tauri_plugin_bleng::BackendChoice`) so an app needs no extra dependency.

`BackendChoice::parse` is the one parser: it is a clap `value_parser`, so a host declares
`backend: Option<BackendChoice>` and the string stops at the flag; a launch marker or
`BLENG_SCENE_BACKEND` resolves through the same call. Every spelling answers one label, so a receipt
records `backend=apple` rather than whichever word the operator typed.

The **default** is the app's, not the plugin's: it answers "which backend does *this app* run when
nothing was named", and that is a fact about the app's feature set (in both samples, the real radio
when linked, otherwise the in-memory owner). `init` therefore takes the choice as it is — one
argument, no closure, no deferred owner — and an app that wants a fallback writes it where its flag
lives.

`shutdown` takes the owner exactly once and reports the owner's native resource snapshot; a
second call is a no-op. Dropping the state instead would release the owner *without* proving
resource-zero, which is why the call is explicit. After it, every command refuses with
`bleng.closed`.

Two commands answer the **OS runtime permission** a BLE stack needs — not Tauri's ACL above, but
the Android/iOS permission a dialog grants. `check_permissions` reports it without a side effect and
`request_permissions` raises Android's dialog; both answer `{ state }` in the adapter's own
vocabulary (`authorized` / `denied` / `notDetermined`), the same enum `initialize` reports as
`adapter.scanAuthorization`. `notDetermined` means asking shows a dialog, `denied` means it will not.
A webview has no `PermissionsAndroid`, which is why the plugin exposes them at all; the plugin also
asks on every radio operation, so an app that never calls them still works.

Grant the permission in the app's capability:

```json
{ "identifier": "default", "windows": ["main"], "permissions": ["bleng:default"] }
```

`bleng:default` is the plugin's whole typed command surface (one `allow-<command>` per line, no
wildcard). A window that only drives this plugin needs nothing from `core:`; add core permissions
only for core APIs the app's own UI calls.

## Tauri mobile

Every target assembles the `BackendChoice` it was given through `bleng::provider::backend` and
`Bleng::open` during plugin setup, then installs that owner before the first webview command. `init` is the only entry: on
Android the app names `BackendChoice::Android`, and setup registers the Kotlin bridge before
assembly, so permission commands report the OS. A `dev-fake-backend` build may name another owner
from a single-use launch marker; the feature is the opt-in, so the app's choice stands without it.

### Android: the plugin ships the platform half

The crate is publishable the way every Tauri plugin is: `build.rs` declares
`.android_path("android")`, and the *consuming app's* `tauri-build` turns that into a Gradle
subproject (`tauri.settings.gradle` → `implementation(project(":tauri-plugin-bleng"))`). An
integrator adds the crate dependency, grants `bleng:default` in a capability, and writes nothing
else — no AAR coordinate, no source-dir patch, no `MainActivity` hook.

What `android/` contains is only what the framework alone can do:

- **`build.gradle.kts`** — a `com.android.library` (`namespace dev.blengine.bleng`, **minSdk 31**,
  compileSdk 37, Java 17 bytecode). 31 is the version where `BLUETOOTH_SCAN` /
  `BLUETOOTH_CONNECT` + `neverForLocation` become the runtime gate, and no later release changed
  that model; it is also what lets the plugin declare **one** permission group and no branch. It
  adds the Rust backend's Java seam (`backends/android/java`) as a source dir, so the seam
  has **one definition** compiled into whichever image links `bleng-backend-android`; it is not a copied
  file.
- **`BlengPlugin.kt`** — registered from Rust (`api.register_android_plugin("dev.blengine.bleng",
  "BlengPlugin")`). Its **constructor** calls `BlengSeam.initialize(applicationContext)`, and that
  is the whole class body: the `@Permission` declaration is the only permission code, because Tauri
  derives `checkPermissions` / `requestPermissions` from it and persists every answer
  (`PluginPermStates`). There is **no permission command, callback or state of our own in Kotlin**;
  `src/android.rs` calls those two Tauri commands and projects the answer onto the adapter's
  authorization vocabulary. The constructor is the initialization point because Tauri may register
  the plugin before a webview exists, and `Plugin.load` is skipped in that case. There is **no BLE
  command layer in Kotlin and no JSON tunnel**: every BLE command is a Rust `#[tauri::command]`.

  The class declares **no** JNI surface. The app's own directories are the framework's business:
  setup reads the single-use owner marker from `app.path().app_data_dir()` (`src/lib.rs`, beside the
  launch choice) when a development lane dropped one, so no hand-maintained symbol exists between
  Kotlin and Rust, and the app sandbox never reaches the platform seam.
  `tools/tests/tauri/test_plugin_jni.py` pins both halves of that claim.
- **`consumer-rules.pro`** — one rule, `-keep class dev.blengine.bleng.rust.BlengSeam { *; }`.
  Every capability the Rust backend performs is a static method of that seam, found at run time with
  `GetStaticMethodID`, so R8 sees no callers: on a minified release build 26 of its 28 public
  statics disappeared, which is one `NoSuchMethodError` per capability. `BlengPlugin` needs no rule of
  ours — `:tauri-android` keeps `@TauriPlugin`/`@Command` classes — measured on the same build.
  [`tools/tests/tauri/test_plugin_minify.py`](../../tools/tests/tauri/test_plugin_minify.py) pins the rule to
  the seam's source.
- **`AndroidManifest.xml`** — exactly the two permissions the 31+ model has:
  `BLUETOOTH_SCAN` with `usesPermissionFlags="neverForLocation"` (without it Android 12+ filters
  scan results away, so the scanner starts and delivers nothing) and `BLUETOOTH_CONNECT`. Manifest
  merge gives them to the host app. The pre-12 entries (`BLUETOOTH`, `BLUETOOTH_ADMIN`,
  `ACCESS_FINE_LOCATION`) are gone with the floor: below API 31 the scan gate is a dangerous
  location permission, and this package does not run there.

After registration, `bleng::provider` constructs the selected backend and the plugin installs the
assembled owner (`install` in `src/lib.rs`, the last step of setup). The plugin writes **no** receipt: the scene-lane
facts (`bootstrap=`, `adapter=`, the JSON verdict) belong to the app a lane drives. The one
development fact this half owns is the single-use `bleng-scene-backend` marker that names an owner
for one launch (see `dev-fake-backend` below).

Status, as a checklist, so it cannot be mistaken for a pass:

| Piece | State |
|---|---|
| one install path (`init`); no deferred owner, no waiting command | **done**, covered by 30 mock-runtime tests |
| no dependency on `bleng-server` or a daemon's carriers | **done** |
| `tauri::mobile_entry_point`, per-platform backend ownership | **done** in `tests/consumers/tauri-bleng` (one crate: desktop, iOS, Android) |
| Android platform half ships **inside the plugin** | **done**: `.android_path("android")`; the consuming app's `tauri-build` wires the Gradle subproject, so an integrator writes no bootstrap code |
| a device pass | **Android passed** on a OnePlus PHB110 with the Rust owner: `bootstrap=installed adapter=powered_on`, and host-driven scenes scanned, connected, discovered 21 characteristics, read the fixture, subscribed and read a real notification — [bootstrap report](../../docs/testing/reports/2026-11/2026-11-28-tauri-android-bootstrap.md), [full-sequence report](../../docs/testing/reports/2026-11/2026-11-30-rust-android-full-scene-sequence.md), [plugin-distribution report](../../docs/testing/reports/2026-12/2026-12-01-tauri-plugin-android-distribution.md). **iOS**: simulator assembly only (`backend=apple bootstrap=installed adapter=unavailable`), no radio |

## Logging

The adapter emits [`tracing`](https://docs.rs/tracing) records and installs **no** subscriber: it is
a library, and a library must not decide where logs go. The quickstart and the workbench install
`tracing-subscriber` (stderr, `RUST_LOG`, default `info`); an integrator keeps whatever subscriber
its app already has, and the plugin's records (and the backends') then show up there.

The adapter installs no subscriber and writes no files: the scene lanes' evidence (the `bleng: `
progress lines and the JSON verdict) belongs to the app they drive, not to a library. The plugin's
records are ordinary `tracing` records, and the one development literal it owns is the single-use
owner marker (`tests/scenes/spec/receipts.json` is the declaration; `tools/tests/scenes/test_receipt_vocabulary.py`
pins the literal to it).

## Features

| Feature | Effect |
|---|---|
| `dev-fake-backend` | Links `bleng`'s in-memory backend (the simulated radio in `backends/in-memory`) and, on Android, lets one launch select that owner from a single-use marker (the marker is consumed when it is read, so a stale file cannot pick a backend for a later launch). Never touches a radio; not RF evidence. **Off by default**: without it the `fake` name still parses and assembly answers `NotLinked`, so a host app cannot inherit an in-memory backend from an adapter. The quickstart (`examples/tauri-quickstart`) and the workbench (`tests/consumers/tauri-bleng`) opt in. |
| `apple-backend` | Lets the adapter build the `apple` owner: the Rust CoreBluetooth backend (`backends/apple`) on macOS/iOS, through `bleng::provider`. No Swift toolchain, no UniFFI staging, no handoff. |

The Apple backend is linked through
`crates/bleng` (`apple-backend`) when an app enables this feature. Without it, assembly fails
with the host's typed `NotLinked` error, never a silent fallback to the fake.

## Build and test

This crate is its **own workspace** (`[workspace]` in `Cargo.toml`): a plugin built as a path
dependency must not rewrite the consuming repository's `Cargo.lock` with Tauri's graph.

```sh
pixi run cargo test  --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --features dev-fake-backend  # 30 tests
pixi run cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets
pixi run just tauri::plugin-lint
```

The tests use `tauri::test::MockRuntime`, so the production setup hook, managed state and command
bodies run without a window or a display. Every one of the 41 commands is driven at least once,
including the refusals a platform produces (`not_supported` for a standing auto-connect and a
companion association on the dev fake), a wrong `wait_*` (which does *not* consume the submission),
a deadline (which does not spend the id, so `cancel_operation` still reaches the operation), and a
cancel arriving while the same operation's own wait is parked. What they do not prove is the
webview ↔ IPC bridge and the radio: the workbench's fake-backend scene lane does the first
end to end (`tauri::scenes`: 21 plans over the real window and `guest-js`, the same plans again
against the daemon over WebSocket), and the radio lanes remain device/human steps.

`build.rs` also writes the generated `permissions/autogenerated/` and `permissions/schemas/`;
both are git-ignored and regenerated on every build. The reviewed input is `permissions/default.toml`.

## Limits

- Desktop runs by scene; Android has a real-device pass; iOS has assembly on a simulator only. No
  background/soak lane exists for either mobile platform, and iOS still has no radio answer.
- **Publishing is not done yet.** The crate is still a path dependency in this repository, and the
  Android module adds `backends/android/java` as a source dir — the one place that assumes the
  monorepo layout. A future release packaging step must ship that seam inside the published crate
  (a repackaging of the one definition, not a second hand-maintained copy) before `android_path`
  can serve an integrator outside this checkout.
- The previous low-level plugin (`tauri-plugin-blehub`) and its example were retired on 2026-11-28:
  history in git, not a template, and not a pass.
