# Desktop lane: daemon, Tauri quickstart, and the shared dashboard

A **sample** desktop lane for BleHub, macOS-first: the `bleng-desktop` CLI/daemon plus a Tauri
quickstart app, both consuming the same Rust stack and the same React + Astryx dashboard. The
automated Tauri workbench is a consumer, not a sample: `tests/consumers/tauri-bleng`.

It is **not** a product and **not** a published ABI:

- nothing here is packaged, signed, notarized or released — `tauri::quickstart-bundle` stays an
  optional human demo step and is not part of any gate;
- no crate here is published (`publish = false` at the workspace level), and none of them is
  part of the frozen ABI;
- the reusable half lives in `crates/`, the runnable sample in `examples/`, and the framework
  adapter in `integrations/` — so an adapter never depends on a sample.

## Ownership

| Path | Crate | Role |
|---|---|---|
| `crates/bleng-protocol` | `bleng-protocol` (internal) | The one typed client protocol (`ClientRequest` / `ServerFrame`) and its codec, shared by the daemon, the CLI and the Tauri plugin |
| `crates/bleng-host` | `bleng-host` (internal) | Composition root: backend selection, supervisor assembly, lifecycle, typed BLE operations |
| `crates/bleng-server` | `bleng-server` (internal) | The daemon: protocol dispatch, leases/grace/reattach, carriers (UDS, stdio, loopback HTTP+WS, memory pipe), fan-out |
| `examples/desktop/cli` | `bleng-desktop-cli` (bin `bleng-desktop`) | The front end: one-shot CLI plus the `serve` daemon, and the launchd declaration |
| `examples/desktop/cli/tests` | — | Integration tests that spawn the real binary (CLI ↔ daemon) |
| `crates/bleng-server/src/client.rs` | — | The one-shot session client (`bleng-desktop status|discover|gatt|…`), i.e. what an editor plugin does |
| `examples/tauri-quickstart` | `bleng-tauri-quickstart` (bin `bleng-tauri-quickstart`, standalone workspace) | The Tauri **usage quickstart**: one desktop window, no scene apparatus |
| `tests/consumers/tauri-bleng` | `bleng-tauri` (lib `bleng_tauri_lib`, desktop bin `bleng-desktop-window`, standalone workspace) | The Tauri **workbench**: the same plugin on macOS/iOS/Android, with the scene executor and the pinned surface |
| `frontends/dashboard` | pnpm project | The shared front end (React + TypeScript + Astryx/StyleX), consumed by the daemon, the quickstart and the workbench. One view per connection, shown one at a time |
| `frontends/dashboard/src/transport.ts` | — | The only place that knows how frames travel: WebSocket in the daemon's page, and `tauri.ts` (typed plugin calls folded back into frames) in a Tauri webview |
| `frontends/dashboard/src/tauri.ts` | — | Sample-level adapter from the plugin's typed API (`@blengine/tauri-bleng`) to this dashboard's frames; a real Tauri app would call `@blengine/tauri-bleng` directly |
| `tests/scenes` | — | Canonical scene plans and evidence rules. Neither app embeds a plan; a plan is a test asset |

### Layers (front end / back end)

| Layer | Owns | Must not own |
|---|---|---|
| `crates/blehub`, `bleng`, `bleng-supervisor` | contracts, BLeng runtime, recovery, resource-zero | transport, clients, UI, per-client policy |
| `crates/bleng-host` | assembling **one** BLE owner: backend choice, supervisor assembly, typed operations (scan/connect/GATT/descriptor/notifications/link facts/bonds/inventories/adapter) | transport, protocol framing, clients, UI, timers, canonical state |
| `crates/bleng-server` | the daemon: typed protocol, carriers, leases/grace/reattach, per-client bounded queues, fan-out. Embeds **no** UI | BLE semantics, a second assembly path, a dashboard |
| `examples/desktop/cli` + `frontends/dashboard` | **front ends**: CLI/dashboard | any BLE logic of their own |
| `integrations/tauri-plugin-bleng` | the framework adapter (Tauri ↔ the protocol) | BLE logic, a second protocol, any dependency on `examples/` |

So the order is **backend first, front ends second**, and the split is real:

- `host` is the backend core — one library that knows how to assemble and drive a BLE
owner. It has no idea that clients, sockets or a browser exist.
- the daemon owns transport and multi-client policy, and forwards typed operations to
  the host. It never re-implements a BLE operation.
