# `bleng-supervisor` — session orchestration above one BLeng owner

`bleng` owns one owner. This crate owns **what happens around it**: who may talk to it, who is allowed
to observe, what a dead link means for a subscription, and how an owner retires and is replaced.

**It owns:**

- the pure recovery state machine (`recovery.rs`) and the recovery plan/policy vocabulary;
- owner identity and fencing (`RecoveryContext`, `OwnerBackendIdentity`, `OwnerGeneration`), so a
  late callback from an old owner can never be relabelled as a new one;
- one-generation session lifecycle (`SessionSupervisor`): create → start → observe → retire;
- the **bounded observation lanes** every front end consumes: scan (`scan_delivery.rs`), adapter
  (`adapter_delivery.rs`), connection end (`connection_delivery.rs`), notifications
  (`notification_delivery.rs`), bond progress, companion presence;
- the native platform boundary (`platform.rs`): `PlatformOwnerSession`, its factory, and the resource
  list retirement must prove zero;
- the optional `ffi` feature's foreign-facing supervisor surface (used only by `bleng-uniffi`).

**It does not own:** platform APIs, the BLE contract, transport, clients, UI, or a runtime of its own
(the owner provides it; a lane never invents a deadline).

## Reading order

| Step | Where | What |
|---|---|---|
| 1 | `src/supervisor.rs` | `SessionSupervisor`: start, `begin_*`, `shutdown`, and the retirement barriers (`owner shutdown` → `event reader drain` → `resource snapshot`) |
| 2 | `src/platform.rs` | what a platform session must provide, and `ResourceSnapshot` (a name → count map; every value must be zero) |
| 3 | `src/scan_delivery.rs` | one lane end to end: offered events, a bounded queue, a retained terminal, a cancel-safe `next_event` |
| 4 | `src/connection_delivery.rs` | the same shape for "how did this link end", with `ConnectionEndBy::{Operator, Unrequested, Owner}` |
| 5 | `src/notification_delivery.rs` | the tightest lane: value/byte bounds, `detach`, and the first-failure-wins rule |
| 6 | `src/recovery.rs` | the pure state machine — no I/O, which is why it is testable in isolation |
| 7 | `tests/supervisor.rs`, `tests/recovery_policy.rs`, `tests/scan_delivery.rs` | the behaviour proof |
| 8 | `src/ffi/` (feature `ffi`) | the foreign adapter surface; `bleng-uniffi` is its only consumer |

## Contract status

**Freeze tier.** Snapshotted as `api-snapshots/supervisor-{rust,kotlin,swift}.txt`.
