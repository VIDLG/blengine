# `blehub` — the canonical BLE contract and Hub

The bottom of the tier. Everything above it (BLeng, the supervisor, every host) speaks these types;
nothing here knows about transport, clients, runtimes or platforms.

**It owns:** the command/DTO/event/error vocabulary, the id newtypes, the GATT topology shape, the
adapter/authorization states, the `BleBackend` trait a platform implements, the synchronous `BleHub`
that dispatches commands to that backend, the one-shot backend handoff, and the event ingress a
backend pushes into.

**It does not own:** an async runtime, workers, timers, mailboxes, canonical BLE state bookkeeping,
recovery, or any client/transport. `BleHub` is a dispatch surface, not a runtime.

## Reading order

| Step | Where | What |
|---|---|---|
| 1 | `src/contract/` | Start with `commands.rs` (what a caller may ask) → `events.rs` (what the backend reports) → `ids.rs` (opaque `u64` newtypes) → `gatt.rs`, `capabilities.rs`, `errors.rs`, `advertisement.rs` |
| 2 | `src/backend.rs` | `BleBackend`: the trait a platform implements; submission returns `Ok` before the work happens |
| 3 | `src/hub.rs` | `BleHub`: validation + dispatch, no runtime of its own |
| 4 | `src/ingress.rs` | How a backend pushes events back, and what a closed sink means |
| 5 | `src/assembly.rs` | `BackendAssembly` ticket + `deliver_backend` / `attach_backend`: the one-shot handoff used by the Apple and Android backends |

## Contract status

**Freeze tier.** The public shape is snapshotted in `api-snapshots/{rust,kotlin,swift}.txt` and
compared by `binding snapshot-check`. A deliberate public change is a reviewed act (compile every
consumer, record it in `docs/testing/reports/`, land the snapshot diff with the change); a repair to
make a red gate green is not.

The types carry UniFFI derives and **no serde**: a second serialization would freeze into the ABI.
JSON front ends use `bleng-protocol`'s projection instead.

`src/**/tests` and `tests/` next to the code are the behaviour proof; `pixi run just check` runs the
workspace gates.