- the **CLI is a front end**. `status` and `discover` are pure clients of a running
daemon; `scan` and
  `doctor` embed the same backend in-process for one-shot use, because paying for a
  daemon is unnecessary when the process is going to exit anyway. Neither path has its
  own BLE code.
- the **browser is a front end** over the WebSocket carrier, and an editor plugin is a
front end over stdio/UDS. The browser front end has an automated real-browser lane
(`desktop::desktop-e2e`, Playwright + system Chrome); the window does not, because a
`WKWebView` has no WebDriver/CDP endpoint.
- the **Tauri plugin** is one more front-end carrier over the same `host`; two Apps consume it,
  `examples/tauri-quickstart` (quickstart) and `tests/consumers/tauri-bleng` (workbench).

### Where new code goes

| You are adding | It goes in |
|---|---|
| a transport, lease/queue policy, carrier | `crates/bleng-server` |
| a protocol frame or wire field | `crates/bleng-protocol` (+ daemon + UI types + `PROTOCOL_VERSION`) |
| a BLE operation the desktop lane should expose | `crates/bleng-host` (+ protocol + UI) |
| a screen, control or rendering rule | `frontends/dashboard` |
| a framework adapter (Tauri plugin, RN) | `integrations/*` |
| a runnable Tauri host app | a quickstart goes in `examples/tauri-quickstart`; a test host goes in `tests/consumers/tauri-bleng` — both consume the plugin, so they are apps, not adapters |
| a Tauri scene plan or an evidence rule | `tests/consumers/tauri-bleng` — the workbench's executor accepts any plan path and owns none |
| a new contract, DTO, handle or error | `crates/*` — ABI review, snapshot update, its own report |

### Tauri: one plugin, one window

Two different things, two different homes:

- **the plugin** — `integrations/tauri-plugin-bleng` (a standalone workspace, so Tauri's
  dependency graph never enters the root `Cargo.lock`). It is a **typed** adapter: one named
  command per BLE step (`initialize`, `scan_begin`, `connect` + `connect_wait` + `cancel`,
  `discover_gatt`, `subscribe`, …), a promise per terminal, a `Channel` per lane, and two window
  events for what is global (`bleng://adapter`, `bleng://connection` — a link's `connected` and
  `ended` facts, in order, on one topic). Its `setup` hook
  assembles `bleng_host::Host` — the same owner the CLI and daemon use — so there is no
  protocol and no session in between. `guest-js/` is its typed JS face.
- **the window** — two Apps: `examples/tauri-quickstart` (bin `bleng-tauri-quickstart`) is the usage quickstart, and
  `tests/consumers/tauri-bleng` (bin `bleng-desktop-window`) is the automated workbench. Both
  register the plugin, embed `frontends/dashboard/dist` as `frontendDist`, grant
  `bleng:default` to the `main` window, and release the owner on `RunEvent::Exit`; only the
  workbench has `--scene` and the mobile shells.

Why the plugin depends on the *composition root*: `bleng-host` is how one owner is assembled
and driven, whether the caller is a daemon, a CLI or a webview. A plugin that re-assembled its
own host would be the second assembly path this lane exists to avoid — and a plugin that spoke
the daemon's protocol would need `bleng-server`, i.e. an adapter depending on application
policy it does not run.

The UI, the protocol types and the reducer are shared unchanged; `transport.ts` picks the
carrier from `__TAURI_INTERNALS__`, and `tauri.ts` folds the plugin's typed answers into the
frames this dashboard already understands.

### Where the code lives, and the one dependency rule

| Directory | Means | Example |
|---|---|---|
| `crates/` | reusable Rust library, `publish = false`, not part of the frozen ABI | `bleng-{protocol,host,server}` |
| `frontends/` | a UI package shared by samples and test hosts (React + Astryx is the standard) | `frontends/dashboard` |
| `examples/` | a runnable sample; built and tested, never released | `examples/desktop/cli`, `examples/tauri-quickstart` |
| `tests/consumers/` | a self-contained test host; consumes packages, never `examples/` | `tests/consumers/tauri-bleng` |
| `integrations/` | a framework adapter | `integrations/tauri-plugin-bleng` |

The rule is one-way: **an adapter, a UI package and a sample may depend on `crates/`; `crates/`
never depends on `examples/` or `integrations/`.** `frontends/dashboard` may depend on `crates/`
and `integrations/` but never on `examples/` or `tests/consumers/`; a consumer may consume
`frontends/` but never `examples/`. The Tauri plugin used to path-depend on
`apps/desktop/server`, i.e. an adapter depended on a sample; the reusable half was moved
to `crates/` so the arrow only points down. Nothing under `crates/bleng-{protocol,host,server}` is a
contract: they own no DTO that a foreign language binds to, and none of them is
snapshotted.

