# `bleng-desktop` — CLI, local daemon and MCP server

[English](README.md) · [简体中文](README.zh-CN.md)

`apps/bleng-cli` is the desktop application. Its Cargo package `bleng-desktop-cli` builds one
executable, `bleng-desktop`. Use it directly, run a shared daemon with `serve`, or let an MCP
client launch `mcp`. There is no separate daemon or MCP download.

## Download and run

On macOS arm64 (Apple Silicon), choose a [GitHub Release](https://github.com/VIDLG/blengine/releases)
that lists `bleng-desktop-<v>-macos-arm64.tar.gz`. This is the **sixth formal archive**, alongside
five SDK archives, `release.json` and `SHA256SUMS`. It is not a temporary Actions artifact or an SDK.
There is **no distribution signing or notarization**. Follow your Mac's security policy or build locally.

Download the CLI tarball and `SHA256SUMS` from the same release into an empty directory.
Replace `<v>` with the version without the tag's `v`. Verify just the CLI entry before extracting:

```sh
archive='bleng-desktop-<v>-macos-arm64.tar.gz'
awk -v file="$archive" '$2 == file {print $1 "  " file}' SHA256SUMS | shasum -a 256 -c - &&
  tar -xzf "$archive" &&
  cd "${archive%.tar.gz}" &&
  ./bleng-desktop --help
```

Expect `OK`, then the CLI help. This does not open Bluetooth. The directory also contains
`README.md`, `LICENSE` and `manifest.json`. Use the executable's absolute path or put it on `PATH`.

| Goal | Command |
|---|---|
| [Use MCP from DeepSeek Harness or Zed](../../examples/mcp/README.md) | Have the client launch `bleng-desktop mcp --backend apple`. Check `ble_info` first. Add `--allow-scan` only for authorized scans. |
| Use CoreBluetooth | `bleng-desktop doctor --backend apple --json` requires macOS Bluetooth permission. |
| Check the executable offline | `bleng-desktop doctor --backend fake --json` should report `backend: fake` and zero cleanup counts. Fake results are never RF evidence. |
| Scan offline without a daemon | `bleng-desktop scan --backend fake --timeout 5 --json` |
| Open the embedded Dashboard offline | `bleng-desktop serve --backend fake --http 127.0.0.1:7654` — open the printed URL, keeping its token private. Stop with Ctrl-C. |
| Query that daemon from another terminal | `bleng-desktop status --json` on its default socket, or use the [Rust client](../../examples/rust-client/README.md). |

## Ownership

```mermaid
flowchart LR
    subgraph Frontends["Desktop Front Ends"]
        CLI1["CLI Client"]
        CLI2["CLI One-Shot"]
        ED["Editor Plugin"]
        WEB["Browser Dashboard"]
        TW["Tauri Apps"]
    end

    subgraph Daemon["bleng-desktop serve"]
        SRV["crates/bleng-server"]
    end

    subgraph Core["Engine & Backends"]
        ENG["crates/bleng"]
        BACK["backends/apple | in-memory"]
    end

    CLI1 -->|"UDS 0600 (bleng-wire)"| SRV
    ED -->|"stdio (bleng-wire)"| SRV
    WEB -->|"127.0.0.1 WS + token"| SRV
    SRV --> ENG
    CLI2 -->|"in-process"| ENG
    TW -->|"tauri-plugin-bleng"| ENG
    ENG --> BACK
```

| Path | Crate | Role |
|---|---|---|
| `crates/bleng-core` | `bleng-core` (internal) | Canonical BLE contract, DTOs, scan filters and shared `@blengine/bleng-core` primitives |
| `crates/bleng-wire` | `bleng-wire` (internal) | The daemon client wire protocol (`ClientRequest` / `ServerFrame`) and `@blengine/bleng-wire`, shared by the daemon, the CLI and the dashboard |
| `crates/bleng` | `bleng` (internal) | Unified Tokio-native engine, per-command reservations, bounded observation lanes, resource-zero cleanup, and optional `provider` (`BackendChoice`) |
| `crates/bleng-server` | `bleng-server` (internal) | The daemon: protocol dispatch, leases/grace/reattach, carriers (UDS, stdio, loopback HTTP+WS), fan-out |
| [`crates/bleng-client`](../../crates/bleng-client/src/lib.rs) | `bleng-client` | `Channel` handles Unix socket or private transport and the `hello` handshake. `Session` routes typed commands, notifications and GATT invalidations. |
| [`crates/bleng-mcp`](../../crates/bleng-mcp/src/lib.rs) | `bleng-mcp` | Public `ble_*` tools over `rmcp` stdio, lease-scoped references, startup permissions and operation tickets. |
| `tools/bleng-dev-mcp` | `bleng-dev-mcp` | Developer catalog, evidence and offline test tools, only with `lab`. |
| `apps/bleng-cli` | `bleng-desktop-cli` (bin `bleng-desktop`) | Argument parsing, output, backend selection, `serve`, `mcp`, launchd declarations and Dashboard embedding. |
| `apps/bleng-cli/tests` | — | Integration tests that spawn the real binary. |
| `examples/tauri-quickstart` | `bleng-tauri-quickstart` (bin `bleng-tauri-quickstart`, standalone workspace) | The Tauri **usage quickstart**: one desktop window, no scene apparatus |
| `tests/consumers/tauri-bleng` | `bleng-tauri` (lib `bleng_tauri_lib`, desktop bin `bleng-desktop-window`, standalone workspace) | The Tauri **workbench**: the same plugin on macOS/iOS/Android, with the scene executor and the pinned surface |
| `frontends/dashboard` | pnpm project | The shared front end (React + TypeScript + Astryx/StyleX), consumed by the daemon and the Tauri workbench (`examples/tauri-quickstart` keeps its own minimal `ui/`). One view per connection, shown one at a time |
| `frontends/dashboard/src/transport.ts` | — | The only place that knows how frames travel: WebSocket in the daemon's page, and `tauri.ts` (typed plugin calls folded back into frames) in a Tauri webview |
| `frontends/dashboard/src/tauri.ts` | — | Sample-level adapter from the plugin's typed API (`@blengine/tauri-bleng`) to this dashboard's frames; a real Tauri app would call `@blengine/tauri-bleng` directly |
| `tests/scenes` | — | Canonical scene plans and evidence rules. Neither app embeds a plan; a plan is a test asset |

### Layers (front end / back end)

| Layer | Owns | Must not own |
|---|---|---|
| `crates/bleng-core`, `crates/bleng` | contracts, unified Bleng runtime, provider (`BackendChoice`), lanes, resource-zero | transport, clients, UI, per-client policy |
| `crates/bleng-wire` | the typed daemon protocol | BLE semantics, transport |
| `crates/bleng-server` | carriers, leases/grace/reattach, per-client bounded queues, fan-out | BLE semantics, a second assembly path, a dashboard |
| `apps/bleng-cli` + `frontends/dashboard` | **front ends**: CLI/dashboard | any BLE logic of their own |
| `integrations/tauri-plugin-bleng` | the framework adapter (Tauri ↔ `Bleng`) | BLE logic, a second protocol, any dependency on `examples/` |

So the order is **backend first, front ends second**, and the split is real:

- `crates/bleng` (with its `provider` module) is the engine core — one library that knows how to
  assemble and drive a BLE owner. It has no idea that clients, sockets or a browser exist.
- the daemon owns transport and multi-client policy, and forwards typed operations to
  `Bleng`. It never re-implements a BLE operation.
- the **CLI is a front end**. `status` and `discover` are pure clients of a running
daemon; `scan` and
  `doctor` embed the same backend in-process for one-shot use, because paying for a
  daemon is unnecessary when the process is going to exit anyway. Neither path has its
  own BLE code.
- the **browser is a front end** over the WebSocket carrier, and an editor plugin is a
front end over stdio/UDS. The browser front end has an automated real-browser lane
(`desktop::desktop-e2e`, Playwright + system Chrome); the window does not, because a
`WKWebView` has no WebDriver/CDP endpoint.
- the **Tauri plugin** is one more front-end carrier over the same `bleng` engine; two Apps consume it,
  `examples/tauri-quickstart` (quickstart) and `tests/consumers/tauri-bleng` (workbench).

### Where new code goes

| You are adding | It goes in |
|---|---|
| a server carrier or lease/queue policy | `crates/bleng-server` |
| client transport, handshake or one-shot flow | `crates/bleng-client` |
| a public BLE tool or capability scope / a developer-only MCP tool | `crates/bleng-mcp` / `tools/bleng-dev-mcp` |
| a protocol frame or wire field | `crates/bleng-wire` (+ daemon + UI types + `PROTOCOL_VERSION`) |
| a BLE operation the desktop lane should expose | `crates/bleng` (+ `bleng-wire` + `bleng-server` + UI) |
| a screen, control or rendering rule | `frontends/dashboard` |
| a framework adapter (Tauri plugin, RN) | `integrations/*` |
| a runnable Tauri host app | a quickstart goes in `examples/tauri-quickstart`; a test host goes in `tests/consumers/tauri-bleng` — both consume the plugin, so they are apps, not adapters |
| a Tauri scene plan or an evidence rule | `tests/consumers/tauri-bleng` — the workbench's executor accepts any plan path and owns none |
| a new contract, DTO, handle or error | `crates/*` — ABI review, snapshot update, its own report |

### Tauri: one plugin, one window

Two different things, two different homes:

- **the plugin** — `integrations/tauri-plugin-bleng` (a standalone workspace, so Tauri's
  dependency graph never enters the root `Cargo.lock`). It is a **typed, pull-only** adapter: one
  named command per BLE step (`initialize`, `begin_scan` + `wait_scan_started` + `scan_next`,
  `begin_connect` + `wait_connect` + `cancel_operation`, `begin_discover_gatt`,
  `begin_subscription` + `wait_subscription_enabled` + `subscription_next`, `adapter_next`,
  `connection_end`, …), with zero push event topics and zero Tauri `Channel`s. Its `setup` hook
  assembles `bleng::Bleng` — the same engine the CLI and daemon use — so there is no
  protocol and no session in between. `guest-js/` is its typed JS face.
- **the window** — two Apps: `examples/tauri-quickstart` (bin `bleng-tauri-quickstart`) is the usage quickstart (embedding its own minimal `ui/dist`), and
  `tests/consumers/tauri-bleng` (bin `bleng-desktop-window`) is the automated workbench (embedding `frontends/dashboard/dist`). Both
  register the plugin, grant
  `bleng:default` to the `main` window, and release the owner on `RunEvent::Exit`; only the
  workbench has `--scene` and the mobile shells.

The plugin, daemon and CLI use `bleng::provider::backend` to construct the selected backend
and `Bleng` to run BLE operations. A plugin that re-assembled its
own engine would be the second assembly path this lane exists to avoid — and a plugin that spoke
the daemon's protocol would need `bleng-server`, i.e. an adapter depending on application
policy it does not run.

The UI, the protocol types and the reducer are shared unchanged; `transport.ts` picks the
carrier from `__TAURI_INTERNALS__`, and `tauri.ts` folds the plugin's typed answers into the
frames this dashboard already understands.

### Where the code lives, and the one dependency rule

| Directory | Means | Example |
|---|---|---|
| `crates/` | reusable Rust libraries, not separately published | `bleng-{wire,server,client,mcp}` |
| `apps/` | the shipped desktop executable | `apps/bleng-cli` |
| `frontends/` | UI shared by the CLI and test hosts | `frontends/dashboard` |
| `examples/` | client configurations and usage examples, not release artifacts | `examples/rust-client`, `examples/tauri-quickstart` |
| `tests/consumers/` | a self-contained test host; consumes packages, never `examples/` | `tests/consumers/tauri-bleng` |
| `integrations/` | a framework adapter | `integrations/tauri-plugin-bleng` |

The application consumes libraries and embeds the built Dashboard. Neither the libraries nor
`frontends/dashboard` depend on `apps/`, `examples/` or `tests/consumers/`. The application does
not depend on examples or test hosts. The desktop libraries are outside the UniFFI snapshot boundary.

Three things fall out of that split:

- the **session library** embeds no UI. A dashboard is passed to
  `serve::serve_config_with_dashboard` by whoever built one (the CLI generates the
  asset table in its own `build.rs`);
- the **plugin** uses `bleng` and `bleng-core` directly on desktop and mobile.
- the **Apple backend** is a plain Rust `BleBackend` from `backends/apple`, selected by
  `bleng`'s `apple-backend` feature. No Swift toolchain, no UniFFI staging and no
  `@_cdecl` launcher: `bleng::provider` constructs `AppleBackend` directly, so a library never needs to
  build a sample and the process that links the crate is the only owner of the radio.

### Mobile, and why the plugin is shaped this way

Tauri 2 plugins also target iOS/Android. The plugin therefore depends on a *library*, not on a
daemon binary or a sample, and the app hands `init` the `BackendChoice` it resolved
(`tauri_plugin_bleng::init(choice)`), so a mobile host reuses the same
adapter with its own platform backend — on Android the plugin ships that platform half itself, so
a host asks for `BackendChoice::Android` and setup registers the Kotlin class first.

The Tauri plugin and `bleng-server` each depend on `crates/bleng-core` and `crates/bleng`.
Both use `BleBackend` directly. React Native and Flutter reach the engine via `bleng-ffi`.

The app-facing surface is the unified **`crates/bleng` engine** (`Bleng`), which owns the
Tokio runtime, operation reservations, bounded observation lanes, `initialize`, and resource-zero
`shutdown()`. `bleng::provider::backend` constructs the backend that `Bleng::open` initializes.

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

The default Cargo build links the fake backend. Pass `--backend fake` explicitly for offline use:
`serve` and `mcp` both default to `apple`. For CoreBluetooth on macOS, use the [Apple build](#backends).

```sh
cargo run -p bleng-desktop-cli --bin bleng-desktop -- doctor --backend fake
cargo run -p bleng-desktop-cli --bin bleng-desktop -- scan --backend fake --timeout 5
cargo run -p bleng-desktop-cli --bin bleng-desktop -- scan --backend fake --timeout 5 --json

# one-shot client against a daemon that is already running
cargo run -p bleng-desktop-cli --bin bleng-desktop -- status --socket /tmp/bleng-desktop.sock

# editor-plugin carrier: one client on stdin/stdout (frames on stdout, logs on stderr)
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --stdio
```

## Built-in MCP server

`bleng-desktop mcp` speaks the Model Context Protocol over stdio using the official Rust SDK. It is **not** `serve --stdio` (length-prefixed daemon frames), `agent` (macOS launchd management), or `nrfix gatt` (fixture NDJSON). The MCP client launches the same executable as a child. stdout is reserved for protocol messages. Discovery never opens a BLE owner or a fixture.

```sh
# Maintainers, with the existing dashboard dependencies prepared:
pixi run just test::agent
pixi run just desktop::cli-release
```

The second command embeds the Dashboard and MCP in one optimized binary at `.work/cargo-target/release/bleng-desktop` with the default Pixi setup. It includes the Apple backend on macOS. This builds a local candidate, not a release archive. On macOS arm64, `pixi run just package::desktop-cli` stages it for [release export](../../docs/research/integrations/packaging.md). Default MCP use needs no checkout, Python, Pixi, Node, daemon, account or model key.

### BLE session

Use the [DSH and Zed quickstart](../../examples/mcp/README.md) for client profiles and prompts. Choose one source per process. Bare `bleng-desktop mcp` selects Apple even when the build lacks Apple support. It never substitutes fake. MCP tool discovery and `ble_info` perform no Bluetooth or daemon I/O. They describe configuration, not availability.

`ble_info` returns `source`, `interactive`, `scanEnabled`, `serviceUuid`, `writeEnabled` and `subscribeEnabled`. `ble_status` can open a lease and trigger Bluetooth authorization. It reports the actual `backend`, adapter state and this lease's `connectionRefs` and `subscriptionRefs`, not global resource-zero. A daemon can use fake regardless of platform.

| Startup options | Access |
|---|---|
| None, `--backend apple` or `--daemon-socket PATH` | Only `ble_info`, `ble_status` and `ble_close`. Use either a local backend or a trusted Unix socket, never both. |
| `--allow-scan` | Add bounded `ble_scan` and `ble_list_devices`, without names or connection permission. The OS controls radio scan mode. |
| `--allow-service UUID` | Scan for peers advertising this service, connect, inspect the link, discover and read within the service. A filter does **not** authenticate a device. |
| `--allow-subscribe` | Enable subscriptions (changes the CCCD). Requires a service scope outside explicit local fake. |
| `--allow-write` | Separately enable acknowledged characteristic writes. Requires a service scope outside explicit local fake. |
| `--backend fake` | Explicit offline demo. Allows interaction and subscriptions without a service or subscription flag. Writes still require `--allow-write`. This exception never applies through a daemon. |

1. `ble_scan {"durationMs":1000}` returns up to 32 distinct peers with opaque `deviceRef`, RSSI, advertised services and connectability, not names, addresses or payloads. `ble_list_devices` returns only the last scan. Starting a new scan replaces these references.
2. `ble_connect {"deviceRef":"…","requestId":"link-1"}` returns an `operationRef`. Pass it to `ble_wait {"operationRef":"…","timeoutMs":12000}`. If `state` is `pending`, wait again. `ble_cancel` targets only that connect; inspect the original terminal even after `requested`.
3. On a live link use `ble_read_rssi` for signal strength and `ble_link_info` for MTU and PHY where available. Pass `connectionRef` to `ble_discover`. `ble_get_gatt` validates and returns the cached topology, including descriptor references, without rediscovering. Use a `characteristicRef` with `ble_read` or a `descriptorRef` with `ble_read_descriptor`. Successful rediscovery or invalidation revokes old attributes.
4. If enabled, call `ble_subscribe` with `characteristicRef`. Poll `ble_receive` with `subscriptionRef` (`quiet` is not an end), then `ble_unsubscribe`. Values use `valueBase64`. A delivery overflow closes the lease rather than skipping values.
5. If enabled, `ble_write` takes `characteristicRef`, `requestId` and `valueBase64` (≤512 decoded bytes). Wait for `written`. Writes with response only; writes cannot be cancelled. Recover a lost connect/write ticket with identical arguments and the same request ID. A timeout, dropped call or cancellation never guarantees rollback. Never repeat an uncertain write with a new ID.
6. `ble_disconnect` takes `connectionRef`. `ble_close` releases the lease and clears all tickets. A subsequent status or scan starts fresh. EOF also retires the lease; a shared daemon stays up.

One foreground exchange at a time; wait/cancel are independent. Limits per lease: 8 links, 128 characteristics and 256 descriptors per discovery, 16 subscriptions, 32 queued values per subscription, 64 connect/write tickets without eviction. Close before starting another batch. All tools advertise input/output schemas and annotations. Tool failures set `isError` and return `error.{domain,code,message,retryable,outcomeUnknown}`. No tool grants RF acceptance.

### Lab tools: source build only

Standard builds, including the release archive, have **no lab flags**. From the repository root,
build with `lab`, then point the MCP client at that build and grant only the options needed.
The developer tools are isolated in `tools/bleng-dev-mcp`. The feature alone grants none of them. To enable only the catalog among developer tools:

```sh
pixi run cargo build --locked -p bleng-desktop-cli --features lab
.work/cargo-target/debug/bleng-desktop mcp --backend fake --lab-catalog
```

| Lab build startup options | Additional tools |
|---|---|
| `--lab-catalog` or `--lab-root DIR` | `test_list_scenes` and `fixture_list_profiles` read the embedded testing catalog, not live devices. |
| `--lab-root DIR --evidence ALIAS=DIR` | Repeat `--evidence` to allow selected sealed attempts. `evidence_list_runs`, `evidence_verify` and `evidence_compare` use aliases, never caller-supplied paths. Each verification launches the existing verifier afresh (20 s budget); comparison covers scene order and coverage, not performance. `hostGate` remains `not_assessed`. |
| `--lab-root DIR --offline-tests` | `test_run` accepts only `engine`, `conformance`, `fixture-contracts`. Supply a `requestId`; repeating it with the same suite returns the retained job. `test_list_jobs` lists the last 32 jobs. Pass `jobId` to `test_job_status` or `test_cancel_job`. One active job, 180 s deadline. An MCP wait timeout is not proof of rollback. |

`--lab-root` means an explicitly trusted BLEngine development checkout with its locked Pixi environment already installed. The optional commands execute that checkout's code, not a Python MCP server. Evidence needs the reviewed wheel. No MCP tool flashes, pairs or starts managed RF tests. [Managed mobile tests](../../docs/testing/mobile-scene-lanes.md) remain operator-run. To review an intentional catalog change, run `pixi run python -m tools.rf.desktop_catalog --write`, inspect the generated JSON diff and rerun `test::agent`.

## JSON diagnostics for tools

Other scripts can pass `--json` to `doctor` or `status` instead of parsing human
output. On success, stdout contains one JSON object and a newline. On failure, the exit code
is nonzero and diagnostics go to stderr, with no partial object on stdout. Without `--json`,
both commands keep their human output.

`bleng-desktop doctor --backend fake --json` opens a local engine. It samples the adapter
before shutdown and emits the report only after `shutdown_checked()` succeeds. `cleanup`
contains the backend's resource counts under their original keys, all zero:

```json
{"adapter":{"connectionAuthorization":"authorized","scanAuthorization":"authorized","state":"poweredOn"},"backend":"fake","cleanup":{"callbacks":0,"connections":0,"pending_io":0,"peripherals":0},"contractVersion":9,"platform":"test"}
```

`bleng-desktop status --socket /tmp/bleng-desktop.sock --json` uses the running daemon's
`hello` and leaves the lease with `quit`. It never opens a local engine. Wire v13 reports
`backend` separately from `platform`. `scanActive` is a boolean,
not a session ID. With `bleng-desktop serve --backend fake --socket /tmp/bleng-desktop.sock`
running in another shell and no active scan:

```json
{"adapter":{"connectionAuthorization":"authorized","scanAuthorization":"authorized","state":"poweredOn"},"backend":"fake","contractVersion":9,"platform":"test","scanActive":false}
```

`contractVersion` is the numeric BLE contract revision, not the daemon protocol version.
`platform`, `adapter.state`, `adapter.scanAuthorization` and `adapter.connectionAuthorization`
use the contract's serialized enum strings. Neither JSON report includes tokens, addresses,
names, raw client/connection/session/device IDs or payloads.

## CLI as a client (daemon required)

`bleng-desktop` is also a complete front end for a running daemon: every GATT operation the
dashboard can do is reachable from a shell, one lease per invocation.

```sh
# Start the daemon in one shell. Add --verbose for lifecycle logs.
bleng-desktop serve --backend apple --socket /tmp/bleng-desktop.sock

# Run the clients in another shell.
export BLENG_DESKTOP_SOCKET=/tmp/bleng-desktop.sock

bleng-desktop adapter
bleng-desktop discover --timeout 5 --json
# Set PEER to the selected peripheral ID returned by this daemon.
bleng-desktop gatt --peripheral "$PEER"
bleng-desktop phy --peripheral "$PEER"

# Use UUIDs from the discovered tree (for fixtures, the frozen session profile).
bleng-desktop devices connected --service "$SERVICE_UUID"
bleng-desktop read --peripheral "$PEER" "$READ_UUID"
# Only with permission to change the subscription, peer data or link settings:
bleng-desktop subscribe --peripheral "$PEER" "$NOTIFY_UUID" --count 3 --timeout 10
bleng-desktop write --peripheral "$PEER" "$WRITE_UUID" --hex "$PAYLOAD_HEX"
bleng-desktop phy --peripheral "$PEER" --request 2m

bleng-desktop agent install --backend apple                         # write the launchd plist
bleng-desktop agent status                                          # installed? answering?
bleng-desktop agent uninstall                                       # remove the plist
```

Commands that connect to a peer take `--socket`, `--json` and either `--peripheral <id>` (from
`bleng-desktop discover --json` on the same daemon) or `--name <substring>`, which scans, resolves and connects inside
the same lease. Use `discover --service`, `--name-prefix` or `--min-rssi` to narrow a scan.
Characteristic UUIDs accept short forms; disambiguate a match with `--service`. The commands are
one-shot: the link is opened and closed inside the invocation, so `devices connected`
only sees connections held by *other* leases on that daemon.

`bleng-client::Session` owns these one-shot flows. [Client tests](../../crates/bleng-client/src/client_tests.rs)
exercise the library over a Unix socket. The [CLI](tests/cli_client.rs) and [launchd](tests/cli_agent.rs)
tests exercise the process boundary.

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
`~/Library/Application Support/bleng-desktop/desktop.sock` (stable across reboots, unlike `$TMPDIR`,
and private because its directory is `0700`). It keeps a crashed daemon alive
(`KeepAlive{SuccessfulExit:false}`) without fighting an intentional stop, runs as
`ProcessType Interactive` so launchd does not throttle Bluetooth callbacks, and sends both
streams to `~/Library/Logs/bleng-desktop/`. A socket path longer than a Unix socket address allows
(103 bytes) is refused at install time with `--socket` in the message, instead of producing
a job that could never start.

Two things the install cannot do for you, both measured on 2026-11-28:

- **The first start asks for Bluetooth.** The agent is a different responsible process from
your terminal, so the terminal's grant does not carry over: `tccd` prompts for
`kTCCServiceBluetoothAlways` and the daemon waits (no socket) until someone answers. Answer the
dialog, or add `bleng-desktop` in System Settings → Privacy & Security → Bluetooth.
- **Install from a release build at a stable path.** A debug binary under `.work` is
overwritten by the next `cargo build` (the Apple-linked build uses its own
`.work/cargo-target/apple` target directory for exactly this reason), so the job can start
crash-looping; `agent status` points at the job's log when nothing answers. An unsigned rebuild
at the same path is also a new TCC identity, so the prompt returns.

`BLENG_DESKTOP_SOCKET` is the environment fallback for `--socket` on every command, which is why the
install prints one `export` line: from then on `bleng-desktop status|discover|gatt` reach the
agent's daemon without repeating the path.

## Tauri window

The window is the same dashboard, the same protocol and the same dispatch — one process,
no daemon, no socket, no token. Build it with its own manifest path (it is a standalone
workspace):

```sh
# 1. the webview's assets are a compile-time input
pixi run just desktop::web

# 2. type-check, build, then run
pixi run just tauri::workbench-check
pixi run just tauri::workbench-build           # or: tauri::apple-window-build
pixi run just tauri::workbench-run fake        # or: tauri::workbench-run apple

# 3. the Apple-linked build (see the next section)
pixi run just tauri::apple-window-gate
```

`pixi run` exports `CARGO_TARGET_DIR=.work/cargo-target`, so both the daemon and the window
land in `.work/cargo-target/debug/`; an out-of-pixi `cargo build` uses the workspace-local
`target/` instead. The recipes always run from the repository root and resolve binaries
through `CARGO_TARGET_DIR`, so a verify step never inspects a stale copy.

`BLENG_DESKTOP_BACKEND` is `fake` or `apple`; without it, a build with
`--features apple-backend` selects the real CoreBluetooth backend and every other build
selects the fake. `macos` is an alias for `apple`. `in-memory` and `in_memory` are aliases
for `fake`. An unknown value exits `2`.

Everything below `src/main.rs` is the plugin's:

- `integrations/tauri-plugin-bleng` assembles the owner in its setup hook and exposes pull-only
  typed commands (`begin_scan`, `adapter_next`, `connection_end`, …) with no push event topics;
- `examples/tauri-quickstart/capabilities/default.json` grants `bleng:default` (the plugin's whole typed
  command surface) to the `main` window — the ACL key is `bleng`, the crate name minus `tauri-plugin-`;
- `examples/tauri-quickstart/icons/icon.png` is generated by `tools/desktop/icon.py`
  (`pixi run just tauri::icon-check`);
- `examples/tauri-quickstart/tauri.conf.json` pins `frontendDist: ui/dist` (while
  `tests/consumers/tauri-bleng/tauri.conf.json` pins `frontendDist: ../../../frontends/dashboard/dist`),
  and neither uses `devUrl`/`beforeDevCommand`: `build.rs` refuses a build without
  `custom-protocol`, so neither app uses a Tauri dev server.

What the automated gates prove: the plugin's setup, command, pull-lane and shutdown paths run
against `tauri::test::MockRuntime`; the workbench's Tauri transport calls the typed commands
through the real `@tauri-apps/api`; `tauri::scenes` drives the dashboard inside a real window
over `guest-js`; the capability resolves at build time; the binary links. What
they do not prove — and a human must: window creation, webview asset loading, the real
IPC crossing, and any radio.

## Backends

- `fake` / `in-memory`: the simulated radio from `backends/in-memory`, which the CLI
  links with `bleng`'s `in-memory-backend` feature. It advertises
  one fixed peripheral, accepts a connection to it, exposes one GATT
  service/characteristic with its own CCCD (`2902`), echoes writes on read, flips the
  CCCD when a subscription is enabled, reports RSSI/MTU/priority/refresh, bonds and
  un-bonds the peer, answers the `connected`/`bonded` inventories (and refuses
  `companion`), toggles its radio, and drops the link passively for peripheral `99`.
  **It never touches a radio and is not RF evidence.** Use it only to exercise
  plumbing.
- `apple` / `macos`: the production CoreBluetooth backend from
  `backends/apple`, implemented in Rust with `objc2`. It is linked only when `bleng` is
  built with the `apple-backend` feature on an Apple target. `bleng::provider::backend` constructs
  `AppleBackend` directly; there is no `@_cdecl` launcher and no
  backend handoff. Without the feature, an Apple build returns a typed `NotLinked` error (never a
  silent fake fallback).

Building the Apple path needs no Swift toolchain and no UniFFI staging — only an Apple target and
the feature. The binary still needs the Mac's Bluetooth permission, which is a TCC decision the
first run asks for.

```sh
# CLI: build the Apple-linked binary (own target directory, no Swift)
pixi run just desktop::apple-build

# window: the same link for `bleng-desktop-window`
pixi run just tauri::apple-window-gate
```

TCC attribution, signing, launching the window and any radio run stay human/device steps;
`cargo check` type-checks the Rust side without linking. Report:
[`2026-11-27-desktop-apple-window-link.md`](../../docs/testing/reports/2026-11/2026-11-27-desktop-apple-window-link.md).

`doctor` prints the backend's `capabilities()` and the engine's first observed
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

`bleng-desktop serve` opens one `Bleng` engine. The Unix socket and browser carrier can run
together and share lease state, so a client can move between them and reattach. `--stdio`
runs separately for one client.

| Carrier | Enabled by | Framing |
|---|---|---|
| Unix domain socket | `--socket <path>` (default `$TMPDIR/bleng-desktop-window.sock`); disable with `--no-socket` | `u32` big-endian length + one JSON object |
| stdio | `--stdio` (one client on stdin/stdout, for editor plugins) | same length-prefixed JSON |
| Loopback HTTP + WebSocket | `--http <addr>` (e.g. `127.0.0.1:7654`, `127.0.0.1:0` for any port) | one JSON object per WebSocket message |

The protocol lives in `crates/bleng-wire/src/lib.rs` (`ClientRequest`,
`ServerFrame`, `PROTOCOL_VERSION = 13`) and is not the public BLE ABI. Upgrade the CLI,
daemon and Dashboard together. Never downgrade: v10 can ignore a targeted cancellation ID.

The Unix socket file is forced to `0600`: connecting to a Unix socket needs write
permission on it, so ownership *is* the access boundary there (no token needed, and
no network stack involved). The HTTP carrier has no filesystem boundary, which is why
it carries the token/Origin checks instead.

- client: `hello{protocolVersion, clientId?}`, `status`, `cancel{operation?, requestId?}`,
  `scanStart{millis?, filters?}`,
  `scanWatch`, `scanStop`, `connect{peripheral, autoConnect?, timeoutMs?, requestId?}`, `disconnect{connection}`,
  `discoverGatt{connection}`, `readCharacteristic{connection, session, characteristic}`,
  `writeCharacteristic{..., value(base64), writeType}`,
  `readDescriptor{..., descriptor}`, `writeDescriptor{..., value(base64)}`,
  `readRssi{connection}`, `queryMtu{connection}`, `requestMtu{connection, mtu}`,
  `queryPhy{connection}`, `requestPhy{connection, preference}`,
  `setConnectionPriority{connection, priority}`, `refreshGattCache{connection}`,
  `createBond{connection, pin?, timeoutMs?}`, `removeBond{connection}`,
  `queryDevices{kind, services?}`, `adoptPeripheral{key}`, `adoptPlatform{platformId}`,
  `subscribe{..., mode}`, `unsubscribe{connection, session, subscription}`, `quit`
- server: `hello{protocolVersion, contractVersion, backend, platform, adapter, clientId, scan, connections, subscriptions}`,
  `scanStarted{session}`, `watching{session}`, `busy{owner}`,
  `event{peripheral, rssi, name, services, manufacturerData, serviceData, connectable}`, `scanDone{session}`,
  `stopRequested{session}`, `connected{connection, requestId?}`, `disconnected{connection}`,
  `connectionEnded{connection, reason, message}` (passive end),
  `gatt{connection, session, services}`, `read{..., value(base64)}`, `written{...}`,
  `descriptorRead{..., value(base64)}`, `descriptorWritten{...}`,
  `rssi{connection, rssi}`, `mtu{connection, mtu, maximumWrite*}`,
  `phy{connection, txPhy, rxPhy}`,
  `prioritySet{connection, priority}`, `gattCacheRefreshed{connection}`,
  `bondState{connection, state}`, `devices{kind, devices}`,
  `peripheralAdopted{peripheral, source}`,
  `adapter{adapter}`,
  `subscribed{..., subscription, actualMode}`, `unsubscribed{subscription}`,
  `notification{connection, session, characteristic, subscription, value(base64)}`, `notificationEnded{...}`,
  `cancelResult{operation, outcome, requestId?}`,
  `error{category, domain, code, message, platform?, requestId?, cancelRequestId?}`, `bye`

`u64` ids travel as decimal strings; BLE byte payloads travel as base64; `mtu`
fields are absent (`null`) when the platform does not report them (absent is not `0`).
`scanStart` takes optional `filters` (service UUIDs, name prefix, exact name, minimum
RSSI, company id, a manufacturer-data predicate, `android`, `allowDuplicates`). They are forwarded
to the platform's scan predicate, not applied to the delivered stream: a peer the radio
excludes never produces an `event` frame, and an unusable filter is a `request` error
instead of a silently unfiltered scan. Omitting `filters` is an unfiltered scan.
`connect` takes an optional `autoConnect` (default `false`): `false` is one-shot,
`true` asks for a standing "connect whenever the peer appears" link. Both real platforms express
the standing request by **waiting** (Android `connectGatt(autoConnect=true)`, macOS/iOS CoreBluetooth
`connect` stays pending), so they accept it; only the dev fake, which has no standing model, refuses
with a typed error (`backend does not support this operation: …`) rather than silently connecting
once. Neither platform reconnects after an established link ends.

**Cancellation.** While a request is waiting on an operation, the daemon keeps reading:
`cancel{operation?, requestId?}` is answered with `cancelResult{operation, outcome, requestId?}`.
Use a unique `requestId` (1–64 UTF-8 bytes) per outstanding connect. A targeted miss
does not cancel any other attempt. Every
other request is queued (bound 64) and runs afterwards in arrival order, and `quit` ends the
session. `cancelResult` reports the platform's typed `CancelOutcome`; the
operation's own terminal still follows, and cancelling is never recorded as a rollback. A
cancel with nothing in flight answers `{operation: null, outcome: "notInFlight"}`; each client
session owns its own in-flight slot and background `autoConnect` handles, so one client can never
cancel another's.

Adapter state is unsolicited: any client may receive an `adapter` frame at any time,
so it must never be used as the answer to a request. A peer
that drops a link reaches the client as `connectionEnded{connection, reason:"unrequested", message}`;
grace expiry or eviction tears a lost lease's subscriptions and connections down
best-effort (disable first, then disconnect). `scanStarted` / `watching` are
dispatch acceptance, never BLE success. A client identity is established with
`hello` (`clientId`); an abrupt disconnect enters a grace window (`--grace-ms`,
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

The daemon serves its **own** dashboard at `/` and the protocol at `/ws`.
The dashboard is a **React + TypeScript + Astryx/StyleX** app (`frontends/dashboard`): Node is
a *build-time* tool only — `pnpm run build` (or `just desktop::web`) emits `frontends/dashboard/dist`,
which `apps/bleng-cli/build.rs` embeds into the binary, so the shipped artifact runs no Node
and needs no build step. Without a UI build a placeholder page is embedded and `/ws`
still works.

There is no SPA routing: unknown paths are 404s. The bundle has no inline scripts, so
the strict CSP below holds. The page drives scan → connect → discover GATT → read /
write / subscribe, descriptor read/write (the peer's own CCCD), connected RSSI, MTU,
priority, GATT-cache refresh, bond/unbond, and the device inventories.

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
  bleng-token.<token>` — never in a URL — and the page receives it in the URL
  fragment (`#token=…`), which browsers never send to the server. The token file is
  written `0600` so CLI and editor plugins can read it.

A WebSocket `request` is dispatch acceptance, never BLE success; results arrive as
frames. The dashboard pins the client id in `sessionStorage`, so a dropped socket
reconnects with the same identity and reattaches to its lease. Adapter state is
unsolicited: the page updates the Host section whenever an `adapter` frame arrives.

The page covers scan, connect, discover GATT, characteristic read/write,
subscribe/unsubscribe, descriptor read/write (the peer's own CCCD), connected RSSI,
MTU query/request, connection priority, GATT-cache refresh, bond/unbond, and the
`connected`/`bonded`/`companion` inventories.

```sh
# build the dashboard once (Node is build-time only)
pnpm --dir frontends/dashboard install --frozen-lockfile && pnpm --dir frontends/dashboard run build

# Choose one. The default build links the fake backend.
# Dashboard + WebSocket on loopback, plus the default Unix socket
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --http 127.0.0.1:7654
# Browser only
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake \
    --no-socket --http 127.0.0.1:7654
# Unix socket only
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --socket /tmp/bleng-desktop.sock
# stdio only (editor plugin)
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --stdio
```

## Boundaries

- The desktop host is an integration layer. `crates/bleng-core` stays hand-controlled;
  no runtime, worker, timer or canonical BLE state is added to the core crates.
- No Node runtime and no Node/napi binding lane. The desktop path is all Rust; the
  dashboard is plain static files served by the daemon.
- `scan` is a backend-level singleton; multi-client leases and reattach are live.
  `crates/bleng` and `crates/bleng-server` are internal (`publish = false`). CLI and daemon reuse
  them via workspace path dependencies. Shipping the executable does not publish these crates
  to a registry or freeze their ABI.
- The CLI archive contains no Tauri app and installs no background job. `bleng-desktop agent install`
  writes the launchd plist; loading it is a human action. TCC attribution belongs to the daemon process.

## Next

The macOS lane is **functionally complete offline and re-verified on real RF**: 20 fake window
scenes and 7 Playwright browser tests pass, 21 Layer 1 Rust RF scenes (`just rf::rust-apple`) plus
desktop/Tauri WebView RF smoke pass against the Mac controller and the DK pair, the daemon ships a
launchd declaration and request cancellation, and the host/daemon/CLI/UI cover every operation the
contract exposes. What remains is human/device gated:

1. ~~Launch the Tauri window by hand once and confirm the runtime handoff.~~ **Done (2026-11-28):**
   the window launches, the dashboard shows adapter state, quitting prints
   `bleng: resources at exit: …`, and the radio lane passes under the terminal's TCC grant
   (8 scenes + 2 write faults, report
   `docs/testing/reports/2026-11/2026-11-28-desktop-real-rf-verification.md`, second pass). The previous
   low-level plugin, its archived example and its archived recipes were
   retired on 2026-11-28; the bundle's own TCC identity is still unproven (see below).
2. Windows and Linux: `Daemon::serve_stream`, `serve::serve_stdio` and `protocol` are portable.
   The socket carrier and `bleng-client`'s socket transport require Unix.
   Nothing was built for Windows (no target installed), so this is structural, not verified.
3. Flutter (`integrations/flutter-bleng`, `examples/flutter-bleng-quickstart`, and
   `tests/consumers/flutter-bleng`) uses direct `dart:ffi` over `crates/bleng-ffi` rather than this
   daemon carrier; see [`integrations/flutter-bleng/README.md`](../../integrations/flutter-bleng/README.md).

Known coverage gaps inside the implemented surface: multi-connection reattach is covered at
the daemon level (a lease holding two links is restored from `hello`) but not in a window
scene, and a real "cancel a stuck connect" needs a peer that accepts and never answers (the
fake has one; real hardware does not).
