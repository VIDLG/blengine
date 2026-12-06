# `crates/` — the library tier

One owner, one core contract, four clean layers. Every crate depends only on the layers above it in
this table (`tools/tests/test_layering.py` enforces all Cargo edges mechanically).

| Layer | Crate | Owns | Does **not** own |
|---|---|---|---|
| **L0** | [`bleng-core`](bleng-core/README.md) | canonical BLE contract (commands, DTOs, events, errors, UUIDs, GATT topology), `BleBackend` trait, `BackendGate` + `BackendEventIngress`, shared failure/observation vocabulary (`OperationKind`, `FailureDomain`, `OperationFailure`, `ConnectionEndReason`, `NotificationEndReason`, `CompanionPresence`), optional `wire`/`ts` helpers (`ScanFilters`, `ScanState`, `@blengine/bleng-core`) | a runtime, workers, timers, mailboxes, canonical BLE state |
| **L0** | [`bleng-backend-kit`](bleng-backend-kit/README.md) | shared backend primitives (`OperationLane`, `WatchdogSlot`, `ProcessLease`, scan predicates, locked-state delivery) reused by `backends/{apple,android}` | platform radio APIs (`CoreBluetooth`, Android BLE) |
| **L2** | [`bleng`](bleng/README.md) | the unified Tokio-native BLeng engine over a backend: `begin_*` submission, typed `Operation<T>` + `CancelHandle` handles (`wait`/`cancel`), bounded observation lanes, unified failure projection (`failure.rs`), optional `provider` (`BackendChoice`), resource-zero `shutdown()` | transport, clients, FFI retention |
| **L3a** | [`bleng-ffi`](bleng-ffi/README.md) | the sole foreign FFI image exporting strictly `bleng_core` (pure DTOs) + `bleng_ffi` (`Central` facade, `CentralFfiError`, `Central*` views, `Foreign*` records) plus mobile retention glue (`CentralLifetime`) | RN JS code, integrators, Apple/Android app shells |
| **L3b** | [`bleng-wire`](bleng-wire/README.md) | **the** daemon wire protocol (`ClientRequest`/`ServerFrame`), JSON codec, wire-only enums, and `@blengine/bleng-wire` TypeScript schema | BLE logic, Tauri plugin IPC |
| **L3b** | [`bleng-server`](bleng-server/README.md) | the local daemon server: leases/grace/reattach, carriers (UDS, stdio, loopback HTTP+WS), per-client bounded queues, fan-out, and universal operation cancellation | BLE logic, a dashboard, a second dispatch |

Not in this tier: [`backends/`](../backends/README.md) (`apple`, `android`, `in-memory`),
[`integrations/`](../integrations/README.md) (React Native & Tauri framework adapters),
[`frontends/`](../frontends/README.md) (shared dashboard & scene contract), `examples/` (runnable samples),
[`testkits/`](../testkits/README.md) (`bleng-testkit`), `tests/` (lanes and consumers).

## The dependency rule

```
examples/ & consumers/ ─→ integrations/ ─→ crates/ (L2/L3) ─→ backends/ ─→ crates/bleng-{core,backend-kit}
```

- `backends/*` depend **only** on `crates/bleng-core` and `crates/bleng-backend-kit`.
- `integrations/tauri-plugin-bleng` depends on `crates/bleng` and `crates/bleng-core` — **never** on `crates/bleng-wire` or `crates/bleng-server`.
- `testkits/bleng-testkit` is reachable from `crates/*` **only** via `[dev-dependencies]`.

## Proof, not prose

Each crate has its own tests next to the code, plus integration tests where a process boundary
exists. The freeze tier (`bleng_core` DTOs + `bleng_ffi`) has six reviewed snapshots under
`api-snapshots/` (`bleng-core-{rust,kotlin,swift}.txt` and `bleng-{rust,kotlin,swift}.txt`); nothing
else in this folder is a frozen foreign contract, and none of these crates is published to crates.io.