Three things fall out of that split:

- the **session library** embeds no UI. A dashboard is passed to
  `serve::serve_config_with_dashboard` by whoever built one (the sample CLI generates the
  asset table in its own `build.rs`);
- the **plugin** depends on the three crates only, so it can be consumed by a window app,
  a different host app, or (later) a mobile target without dragging a sample along;
- the **Apple backend** is a plain Rust `BleBackend` from `platforms/apple-rust`, selected by
  `bleng-host`'s `apple-rust-backend` feature. No Swift toolchain, no UniFFI staging and no
  `@_cdecl` launcher: the host constructs `AppleBackend` directly, so a library never needs to
  build a sample and the process that links the crate is the only owner of the radio.

### Mobile, and why the plugin is shaped this way

Tauri 2 plugins also target iOS/Android. The plugin therefore depends on a *library*,
not on a daemon binary or a sample, and it takes the backend as an argument
(`tauri_plugin_bleng::init(Backend)`), so a future mobile host reuses the same adapter
with its own platform backend.

`bleng-server`'s **socket carrier** and `client` are `cfg(unix)` today; the
portable half (`Daemon`, `serve_stream`, `serve_stdio`, `inproc`, `protocol`) carries no
Unix assumption, which is what the plugin compiles against. iOS and Android are Unix
targets anyway. Windows has **not** been built: the portability is structural, not
verified, because no Windows target is installed here.

Both crates depend on `crates/blehub`, `crates/bleng` and `crates/bleng-supervisor`. They
**do not** go through `blehub-uniffi` / `bleng-uniffi`; that image exists for backends still
implemented in a foreign language (today only the Swift Apple backend on the RN iOS lane). The
Apple backend they use (`platforms/apple-rust`) is a Rust `BleBackend` value and crosses no
boundary at all. The remaining foreign edge, and its retirement, is recorded in
[`backend-ffi-seams.md`](../../docs/research/cross-cutting/backend-ffi-seams.md).

The app-facing surface is **BLeng through `SessionSupervisor`**, never the
low-level `BleHub`. The supervisor owns the BLeng runtime, recovery policy,
`initialize`, and resource-zero shutdown; the host only picks a backend and
exposes the scan lane.

## Build and run

```sh
# from the repository root
pixi run just desktop::check
pixi run just desktop::test
pixi run just desktop::lint

# doctor: assemble, print capabilities + adapter snapshot
pixi run just desktop::cli-doctor

# scan for a few seconds against the development fake
pixi run just desktop::cli-scan 3
```

Directly:

```sh
cargo run -p bleng-desktop-cli --bin bleng-desktop -- doctor --backend fake
cargo run -p bleng-desktop-cli --bin bleng-desktop -- scan --backend fake --timeout 5
cargo run -p bleng-desktop-cli --bin bleng-desktop -- scan --backend fake --timeout 5 --json

# one-shot client against a daemon that is already running
cargo run -p bleng-desktop-cli --bin bleng-desktop -- status --socket /tmp/blehub.sock

# editor-plugin carrier: one client on stdin/stdout (frames on stdout, logs on stderr)
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --stdio
```

`status` never assembles a second host: it connects to the running daemon, asks
`hello`, and leaves the lease. That is the same path an editor plugin takes.

## CLI as a client (daemon required)

`blehub` is also a complete front end for a running daemon: every GATT operation the
dashboard can do is reachable from a shell, one lease per invocation.

```sh
bleng-desktop serve --backend apple --socket /tmp/blehub.sock       # one owner
bleng-desktop serve --backend apple --verbose                       # same, plus lifecycle lines

bleng-desktop gatt --name BleHubMultiRfV2DK                          # tree + ids
bleng-desktop read --name BleHubMultiRfV2DK fff30000                 # "BleHub" (42 6c 65 48 75 62)
bleng-desktop write --name BleHubMultiRfV2DK fff10000 --hex 68656c6c6f
bleng-desktop subscribe --name BleHubMultiRfV2DK fff20000 --count 3 --timeout 10
bleng-desktop devices connected --service fd600000-0000-4000-8000-000000000000
bleng-desktop devices companion                                      # the platform's companion list
bleng-desktop companion --service fd600000-0000-4000-8000-000000000000  # association (macOS refuses)
bleng-desktop adapter                                               # snapshot
bleng-desktop adapter off                                           # acceptance, not state
bleng-desktop discover --service 1815 --timeout 5                   # advertise only that service
bleng-desktop discover --name-prefix BleHub --min-rssi -70 --json   # filters reach the radio
bleng-desktop gatt --name BleHubMultiRfV2DK --auto-connect          # standing link (real backends wait; the dev fake refuses)

bleng-desktop agent install --backend apple                         # write the launchd plist
bleng-desktop agent status                                          # installed? answering?
bleng-desktop agent uninstall                                       # remove the plist
```

