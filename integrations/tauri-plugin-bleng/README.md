# `tauri-plugin-bleng`

A Tauri 2 plugin that gives a webview **typed BLE commands** over one BLeng owner, plus a
`guest-js` package that is the JavaScript face of those commands.

It is an **adapter**, not a backend and not a daemon: it adds no BLE logic, no protocol and no
frame tunnel. Its setup hook assembles `bleng_host::Host` (the same composition root the
`bleng-desktop` CLI and daemon use), and each command calls one host operation directly.

Two repository apps consume it, and they have different jobs:

- [`examples/tauri-quickstart`](../../examples/tauri-quickstart/README.md) — the usage
  **quickstart**: one desktop window.
- [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.md) — the automated
  **workbench**: the same plugin on macOS, iOS and Android, driven by scene plans.

The JavaScript surface (every command, lane, event, failure and type) is documented in
[`API.md`](API.md) and [`API.zh.md`](API.zh.md); both are pinned to `commands.txt` by
`tools/tests/tauri_mobile/test_api_docs.py`.

```ts
import * as bleng from "@blengine/tauri-bleng";

const start = await bleng.initialize();                    // adapter state, links, subscriptions
const scan = await bleng.beginScan();                      // a cursor, not a callback
await scan.waitUntilStarted(5_000);                        // the start receipt
const event = await scan.nextEvent(5_000);                 // one advertisement / the lane's end
const connect = await bleng.beginConnect("1");             // a submitted capability
const { connection } = await connect.wait(5_000);          // …and its typed terminal
const gatt = await (await bleng.beginDiscoverGatt(connection)).wait(5_000);
const sub = await bleng.beginSubscription({ ...where, connection }, "platform_default");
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
  packs the same directory into `dist/@blengine/tauri-bleng/0.0.1/` for an integrator. Its wire
  types come from `@blengine/bleng-protocol` by **package name**, so the packed file has no
  checkout-relative import.
- **Plugin / ACL key**: `bleng` — the crate name minus `tauri-plugin-`.
- **Commands**: `commands.txt`, one per line (39 today). `build.rs` turns exactly that list into
  the ACL (`allow-<command>`, `_` → `-`), `permissions/default.toml` names the same set, and
  `lib.rs` reads the same file, so the runtime surface and the permissions cannot drift. `guest-js`
  pins the same names in `COMMANDS`. A command's name is its JS function in snake_case, with the
  same word order as React Native (`begin_scan` ↔ `beginScan`, `begin_connect` + `wait_connect`,
  `begin_subscription` + `wait_subscription_enabled`), so the two lists are diffable line by line.
- **No event topics.** Everything a stream produces is a pull: `scan_next`, `subscription_next`,
  `companion_presence_next`, `bond_next`, `adapter_next` and `connection_end`. A push would move the
  backlog into an unbounded channel and hide the moment a consumer fell behind.
- **One cancel.** `cancel_operation` takes any submission id; `wait_operation` takes any plain one.
- **Permission set**: `bleng:default` → the whole command list.

A resolved `begin*` is a **submission**, and the matching `wait*` is the **BLE fact**. A rejected
promise is a `Failure` — `{ domain, code, message }`, the same projection the React Native surface
returns (there it arrives as a `{ failure }` arm; a Tauri command rejects with the object itself).
`code` is stable and `message` is display only; `domain` is `input`, `submission`, `operation`,
`observation`, `delivery` or `lifecycle`.

| Command | Answer |
|---|---|
| `initialize`, `status` | `StartView` (platform, adapter, live links, subscriptions, scan session) |
| `shutdown` | `Record<string, number>` — the resources the owner retired; every value must be zero |
| `begin_adapter_control` | once the platform accepted the request; state arrives on `adapter_next` |
| `begin_scan` → `wait_scan_started` | `{ session }`; advertisements + end pulled with `scan_next` |
| `begin_scan_stop` | the stop command's typed terminal |
| `begin_connect` / `begin_auto_connect` → `wait_connect` | `{ connection }` |
| `connection_end` | the retained end, `reason`/`by` included |
| `begin_disconnect` | the disconnect command's terminal |
| `begin_discover_gatt` | `{ session, services }` — a new session per discovery |
| `begin_read_/begin_write_characteristic`, `begin_read_/begin_write_descriptor` | base64, exactly as the BLE contract carries bytes |
| `begin_read_rssi`, `begin_query_mtu`, `begin_request_mtu` | the platform's own values, never an echo |
| `begin_set_connection_priority`, `begin_gatt_cache_refresh` | acceptance only |
| `begin_bond`, `begin_remove_bond` (+ `bond_next`) | the platform's bond receipt, plus progress |
| `begin_device_query`, `adopt_peripheral`, `begin_companion_association` | inventory records / the association receipt |
| `begin_companion_presence` (+ `companion_presence_next`) | presence transitions |
| `begin_subscription` → `wait_subscription_enabled` | `{ subscription, actual_mode }`; values on `subscription_next` |
| `begin_disable_subscription` | the disable command's terminal |
| `wait_operation`, `cancel_operation` | the terminal of any plain submission / the typed cancel receipt |

## Dependency direction

```toml
bleng-host = { path = "../../crates/bleng-host" }   # assemble one owner + typed operations
bleng-protocol  = { path = "../../crates/bleng-protocol" }    # the DTOs and labels a consumer renders
```

It never depends on `examples/desktop/*`, and it does **not** depend on `bleng-server`: leases,
carriers and multi-client policy are the *application* layer, and a plugin is already inside the
process. Types the adapter needs are re-exported by `bleng-host`, so this crate names no
`blehub`/`bleng` type directly.

## Host app integration

```rust
let app = tauri::Builder::default()
    .plugin(tauri_plugin_bleng::init(Backend::Apple))  // or Backend::Fake
    .build(tauri::generate_context!())?;
app.run(|app, event| {
    if matches!(event, tauri::RunEvent::Exit) {
        let snapshot = tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(app))?;
        eprintln!("bleng: resources at exit: {snapshot:?}");
    }
});
```

`shutdown` takes the owner exactly once and reports the supervisor's native resource snapshot; a
second call is a no-op. Dropping the state instead would release the owner *without* proving
resource-zero, which is why the call is explicit. After it, every command refuses with
`bleng.closed` instead of waiting for an owner that will never arrive.

Grant the permission in the app's capability:

```json
{ "identifier": "default", "windows": ["main"], "permissions": ["core:default", "bleng:default"] }
```

## Tauri mobile

The same crate, with a different *who creates the backend*:

- a host that can name a backend itself (the desktop window): `init(Backend)` assembles the owner
  during `setup`;
- a phone: `init_deferred()` installs an empty state, and the app keeps its platform backend
  (a `CBCentralManager` on iOS, the app's own `BluetoothManager` and permission results on
  Android) and calls `deliver_backend(&app, host)` once. Until then every command *waits* rather
  than failing, so a page that loads before the platform callback simply resolves later.

The adapter's mobile story is a **deferred owner, not a second API**: the command surface, the
lane cursors and `guest-js` are the ones the assembled host serves.

Status, as a checklist, so it cannot be mistaken for a pass:

| Piece | State |
|---|---|
| deferred owner (`init_deferred` + `deliver_backend`); commands wait instead of failing | **done**, covered by a mock-runtime test |
| no dependency on `bleng-server` or a daemon's carriers | **done** |
| `tauri::mobile_entry_point`, per-platform backend ownership | **done** in `tests/consumers/tauri-bleng` (one crate: desktop, iOS, Android) |
| a device pass | **Android passed (2026-11-28)** on a OnePlus PHB110: owner installed, `adapter=powered_on`, and a host-driven scene scanned, connected, discovered 21 characteristics and read the fixture — [report](../../docs/testing/reports/2026-11-28-tauri-android-bootstrap.md). **iOS**: simulator assembly only (`bootstrap=installed`), no radio |

## Features

| Feature | Effect |
|---|---|
| `dev-fake-backend` | `Backend::Fake` exists, built from `testkits/blehub-testkit`'s `environment` half. Never touches a radio; not RF evidence. **Off by default**: a host app must not inherit an in-memory backend from an adapter, and no host library ships one. The quickstart (`examples/tauri-quickstart`) and the workbench (`tests/consumers/tauri-bleng`) opt in. |
| `apple-backend` | `Backend::Apple` links the Swift backend through `platforms/apple-host` (macOS). Requires a Swift toolchain and the **bindings-only** UniFFI staging. |

Without `apple-backend` the Apple choice is still accepted at the API and fails at assembly with the
host's typed `NotLinked` error — never a silent fallback to the fake.

## Build and test

This crate is its **own workspace** (`[workspace]` in `Cargo.toml`): a plugin built as a path
dependency must not rewrite the consuming repository's `Cargo.lock` with Tauri's graph.

```sh
pixi run cargo test  --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --features dev-fake-backend  # 30 tests
pixi run cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets
pixi run just tauri::plugin-lint
```

The tests use `tauri::test::MockRuntime`, so the production setup hook, managed state and command
bodies run without a window or a display. Every one of the 39 commands is driven at least once,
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
- The previous low-level plugin (`tauri-plugin-blehub`) and its example were retired on 2026-11-28:
  history in git, not a template, and not a pass.
