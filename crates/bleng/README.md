# `bleng` — the unified async BLeng engine

[English](README.md) · [简体中文](README.zh-CN.md)

`bleng-core` is synchronous dispatch; `bleng` is the **owner** and lane runtime a host runs: a
Tokio-native command loop that admits commands, tracks operations (up to 2 concurrent operations via
bounded FIFO + permit semaphores), applies deadlines and cancellation, projects events into bounded
typed lanes (`lanes/`), and maps all failures through one shared projection (`failure.rs`).

**It owns:** the owner lifecycle (`Bleng::open` / `Bleng::new` + `assemble_backend`), the private
Tokio actor loop (`runtime/`), `begin_*` submission, typed `Operation<T>` + `CancelHandle` handles (`wait` / `cancel` /
`observe_with_timeout`), bounded observation lanes (`lanes/scan.rs`,
`lanes/stream.rs`, `lanes/connection.rs`, `lanes/notification.rs`, `lanes/bond.rs`), the
canonical failure projection (`failure.rs`), and `shutdown()` as the resource-zero barrier.

**It does not own:** the platform backend (a `BleBackend` is handed in), FFI glue (that is
`bleng-ffi`), transport, clients, or UI.

```mermaid
flowchart LR
    Caller["Caller / Adapter"] -->|"begin_* / shutdown"| Facade["Bleng Facade"]
    Facade -->|"bounded channel"| Actor["Tokio Runtime Actor"]
    Actor -->|"permit + validate"| Gate["L0: BackendGate"]
    Gate -->|"dispatch"| Backend["L1: BleBackend"]
    Backend -->|"BleEvent"| Ingress["FIFO Event Ingress"]
    Ingress --> Actor
    Actor -->|"settle terminal"| Waiter["Operation Waiter"]
    Actor -->|"push bounded"| Lanes["Bounded Pull Lanes"]
    Waiter -->|"failure.rs"| Caller
    Lanes -->|"next_event"| Caller
```

## Reading order

| Step | Where | What |
|---|---|---|
| 1 | `src/lib.rs` module doc | the split: this crate owns async lifecycle and lanes, `bleng-core` owns the contract |
| 2 | `src/facade/mod.rs` | the `Bleng` object: `open`, `begin_*`, `shutdown` |
| 3 | `src/facade/operations.rs` | generic `Operation<T, K>` + value-type `CancelHandle` and named aliases (`StartScanOperation`, `ConnectOperation`, …) |
| 4 | `src/runtime/` | the Tokio runtime loop: bounded concurrency permits, unified `reservations/io.rs`, FIFO event routing, watcher registration |
| 5 | `src/lanes/` | bounded pull lanes (`ScanDelivery`, `AdapterDelivery`, `CompanionPresenceDelivery`, `ConnectionLane`, `NotificationDelivery`, `BondProgressDelivery`) |
| 6 | `src/failure.rs`, `src/error.rs` | unified failure mapping (`OperationFailure`), deadlines, and typed errors |
| 7 | `tests/typed_operations.rs`, `tests/write_ccc_loss_model.rs` | behaviour proof for handles, lanes, and the CCC-write loss model |

## The one rule that shapes everything

**Submission is not delivery.** `begin_*` returns a handle as soon as the owner admits the command;
the BLE answer is the handle's `wait`, and the ongoing stream is a bounded lane under `src/lanes/`.
A caller that treats `Ok` as success will lie to its user.

## Contract status

`bleng` is an internal Rust engine crate (`#![deny(unsafe_code)]`). Its foreign-facing projection
is reviewed as part of the `bleng_ffi` snapshots (`api-snapshots/bleng-{rust,kotlin,swift}.txt`).