Every command takes `--socket`, `--json` and either `--peripheral <id>` (from
`blehub scan --json`) or `--name <substring>`, which scans, resolves and connects inside
the same lease. Characteristic UUIDs accept the 16-bit short form: `fff1` resolves the
Bluetooth base alias and `fff3` resolves a custom 128-bit UUID's leading 32 bits; an
ambiguous match is an error that asks for `--service`, never a guess. The commands are
one-shot: the link is opened and closed inside the invocation, so `devices connected`
only sees connections held by *other* leases (the window, the Tauri plugin).

These are front ends — `crates/bleng-server/src/client.rs` owns the flows, none of them
assembles a host or re-implements a BLE operation. Tests: library-level flows over a real
Unix socket and seven process-boundary CLI tests (`examples/desktop/cli/tests/cli_client.rs`);
the launchd declaration has its own boundary tests (`tests/cli_agent.rs`).

## The daemon as a login item (macOS)

A daemon that a terminal started is the wrong responsible process for Bluetooth: the TCC
grant belongs to the terminal, and the daemon dies with the shell. `bleng-desktop agent` owns the
declaration for a per-user launchd job instead.

```sh
bleng-desktop agent install --backend apple     # writes ~/Library/LaunchAgents/dev.blengine.desktop.plist
bleng-desktop agent status                      # plist installed?  daemon answering?
bleng-desktop agent uninstall                   # removes the declaration only
```

`install` writes the plist and prints the exact `launchctl bootstrap gui/$(id -u) "…"`
command — it **never runs it**, because loading a login item changes which process owns the
Bluetooth grant. launchd reads `~/Library/LaunchAgents` at login, so the same file also makes
the daemon come back after a reboot. `status` reports two separate facts (the file exists,
a daemon answers) rather than one guess, using the same one-`hello` probe that a second
`serve` uses to name the live owner.

The plist records, at install time: the absolute binary that ran `install`, `serve
--backend <chosen>`, and a pinned socket at
`~/Library/Application Support/blehub/desktop.sock` (stable across reboots, unlike `$TMPDIR`,
and private because its directory is `0700`). It keeps a crashed daemon alive
(`KeepAlive{SuccessfulExit:false}`) without fighting an intentional stop, runs as
`ProcessType Interactive` so launchd does not throttle Bluetooth callbacks, and sends both
streams to `~/Library/Logs/blehub/`. A socket path longer than a Unix socket address allows
(103 bytes) is refused at install time with `--socket` in the message, instead of producing
a job that could never start.

Two things the install cannot do for you, both measured on 2026-11-28:

- **The first start asks for Bluetooth.** The agent is a different responsible process from
your terminal, so the terminal's grant does not carry over: `tccd` prompts for
`kTCCServiceBluetoothAlways` and the daemon waits (no socket) until someone answers. Answer the
dialog, or add `blehub` in System Settings → Privacy & Security → Bluetooth.
- **Install from a release build at a stable path.** A debug binary under `.work` is
overwritten by the next `cargo build` (the Apple-linked build uses its own
`.work/cargo-target/apple-rust` target directory for exactly this reason), so the job can start
crash-looping; `agent status` points at the job's log when nothing answers. An unsigned rebuild
at the same path is also a new TCC identity, so the prompt returns.

`BLENG_DESKTOP_SOCKET` is the environment fallback for `--socket` on every command, which is why the
install prints one `export` line: from then on `blehub status|discover|gatt` reach the
agent's daemon without repeating the path.

## Tauri window

The window is the same dashboard, the same protocol and the same dispatch — one process,
no daemon, no socket, no token. Build it with its own manifest path (it is a standalone
workspace):

```sh
# 1. the webview's assets are a compile-time input
pixi run just desktop::web

# 2. type-check, build, or build-and-run
pixi run just tauri::workbench-check
pixi run just tauri::workbench-run fake        # or: tauri::workbench-run apple

# 3. the Apple-linked build (see the next section)
pixi run just tauri::apple-window-gate
```

