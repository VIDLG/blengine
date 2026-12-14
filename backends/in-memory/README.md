# `bleng-backend-in-memory` — a simulated radio

[English](README.md) · [简体中文](README.zh-CN.md)

This crate answers one question: *"give me a `BleBackend` that needs no hardware."* It implements
the contract in [`bleng-core`](../../crates/bleng-core/README.md) as one driveable peer plus a few that misbehave on
purpose (blocked connect, refused connect, a link that drops itself), with adapter power, bonds,
GATT topology, notifications and the `connected`/`bonded` inventories.

It is a **backend**, not a test double: `bleng::provider` names it (`BackendChoice::InMemory`, linked
with the off-by-default `in-memory-backend` feature), so the demo, the simulator/emulator lanes and
the engine tests all run the same implementation. It never touches a radio, and it is not RF
evidence.

```mermaid
flowchart TD
    Prov["bleng::provider (InMemory)"] --> Fake["FakeBackend (environment.rs)"]
    TK["testkits/bleng-testkit"] -->|"re-exports"| Fake
    Fake -->|"implements"| Trait["bleng_core::BleBackend"]
```

A held read blocks changing notifications on its characteristic until cancellation or disconnect.
The default `FakeBackend` blocks reads on a stable subscription and permits writes.
Use `FakeBackend::with_value_callbacks(ValueCallbackMode::IndependentSnapshots)` to exercise
independent reads and updates on the same handle. Conflicts, duplicate enables and disables
without a matching owner return `InvalidState` with no events or CCCD changes. Subscription changes
complete synchronously, so a successful disable immediately permits reads again.

## Reading order

| Step | File | What to look for |
|---|---|---|
| 1 | `src/environment.rs` module doc | the peer table: ids, services, and which peer exists only under a filtering scan |
| 2 | `FakeBackend::initialize` / `capabilities` | what the simulated adapter reports (state, authorizations, name) |
| 3 | the command match in `dispatch` | one arm per `bleng-core` command; each answers on the ingress, so a caller sees the contract, not a shortcut |
| 4 | `notify` / the CCCD handling | a subscription flips the peer's own `2902` value, which is what the descriptor lanes read |

## What it is not

- Not evidence: no radio, no stack, no peer that can fail in a way a real one does.
- Not a fixture protocol: the nRF52840 peripheral (`tests/peripherals/`) is the RF peer; this crate
  fixes one in-memory peer so no host is needed.
