# `bleng-testkit` — test doubles for the `bleng-core` contract

[English](README.md) · [简体中文](README.zh-CN.md)

Two halves, on purpose:

| Half | What it is | Use it when |
|---|---|---|
| [`in-memory`](../../backends/in-memory/README.md) (re-exported here) | a **simulated radio**: one peer you can drive end to end (adapter power, bonds, GATT, notifications) plus four peers that misbehave on purpose | you want a real `Bleng` engine and a real command/event flow without hardware: samples, the plugin's `dev-fake-backend`, the in-process mobile scenes |
| the rest of the crate | a **scripted contract prober**: `ScenarioBackend` follows an `EventScenario`, records every command and can reject cancellation; `BackendConformanceTracker` asserts the contract a backend must honour | you want to prove dispatch/event/error semantics rather than radio behaviour: `bleng` and host tests |

**Neither half is evidence.** Nothing here says anything about a real controller, a real peer or a
real stack. Every lane that claims something about a radio must run against a platform backend; the
scenes and e2e gates that use this crate prove plumbing only.

## The environment half

One in-memory implementation of `bleng_core::BleBackend`: enough of a peer to exercise the daemon, the
adapters and the sample binaries end to end without hardware.

| Fact | Value |
|---|---|
| Platform | `Platform::Test` |
| Peripheral | id `1`, name `FakePeripheral`, one service `fff0`, one characteristic `fff1` (read/write/notify) with its own CCCD `2902` |
| Behaviour | writes are echoed on read (`hello` initially); the CCCD flips `00 00`/`01 00`/`02 00` with the requested mode; RSSI `-50`; MTU ceiling `517` |
| Radio | starts powered **off**; `initialize`/`set_adapter_enabled` observe the change, and `adapter_snapshot` is emitted both ways |
| Bonds | `create_bond` reports `Bonding` then `Bonded`; `remove_bond` reports `None`; the inventories follow |
| Inventories | `connected`/`bonded` are answered from the fake's own state; `companion` is a typed `NotSupported` (the generic platform has no companion model) |
| Blocked peer | `BLOCKED_PERIPHERAL_ID` (`98`) — its connect is held open until `cancel_operation` or the caller's timeout, so cancellation is exercisable for real |
| Second peer | `SECOND_PERIPHERAL_ID` (`97`) — connectable, advertised only when a scan filters on `fd990000-…`, so a lease can hold two links without changing what an unfiltered scan reports |
| Passive loss | peripheral `99` (`FakeFlakyPeer`) drops the link right after the connect confirms; advertised only when a scan filters on `fd9a0000-…` |
| Refused connect | peripheral `96` (`FakeRefusingPeer`) fails the connect command itself (`Connection` error, its own command id) and never links; advertised only when a scan filters on `fd9b0000-…` |
| Unsupported | `associate_companion_device`, `query_devices(companion)`, and cancelling anything but the blocked connect — each a typed `NotSupported`, never a fabricated success |

### Why the environment is a separate backend crate, not a default feature

It used to live inside a host crate behind a `dev-fake-backend` feature. That let a production
library carry an in-memory radio by accident: every host app that enabled the plugin inherited one.
It now lives in `backends/in-memory` and is re-exported by this test-only crate, so a caller that
wants it injects it through the same seam a phone uses — `Bleng::start(backend)`, or
`serve::OwnerSource::backend(backend, label)` for the daemon. No production library reaches it
without an explicit opt-in feature.

## The prober half

`ScenarioBackend::scripted([...])` answers each command from an `EventScenario` and hands back a
`ScenarioBackendHandle` that records what the engine submitted. That is how the engine's own tests
assert *semantics*: which command was dispatched, whether a terminal was exactly once, whether a
second pull was refused, whether a close drained. `BackendConformanceTracker` turns those rules
into a violation type, so a backend that breaks the contract fails by name.

## Reading order

1. `src/lib.rs` — the crate doc, re-exporting `bleng_backend_in_memory` for the simulated radio
   and `scenario_backend.rs` for the scripted prober.
2. `backends/in-memory/src/lib.rs` — the constants block and `impl BleBackend`: `start_scan`,
   `connect` (the blocked and refusing paths), `set_notifications` (the CCCD), `cancel_operation`.
3. `scenario_backend.rs` + `runner.rs` — how a scenario answers a command, and what is recorded.
4. `conformance.rs` — the contract rules the tracker enforces.

## Consumer notes

- `crates/bleng`, `crates/bleng-ffi`, and `crates/bleng-server` dev-depend on it for engine, FFI,
  and daemon/session tests (`Bleng::start`, `OwnerSource::backend`); no production library links a
  fake by default.
- `integrations/tauri-plugin-bleng` exposes `Backend::Fake` **only** under `dev-fake-backend`.
- `examples/desktop/cli` links it directly — it is the offline scene/e2e harness and maps
  `--backend fake` to an injected owner.
- `tests/consumers/tauri-bleng` opts into it behind its own `dev-fake-backend` feature.

`tools/tests/test_layering.py` enforces the tier rules from the Cargo edges (see
[`../README.md`](../README.md)).