`pixi run` exports `CARGO_TARGET_DIR=.work/cargo-target`, so both the daemon and the window
land in `.work/cargo-target/debug/`; an out-of-pixi `cargo build` uses the workspace-local
`target/` instead. The recipes always run from the repository root and resolve binaries
through `CARGO_TARGET_DIR`, so a verify step never inspects a stale copy.

`BLENG_DESKTOP_BACKEND` is `fake` or `apple-rust`; without it, a build with
`--features apple-rust-backend` selects the real CoreBluetooth backend and every other build
selects the fake. `apple` and `macos` are accepted as older spellings of `apple-rust`. An unknown
value exits `2` instead of silently choosing a backend.

Everything below `src/main.rs` is the plugin's:

- `integrations/tauri-plugin-bleng` assembles the owner in its setup hook and exposes typed
  commands plus `bleng://adapter` / `bleng://connection`;
- `examples/tauri-quickstart/capabilities/default.json` grants `bleng:default` (the plugin's whole typed
  command surface) to the `main` window — the ACL key is `bleng`, the crate name minus `tauri-plugin-`;
- `examples/tauri-quickstart/icons/icon.png` is generated by `tools/make_desktop_icon.py`
  (`pixi run just tauri::icon-check`);
- `tauri.conf.json` pins `frontendDist: ../../frontends/dashboard/dist` (relative to the config
  file) and no `devUrl`/`beforeDevCommand`: `build.rs` refuses a build without `custom-protocol`,
  so this app has no Tauri dev server (the port `5173` that
  `frontends/dashboard/vite.config.ts` pins belongs to `tests/consumers/tauri-bleng`).

What the automated gates prove: the plugin's setup, command, `Channel` and emit paths run
against `tauri::test::MockRuntime`; the sample's Tauri transport calls the typed commands
through the real `@tauri-apps/api`; `tauri::scenes` drives the dashboard inside a real window
over `guest-js`; the capability resolves at build time; the binary links. What
they do not prove — and a human must: window creation, webview asset loading, the real
IPC crossing, and any radio.

## Backends

- `fake`: the simulated radio from `testkits/blehub-testkit` (`environment`), which this sample links itself. It advertises
  one fixed peripheral, accepts a connection to it, exposes one GATT
  service/characteristic with its own CCCD (`2902`), echoes writes on read, flips the
  CCCD when a subscription is enabled, reports RSSI/MTU/priority/refresh, bonds and
  un-bonds the peer, answers the `connected`/`bonded` inventories (and refuses
  `companion`), toggles its radio, and drops the link passively for peripheral `99`.
  **It never touches a radio and is not RF evidence.** Use it only to exercise
  plumbing.
- `apple` / `macos` / `apple-rust`: the production CoreBluetooth backend from
  `platforms/apple-rust`, implemented in Rust with `objc2`. It is linked only when the host is
  built with the `apple-rust-backend` feature on an Apple target. `Host::assemble` constructs
  `AppleBackend` directly and hands it to the supervisor; there is no `@_cdecl` launcher and no
  `deliver_backend`. Without the feature, an Apple build returns a typed `NotLinked` error (never a
  silent fake fallback).

Building the Apple path needs no Swift toolchain and no UniFFI staging — only an Apple target and
the feature. The binary still needs the Mac's Bluetooth permission, which is a TCC decision the
first run asks for.

```sh
# CLI: build the Apple-linked binary (own target directory, no Swift)
pixi run just desktop apple-rust-build

# window: the same link for `bleng-desktop-window`
pixi run just tauri::apple-window-gate
```

TCC attribution, signing, launching the window and any radio run stay human/device steps;
`cargo check` type-checks the Rust side without linking. Report:
[`2026-11-27-desktop-apple-window-link.md`](../../docs/testing/reports/2026-11-27-desktop-apple-window-link.md).

`doctor` prints the backend's `capabilities()` and the supervisor's first observed
adapter snapshot (start-up already ran `initialize`, so the snapshot is a real
observation, not a guess).

## Two-phase semantics

`begin_scan` returning `Ok` only means the command was **accepted**. The typed
start result and every advertisement arrive separately:

- `ScanHandle::wait_started` — the single-consumer scan session result;
- `ScanHandle::next_event` — advertisements and the lane terminal (cancel-safe;
  dropping it for a caller deadline never stops scanning).

`stop_scan` submits the stop and waits for its typed terminal. `shutdown`
validates native resource retirement and returns the resource snapshot.

## Serve (daemon)

