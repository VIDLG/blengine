# `bleng-server` — the application layer: one protocol, several local carriers

[English](README.md) · [简体中文](README.zh-CN.md)

This is what a **daemon** is made of: one BLE owner, one typed protocol, and a policy for more than
one local client. It ships no binary and embeds no UI.

[`apps/bleng-cli`](../../apps/bleng-cli/README.md) (package `bleng-desktop-cli`) builds the single
`bleng-desktop` executable. Its `serve` command supplies the Dashboard and runs this server.
`serve --stdio` exchanges length-prefixed `bleng-wire` frames, **not MCP**.

On the client side, [`bleng-client`](../bleng-client/src/lib.rs) owns `Channel` (Unix socket or
private transport and the `hello` handshake) and `Session` (typed exchanges, notification queues and revocation).
[`bleng-mcp`](../bleng-mcp/src/lib.rs) uses that client for `bleng-desktop mcp`: its `rmcp` tools
expose lease-scoped references and enforce service and write permissions. Closing a client lease
does not shut down a shared daemon.

A front end selects the carriers and supplies an `OwnerSource`. The daemon opens one `Bleng` engine.

| Carrier | Entry point | Who uses it |
|---|---|---|
| Unix domain socket | `serve::serve` / `serve_config` | `bleng-desktop serve` |
| stdio | `serve::serve_stdio` | a host process that speaks the protocol over pipes |
| loopback HTTP + WebSocket | `serve::serve_config_with_dashboard` (+ `HttpOptions`) | the browser dashboard, editor plugins |

Unix sockets and stdio use `Daemon::serve_stream`. Tests also pass `tokio::io::duplex` to this
method. WebSocket clients enter through `Daemon::handle_ws`. Both paths call `Daemon::run_session`.

```mermaid
flowchart LR
    subgraph Clients["Local Clients"]
        C1["CLI (UDS 0600)"]
        C2["Editor (stdio)"]
        C3["Browser (WS + token)"]
        C4["Test (duplex pipe)"]
    end

    subgraph Daemon["bleng-server Daemon"]
        Stream["Daemon::run_session"]
        Leases["Lease & Grace Table"]
        Queues["Bounded Outbound Queues"]
    end

    C1 -->|"bleng-wire"| Stream
    C2 -->|"bleng-wire"| Stream
    C3 -->|"bleng-wire"| Stream
    C4 -->|"bleng-wire"| Stream

    Stream --> Leases
    Leases -->|"single BLE owner"| Engine["L2: bleng"]
    Engine -->|"fan-out events"| Queues
    Queues --> Stream
```

## What it owns

- **leases**: a client is a lease; `hello` attaches (or reattaches) and reports what it still owns;
  one scan is owned by one lease and observable by others; a grace window survives a dropped client.
- **bounded queues per client**: a client that cannot keep up is closed (and, for the owner, its
  scan is stopped) instead of silently dropping advertisements.
- **fan-out**: scan advertisements, adapter state and connection-end events reach every interested
  lease through that lease's own queue.
- **GATT invalidation**: a live lease receives `gattInvalidated` with `connection` and `session`
  when its discovered database becomes invalid, even without a notification subscription. Discard
  the matching topology and rediscover before further attribute access. Successful rediscovery,
  cache refresh and disconnect already retire the old session through their replies.
- **operation waiting and cancellation**: one foreground operation per session and up to 16
  standing connects per lease. A targeted `cancel` can remove a queued connect before submission;
  the daemon sends `requested` and the matching cancellation terminal. Once submitted, cancellation
  goes to the operation's controller and does not imply rollback.
- **teardown**: on exit the owner is shut down and its `ResourceSnapshot` is reported.

## Who assembles the owner

A front end hands the daemon an `OwnerSource`: `Production(BackendChoice)` for a backend `bleng::provider`
can build (such as the Rust CoreBluetooth backend on macOS), or `Backend(Arc<dyn BleBackend>, label)` for one
the caller built — a lab backend, a platform stack a foreign host assembled, or the in-memory double
a caller can pass in. The daemon needs only the backend and the label its report names; it
never asks whether the radio is real.

`bleng-server` therefore **carries no test double of its own**. The fake lives in
`backends/in-memory`. The CLI enables `bleng/in-memory-backend` for `--backend fake`;
this is an offline option, not RF evidence.

## What it does not own

BLE semantics (that is `bleng` → `bleng-core`), a dashboard (the front end passes one
in), and a second assembly path (there is exactly one `Bleng` owner). The **Tauri plugin does not
use this crate**: it calls `bleng` directly and exposes typed commands, because a plugin is an
adapter, not a daemon. This crate is what a *process* boundary needs; a plugin is already inside the
process.

## Platform boundary

`Daemon::serve_stream`, `serve::serve_stdio` and the re-exported `protocol` are portable.
The socket carrier (`serve`'s listener loop and `probe_owner`) and `bleng-client`'s socket
transport require Unix. `http` is Unix-gated because its token
file is written with `0600`. **Windows has not been built** — the portability of the portable half is structural,
not verified.

## Reading order

1. `src/serve/mod.rs` — module doc and the file map, `ServeOptions`, `Daemon`, the carrier entry
   points and the wire helpers.
2. `src/serve/dispatch.rs` — the one `match` over every `ClientRequest`; start here for "what can a
   client ask for, and what does it get back".
3. `src/serve/session.rs` owns the request queue, out-of-band cancellation and reattachment.
   `src/serve/leases.rs` tracks resource ownership and teardown.
4. `src/serve/connection.rs` and `src/serve/subscription.rs` publish resources, forward events
   and clean up late completions. Scan, GATT I/O, link settings and inventory live in `scan.rs`,
   `gatt.rs`, `link.rs` and `devices.rs` respectively.
5. `src/http.rs` handles the browser carrier. `src/serve_tests.rs` and `src/http_tests.rs` cover
   session and transport behavior.
