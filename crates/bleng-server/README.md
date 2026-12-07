# `bleng-server` — the application layer: one protocol, several local carriers

[English](README.md) · [简体中文](README.zh-CN.md)

This is what a **daemon** is made of: one BLE owner, one typed protocol, and a policy for more than
one local client. It ships no binary and embeds no UI.

Why this is a crate and not part of the sample: the *binary* is the sample (`examples/desktop/cli`),
but the *local server* is a delivery form in its own right — a browser dashboard, a Zed/VSCode
plugin, or a future `blengd` all need these leases, carriers and queues. The Tauri plugin is the
counter-example that keeps it honest: an adapter runs *inside* the process and therefore needs
`bleng`, not this crate.

A front end assembles a `Daemon`, then hands it one transport:

| Carrier | Entry point | Who uses it |
|---|---|---|
| Unix domain socket | `serve::serve` / `serve_config` | `bleng-desktop serve` |
| stdio | `serve::serve_stdio` | a host process that speaks the protocol over pipes |
| loopback HTTP + WebSocket | `serve::serve_config_with_dashboard` (+ `HttpOptions`) | the browser dashboard, editor plugins |
| in-process pipe | `inproc::InProcessSession::start` | daemon tests, an in-process front end |

All four run the **same** `Daemon::serve_stream`; the in-process pipe only replaces the socket with
`tokio::io::duplex`. There is no second dispatch path.

```mermaid
flowchart LR
    subgraph Clients["Local Clients"]
        C1["CLI (UDS 0600)"]
        C2["Editor (stdio)"]
        C3["Browser (WS + token)"]
        C4["Test (duplex pipe)"]
    end

    subgraph Daemon["bleng-server Daemon"]
        Stream["serve_stream + JsonCodec"]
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
- **operation waiting and cancellation**: one request in flight per client across all 20 BLE
  operations (`OperationSlot` + `CancelHandle`), `cancel` names the operation it means, and the
  terminal always follows (cancellation is not rollback).
- **teardown**: on exit the owner is shut down and its `ResourceSnapshot` is reported.

## Who assembles the owner

A front end hands the daemon an `OwnerSource`: `Production(BackendChoice)` for a backend `bleng::provider`
can build (such as the Rust CoreBluetooth backend on macOS), or `Backend(Arc<dyn BleBackend>, label)` for one
the caller built — a lab backend, a platform stack a foreign host assembled, or the in-memory double
the samples and tests pass in. The daemon needs only the backend and the label its report names; it
never asks whether the radio is real.

`bleng-server` therefore **carries no test double of its own**. The fake lives in
`backends/in-memory` (and `testkits/bleng-testkit`), which only samples, consumers and
dev-dependencies depend on; a production build of this crate cannot reach it.

## What it does not own

BLE semantics (that is `bleng` → `bleng-core`), a dashboard (the front end passes one
in), and a second assembly path (there is exactly one `Bleng` owner). The **Tauri plugin does not
use this crate**: it calls `bleng` directly and exposes typed commands, because a plugin is an
adapter, not a daemon. This crate is what a *process* boundary needs; a plugin is already inside the
process.

## Platform boundary

`serve::Daemon`, `serve::serve_stream`, `serve::serve_stdio`, `inproc` and the re-exported
`protocol` carry no Unix assumption. Two pieces are Unix-only today: the socket carrier
(`serve`'s listener loop and `probe_owner`) and `client` (`bleng-desktop status|gatt|…`), both
because they speak over a `UnixStream`. `http` is Unix-gated only because its token file is written
with `0600`. **Windows has not been built** — the portability of the portable half is structural,
not verified.

## Reading order

1. `src/serve/mod.rs` — module doc and the file map, `ServeOptions`, `Daemon`, the carrier entry
   points and the wire helpers.
2. `src/serve/dispatch.rs` — the one `match` over every `ClientRequest`; start here for "what can a
   client ask for, and what does it get back".
3. `src/serve/session.rs` — one carrier session: the read loop, out-of-band `cancel`, `hello`,
   reattach. `src/serve/scan.rs` and `src/serve/leases.rs` are the two policies it drives.
4. `src/client.rs` — the other side of the same protocol: what a one-shot CLI or an editor plugin
   does.
5. `src/inproc.rs` — the same session over a duplex pipe, and `InProcessGuard` for teardown.
6. `src/http.rs` — the browser carrier: token, `Origin`/`Host` checks, the WebSocket endpoint.
7. `src/serve_tests.rs`, `http_tests.rs`, `inproc_tests.rs`, `client_tests.rs` — leases, grace,
   reattach, overflow, refusal.