`bleng-desktop serve` owns one `Host` (one supervisor/BLeng/backend) and can expose
it over two carriers **at once**. Both share one typed protocol and one lease
state, so a client can move between them and reattach:

| Carrier | Enabled by | Framing |
|---|---|---|
| Unix domain socket | `--socket <path>` (default `$TMPDIR/bleng-desktop-window.sock`); disable with `--no-socket` | `u32` big-endian length + one JSON object |
| stdio | `--stdio` (one client on stdin/stdout, for editor plugins) | same length-prefixed JSON |
| Loopback HTTP + WebSocket | `--http <addr>` (e.g. `127.0.0.1:7654`, `127.0.0.1:0` for any port) | one JSON object per WebSocket message |

The protocol lives in `crates/bleng-protocol/src/lib.rs` (`ClientRequest`,
`ServerFrame`, `PROTOCOL_VERSION = 5`) and is not the public BLE ABI.

The Unix socket file is forced to `0600`: connecting to a Unix socket needs write
permission on it, so ownership *is* the access boundary there (no token needed, and
no network stack involved). The HTTP carrier has no filesystem boundary, which is why
it carries the token/Origin checks instead.

- client: `hello{protocol_version, client_id?}`, `status`, `cancel{operation?}`,
  `scan_start{millis?, filters?}`,
  `scan_watch`, `scan_stop`, `connect{peripheral, auto_connect?}`, `disconnect{connection}`,
  `discover_gatt{connection}`, `read_characteristic{connection, session, characteristic}`,
  `write_characteristic{..., value(base64), write_type}`,
  `read_descriptor{..., descriptor}`, `write_descriptor{..., value(base64)}`,
  `read_rssi{connection}`, `query_mtu{connection}`, `request_mtu{connection, mtu}`,
  `set_connection_priority{connection, priority}`, `refresh_gatt_cache{connection}`,
  `create_bond{connection, pin?}`, `remove_bond{connection}`,
  `query_devices{kind, services?}`, `associate_companion{service_uuids?, display_name?}`,
  `set_adapter_enabled{enabled}`,
  `subscribe{..., mode}`, `unsubscribe{connection, session, subscription}`, `quit`
- server: `hello{protocol_version, contract_version, platform, adapter, client_id, scan, connections, subscriptions}`,
  `scan_started{session}`, `watching{session}`, `busy{owner}`,
  `event{peripheral, rssi, name, services}`, `scan_done{session}`,
  `stop_requested{session}`, `connected{connection}`, `disconnected{connection}`,
  `connection_ended{connection, by, message}` (passive end),
  `gatt{connection, session, services}`, `read{..., value(base64)}`, `written{...}`,
  `descriptor_read{..., value(base64)}`, `descriptor_written{...}`,
  `rssi{connection, rssi}`, `mtu{connection, mtu, max_write_*}`,
  `priority_set{connection, priority}`, `gatt_cache_refreshed{connection}`,
  `bond_state{connection, state}`, `devices{kind, devices}`,
  `companion_associated` (a receipt, not a device),
  `adapter{adapter}` and
  `adapter_set{enabled}` (acceptance; `adapter` is the state),
  `subscribed{..., subscription, actual_mode}`, `unsubscribed{subscription}`,
  `notification{..., value(base64)}`, `notification_ended{...}`,
  `cancel_result{operation, cancelled}`,
  `error{category, code, message}` (`category` is the closed `ErrorCategoryDto`, `code` open and
  `null` from the daemon), `bye`

`u64` ids travel as decimal strings; BLE byte payloads travel as base64; `mtu`
fields are absent when the platform does not report them (absent is not `0`).
`scan_start` takes optional `filters` (service UUIDs, name prefix, exact name, minimum
RSSI, company id, a manufacturer-data predicate, `allow_duplicates`). They are forwarded
to the platform's scan predicate, not applied to the delivered stream: a peer the radio
excludes never produces an `event` frame, and an unusable filter is a `request` error
instead of a silently unfiltered scan. Omitting `filters` is the unfiltered scan older
clients already sent, so the frame stays protocol version 2.
`connect` takes an optional `auto_connect` (default `false`): `false` is one-shot,
`true` asks for a standing "connect whenever the peer appears" link. Both real platforms express
the standing request by **waiting** (Android `connectGatt(autoConnect=true)`, macOS/iOS CoreBluetooth
`connect` stays pending), so they accept it; only the dev fake, which has no standing model, refuses
with a typed error (`backend does not support this operation: …`) rather than silently connecting
once. Neither platform reconnects after an established link ends.

