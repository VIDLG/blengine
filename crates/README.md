# `crates/` — the library tier

One owner, one protocol, several front ends. Read the table top-down: every crate only depends
on the ones above it.

| Crate | Owns | Does **not** own |
|---|---|---|
| [`blehub`](blehub/README.md) | canonical BLE contract: commands, DTOs, events, errors, UUIDs, GATT topology; the foreign-backend trait | a runtime, workers, timers, mailboxes, canonical BLE state |
| [`bleng`](bleng/README.md) | the long-lived BLeng owner/facade over a backend: `begin_*` submission, typed operation handles (`wait`/`cancel`), resource-zero shutdown | transport, clients, policy |
| [`bleng-supervisor`](bleng-supervisor/README.md) | recovery policy, owner generation/fencing, bounded delivery lanes (scan, adapter, connection-end, notifications) | platform APIs |
| [`bleng-protocol`](bleng-protocol/README.md) | **the** typed client protocol (`ClientRequest`/`ServerFrame`), its codec, the serde projection and the wire labels, plus the checked-in TypeScript | BLE logic |
| [`bleng-host`](bleng-host/README.md) | the composition root: pick a backend, assemble one supervisor-owned BLeng, expose typed operations | transport, framing, clients, UI, timers |
| [`bleng-server`](bleng-server/README.md) | the **application** layer: the local server — leases/grace/reattach, carriers (UDS, stdio, loopback HTTP+WS, in-process pipe), per-client bounded queues, fan-out | BLE logic, a dashboard, a second dispatch |
| [`blehub-uniffi`](blehub-uniffi/README.md), [`bleng-uniffi`](bleng-uniffi/README.md) | the final Stable UniFFI image per package line (the frozen ABI) | desktop/Rust consumers |

Not in this tier: `platforms/` (production native backends), `integrations/` (framework adapters),
`examples/` (runnable samples), `testkits/` (test doubles and support), `tests/` (lanes and
consumers).

A test double is **not** a library: the simulated radio and the contract prober live in
[`testkits/blehub-testkit`](../testkits/blehub-testkit/README.md), reachable from here only as a
`[dev-dependencies]` edge. That keeps this tier free of anything a production graph could link by
accident.

### Why a crate is here (and when it should leave)

A crate earns this tier in one of two ways:

1. **It has more than one consumer.** `bleng-protocol` has four (the daemon's carriers, the one-shot
   CLI client, the Tauri plugin, the dashboard's TypeScript); `bleng-host` has three (CLI,
   daemon, Tauri plugin).
2. **It is a declared product surface.** `bleng-server` is the one crate in that category: it is
   the *local server library* behind the "desktop daemon" delivery form (browser dashboard, editor
   plugins), and its only in-repo consumer today is the sample binary in `examples/desktop/cli`.
   Its policy — leases, grace, reattach, per-client queues, token — is exactly what any future local
   server would need, so moving it into `examples/` would make a product's core "never released".

The rule is checked by reading, not by tooling: when a crate's only consumer is a sample **and** no
product surface claims it, it belongs beside that sample — and comes back here when a second
consumer (or a product) gives it a reason to.

## The dependency rule

```
examples/ ─┐
           ├─→ integrations/ ─→ crates/ ─→ platforms/ (at build time, per backend)
examples/ ─┘                    crates/ ✗→ examples/ , ✗→ integrations/
```

A crate never depends on a sample or an adapter — including at build time. That is why a platform
backend lives in `platforms/` and is reached through a Cargo edge (`bleng-host`'s optional
`blehub-apple` dependency), never through a path into `examples/` or `integrations/`.

## Reading order by question

| Question | Start here |
|---|---|
| "What does a BLE command look like, and what does the platform answer?" | [`crates/blehub/src/contract/`](blehub/src/contract) — `commands.rs`, `events.rs`, `ids.rs`, `gatt.rs`, `capabilities.rs` |
| "How does one BLeng owner start, run and retire?" | [`crates/bleng/src/facade/`](bleng/src/facade) — `operations.rs` (typed handles), then [`bleng-supervisor/src/supervisor.rs`](bleng-supervisor/src/supervisor.rs) |
| "What is on the wire between a front end and a daemon?" | [`crates/bleng-protocol/src/lib.rs`](bleng-protocol/src/lib.rs) (read `ClientRequest`, then `ServerFrame`), then [`ts/`](bleng-protocol/ts) |
| "How do I assemble an owner from Rust and use it?" | [`crates/bleng-host/src/lib.rs`](bleng-host/src/lib.rs) — `Host::assemble`, then one `begin_*` |
| "How do several local clients share one radio?" | [`crates/bleng-server/src/serve/mod.rs`](bleng-server/src/serve/mod.rs) — `Daemon`, then `serve_stream` (the file map lists `dispatch`/`session`/`scan`/`leases`) |
| "How does a Tauri app call BLE without a daemon?" | [`integrations/tauri-plugin-bleng/src/`](../integrations/tauri-plugin-bleng/src) — `lib.rs` (commands) → `commands.rs` |

## Proof, not prose

Each crate has its own tests next to the code (`src/*_tests.rs`), plus integration tests where a
process boundary exists. The gates for this tier are `pixi run just desktop::check`,
`desktop::test`, `desktop::lint` (the desktop crates) and the repository-wide `just check`. The
freeze tier (`blehub`, `bleng`, `bleng-supervisor`, the two UniFFI images) additionally has nine
reviewed snapshots under `api-snapshots/`; nothing else in this folder is a contract, and none of
these crates is published.
