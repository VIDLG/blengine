# `bleng` — the async BLeng facade over one owner

`blehub` is synchronous dispatch; `bleng` is the **owner** a Rust host actually runs: an actor-based
runtime that admits commands, tracks one operation at a time, applies deadlines and cancellation,
and projects events into the typed lanes a caller observes.

**It owns:** the owner lifecycle (`Bleng::assemble` / `assemble_backend`), the private Kameo runtime,
`begin_*` submission, the typed operation handles (`wait` / `cancel` / `observe_with_timeout`), the
waiter and timeout semantics, and the connection/GATT/notification projections. `shutdown()` is the
resource-zero barrier. The trait that type-erases the handles (`PendingOperation`) is here too, so
the list of operations exists once — beside the types — and no Rust host re-enumerates it.

**It does not own:** the platform backend (a `BleBackend` is handed in), recovery policy (that is
`bleng-supervisor`), transport, clients, or UI.

## Reading order

| Step | Where | What |
|---|---|---|
| 1 | `src/lib.rs` module doc | the split: this crate owns async lifecycle, `blehub` owns the contract |
| 2 | `src/facade/mod.rs` | the `Bleng` object: `assemble`, `begin_*`, `shutdown` |
| 3 | `src/facade/operations.rs` | `StartScanOperation`, `ConnectOperation`, `EnableNotificationsOperation`, …: one result, one independent cancel; and `PendingOperation`, the Rust-only trait that lets a host hold any of them as `Arc<dyn PendingOperation>` |
| 4 | `src/runtime/` | the private actor: one command in flight, event routing, watcher registration |
| 5 | `src/waiter.rs`, `src/error.rs` | deadlines and the typed failure vocabulary (`BlengError`, busy/not-ready reasons) |
| 6 | `src/operation_observation.rs` | how a failure reaches a foreign caller without changing the ABI |
| 7 | `tests/typed_operations.rs`, `tests/write_ccc_loss_model.rs` | the behaviour proof for handles and the CCC-write loss model |

## The one rule that shapes everything

**Submission is not delivery.** `begin_*` returns a handle as soon as the owner admits the command;
the BLE answer is the handle's `wait`, and the ongoing stream is a lane from
`bleng-supervisor`. A caller that treats `Ok` as success will lie to its user.

## Contract status

**Freeze tier.** Snapshotted as `api-snapshots/bleng-{rust,kotlin,swift}.txt`; `binding
bleng-snapshot-check` compares them. `#![deny(unsafe_code)]` — the runtime's unsafe-free claim is
enforced by the compiler, not by review.