**Cancellation.** While a request is waiting on an operation, the daemon keeps reading:
`cancel{operation?}` is answered at once with `cancel_result{operation, cancelled}`, every
other request is queued (bound 64) and runs afterwards in arrival order, and `quit` ends the
session. `cancel_result` says whether the *platform accepted* the cancellation; the
operation's own terminal still follows, and cancelling is never recorded as a rollback. A
cancel with nothing in flight answers `{operation: null, cancelled: false}`; requests that
await an operation are dispatched one at a time across leases, so one client can never cancel
another's.

**Companion association** is a platform receipt, not a device and not a link: the answer is
`companion_associated`, and `query_devices{kind: "companion"}` is the list. macOS and the dev
fake have no companion-device manager and refuse with a typed error; `device_profile` and
`notify_on_device_nearby` are not exposed, because the latter grants the app a wake-up
privilege a host must opt into itself.

Adapter state is unsolicited: any client may receive an `adapter` frame at any time,
so it must never be used as the answer to a request. A peer
that drops a link reaches the client as `connection_ended{by:"unrequested"}`;
grace expiry or eviction tears a lost lease's subscriptions and connections down
best-effort (disable first, then disconnect). `scan_started` / `watching` are
dispatch acceptance, never BLE success. A client identity is established with
`hello` (`client_id`); an abrupt disconnect enters a grace window (`--grace-ms`,
default 15000) and a reconnect with the same id reattaches (keeping scan
ownership/observation). Grace expiry for an owner stops that scan. `--once`
serves one UDS client then exits (used by tests). Each client has a bounded
outbound queue; a client whose queue overflows is evicted fail-closed (its
connection closes, and its scan stops if it was the owner), and a stalled socket
write closes the connection.

### Diagnostics (`--verbose`)

A real desktop problem ("the daemon saw something I did not") needs an answer that is not
a packet capture. `bleng-desktop serve --verbose` writes **one compact line per lifecycle fact**
to stderr and nothing else:

| Event | Fields |
|---|---|
| `daemon.start` | `backend`, `grace_ms`, `queue` |
| `client.hello` | `id`, `version`, `reattach` |
| `client.grace` | `id`, `ms` |
| `client.expired` | `id`, `connections`, `subscriptions`, `scan` |
| `client.release` | `id` |
| `scan.start` | `id`, `session`, `window_ms` |
| `scan.stop` | `id`, `session` |
| `scan.busy` | `id`, `owner` |
| `scan.stop.rejected` | `id` |
| `connect` / `connect.failed` | `id`, `connection` / `error` |
| `disconnect` / `disconnect.failed` | `id`, `connection`, `error` |

Rules that keep it safe to leave on:

- **Never a payload or a peer address.** No characteristic or descriptor value, no bytes,
  no advertisement data — only ids, session numbers, counts and the typed error the caller
  already received. It answers "what did the daemon see?", not "what was on the wire".
- **stderr, always.** The `--stdio` carrier reserves stdout for length-prefixed frames, so a
  diagnostic on stdout would corrupt the editor-plugin channel; every line goes to stderr
  regardless of carrier.
- **Off by default.** Without `--verbose` the daemon is silent; the lines are for a specific
  investigation, not a log to ship.

### Browser carrier (loopback only)

The daemon serves its **own** dashboard at `/` and the protocol at `/ws`. The
The dashboard is a **React + TypeScript + Astryx/StyleX** app (`frontends/dashboard`): Node is
a *build-time* tool only — `pnpm run build` (or `just desktop::web`) emits `ui/dist`,
which `server/build.rs` embeds into the binary, so the shipped artifact runs no Node
and needs no build step. Without a UI build a placeholder page is embedded and `/ws`
still works.

There is no SPA routing: unknown paths are 404s. The bundle has no inline scripts, so
the strict CSP below holds. The page drives scan → connect → discover GATT → read /
write / subscribe, descriptor read/write (the peer's own CCCD), connected RSSI, MTU,
priority, GATT-cache refresh, bond/unbond, the inventories and radio on/off.

Transport is not hand-rolled: HTTP and WebSocket are **axum 0.8** (tokio's framework —
handshake, upgrade, framing, masking and ping/pong live in hyper/tungstenite), the
Unix-socket length prefix is `tokio-util`'s `LengthDelimitedCodec`, the CLI is **clap**,
and BLE byte payloads use the `base64` crate.

Start-up prints the URL to open:

```text
serve: http on http://127.0.0.1:7654
serve: open http://127.0.0.1:7654/#token=<token>
serve: token file /tmp/bleng-desktop-window.sock.token (0600)
```

Boundaries, all fail-closed:

- binding a non-loopback address is refused; there are no CORS headers;
- `Host` must be the loopback authority (DNS-rebinding defence) on every route;
- the WebSocket `Origin` must be this daemon's own page, so no other web page can
  drive the radio;
- the per-install token travels in `Sec-WebSocket-Protocol:
  blehub-token.<token>` — never in a URL — and the page receives it in the URL
  fragment (`#token=…`), which browsers never send to the server. The token file is
  written `0600` so CLI and editor plugins can read it.

A WebSocket `request` is dispatch acceptance, never BLE success; results arrive as
frames. The dashboard pins the client id in `sessionStorage`, so a dropped socket
reconnects with the same identity and reattaches to its lease. Adapter state is
unsolicited: the page updates the Host section whenever an `adapter` frame arrives,
and the radio buttons are a request whose actual result is that frame.

The page covers scan, connect, discover GATT, characteristic read/write,
subscribe/unsubscribe, descriptor read/write (the peer's own CCCD), connected RSSI,
MTU query/request, connection priority, GATT-cache refresh, bond/unbond, the
`connected`/`bonded` inventories, and radio on/off.

```sh
# build the dashboard once (Node is build-time only)
pnpm --dir frontends/dashboard install --frozen-lockfile && pnpm --dir frontends/dashboard run build

# dashboard + WebSocket on loopback, Unix socket as well (default)
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --http 127.0.0.1:7654
# browser carrier only
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve \
    --no-socket --http 127.0.0.1:7654
# Unix socket only (the earlier shape)
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --socket /tmp/blehub.sock
# stdio only (editor plugin)
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --stdio
```

## Boundaries

- The desktop host is an integration layer. `crates/blehub` stays hand-controlled;
  no runtime, worker, timer or canonical BLE state is added to the core crates.
- No Node runtime and no Node/napi binding lane. The desktop path is all Rust; the
  dashboard is plain static files served by the daemon.
- `scan` is a backend-level singleton; multi-client leases and reattach are live.
  `crates/bleng-host` is internal (`publish = false`). CLI and daemon reuse it via
  workspace path dependencies; nothing here needs publishing.

## What is deliberately out of scope

Because this is a sample, not a product:

- **no packaging, signing, notarization or release.** `tauri::quickstart-bundle` exists only to
  show the shape; it needs `cargo-tauri` (not installed here) and fails closed with the
  exact command. It is not part of `tauri::gate` or any other gate;
- **no publishing.** Every crate in this tree is `publish = false`, and nothing here is part
  of the frozen ABI;
- **no installed agent.** `bleng-desktop agent install` only *writes* the launchd plist;
  loading it is a human action, and the agent attribution (TCC) belongs to the daemon
  process, not to this sample.

## Next

The macOS lane is **functionally complete offline and re-verified on real RF**: 11 fake window
scenes and 7 Playwright browser tests pass, 8 radio scenes plus 2 peer-decided write faults pass
against the Mac controller and the DK pair, the daemon ships a launchd declaration and request
cancellation, and the host/daemon/CLI/UI cover every operation the contract exposes. What remains
is human/device gated:

1. ~~Launch the Tauri window by hand once and confirm the runtime handoff.~~ **Done (2026-11-28):**
   the window launches, the dashboard shows adapter state, quitting prints
   `bleng: resources at exit: …`, and the radio lane passes under the terminal's TCC grant
   (8 scenes + 2 write faults, report
   `docs/testing/reports/2026-11-28-desktop-real-rf-verification.md`, second pass). The previous
   low-level plugin (`tauri-plugin-blehub`), its archived example and its archived recipes were
   retired on 2026-11-28; the bundle's own TCC identity is still unproven (see below).
2. Windows and Linux: the portable half of `bleng-server` (`Daemon`,
   `serve_stream`, `serve_stdio`, `inproc`, `protocol`) is no longer Unix-gated, so the plugin
   and the daemon core are shaped to build there; the socket carrier and `client` still are.
   Nothing was built for Windows (no target installed), so this is structural, not verified.
3. A Flutter adapter is exploration only
   (`docs/research/integrations/flutter-integration-assessment.md`), not scheduled.

Known coverage gaps inside the implemented surface: multi-connection reattach is covered at
the daemon level (a lease holding two links is restored from `hello`) but not in a window
scene, and a real "cancel a stuck connect" needs a peer that accepts and never answers (the
fake has one; real hardware does not).
