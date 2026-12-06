# Desktop daemon: request cancellation (design note, 2026-11-27)

Status: **implemented 2026-11-27 for every request that awaits an operation** (see `## What
shipped`). This note keeps the gap analysis and the shapes considered, so the next change
does not re-decide them. `PLAN.md` §5.7.1 stays the architecture source.

## What shipped (2026-11-27)

Option B, with one simplification: instead of a host-level `DesktopOperation` enum with
`wait`/`cancel` (step 2 of the plan below), the host exposes an **operation slot**.

- `crates/bleng-host/src/operation.rs`: `InFlightOperation` (a wire `kind` plus
  `Arc<dyn bleng::PendingOperation>`, with `kind()` and `cancel()`) and `OperationSlot`, which
  records one operation for the lifetime of a `SlotGuard`. Each host method records its operation;
  the daemon (`crates/bleng-server/src/serve/dispatch.rs`) records `connect`, `scan_start` and
  `subscribe`, which it awaits itself.
  *Updated 2026-11-28 (b):* the per-operation enum is gone. It was one arm per BLeng operation plus a
  `kind()` match and a `cancel()` match over the same arms — three copies of one list. `bleng` now
  exposes a Rust-only `PendingOperation` trait implemented by one table beside the operation types,
  and `OperationSlot::record(kind, handle)` takes both facts from the method that submits the
  operation. See `docs/testing/reports/2026-11/2026-11-28-bleng-pending-operation.md`.
  *Updated 2026-11-28:* the slot is a token-scoped guard instead of a `set`/`clear` pair. A wait
  is a future, and a future that is dropped (a client that disconnects mid-operation) never
  reaches the `clear` after it — the slot then kept reporting an operation that no longer existed
  as the one `cancel` should interrupt. A guard releases exactly its own recording, so a late or
  nested drop cannot erase a newer one.
*Updated 2026-11-29:* the typed answer now exists at every layer, including the canonical crate.
  `blehub::CancelOutcome` is the single enum: `BleBackend::cancel_operation` and
  `BleHub::cancel_operation` return `Result<CancelOutcome, CommandDispatchError>`, the `bleng`
  runtime answers with the same type, and `bleng` re-exports it. The supervisor / RN / Tauri
  receipts carry it (`ForeignCancelResult`, `BlengReceipt.outcome`, `CancelView.outcome`). The daemon
  wire also carries it now: `CancelResult.outcome` is `blehub::CancelOutcome` itself, serialized by
  the contract type (`requested` / `alreadyTerminal` / `notInFlight` / `notCancellable` /
  `ownerUnavailable`). A real fault on the cancel path is an `error` frame, not one of those five
  answers.
  *(2026-12-03: the wire used to collapse this to `cancelled: bool`, which lost three answers and
  made each JS package invent its own labels.)*
- `crates/bleng-server/src/serve/session.rs`: the two carrier loops became one `run_session` over a
  `Stream<Item = Result<ClientRequest, String>>` (the WebSocket message stream is adapted by
  `ws_requests`; the byte carriers reuse `FramedRead`). While a dispatch runs, the loop keeps
  reading: `cancel` is answered immediately, every other request is queued (bound 64, refused
  with a `request` error beyond that) and runs afterwards in arrival order, and `quit` ends the
  session. The code moved out of `examples/desktop/cli` on 2026-11-28.
  the session.
- Requests that await an operation take a daemon-wide `dispatch_guard`. The host mutex
  already serialized them, so timing is unchanged; the guard is what makes "the operation in
  flight" belong to exactly one lease, so another client's `cancel` cannot reach it (it is
  answered `notInFlight`).
- Wire: `cancel{operation?}` and `cancel_result{operation, outcome}` — additive, so
  `PROTOCOL_VERSION` stayed 2 at the time (it is 9 now, for the camelCase shape and the error
  frame's structured domain/platform records). `--verbose` logs
  `cancel` / `cancel.failed` with the operation kind only.
- The dev fake gained a peer whose connect is never answered (`BLOCKED_PERIPHERAL_ID`) and a
  `cancel_operation` that reports a `Cancelled` terminal, so the mechanism is exercised for
  real offline rather than against a backend that cannot cancel.

Deliberately **not** shipped: per-request ids and out-of-order terminals (option A), typed outcomes
on the *daemon wire* (the boolean stays; the typed answer lives below it, see the 2026-11-29 update),
CLI signal handling (a one-shot CLI has nothing of its own in flight to cancel), and an event replay
for a queued client.

Dashboard scope: the Connection section offers Cancel while a `connect` is unanswered, which
is the only long wait the dashboard itself issues. The daemon accepts `cancel` for every
operation kind, so a future UI addition is a control, not a protocol change; the fake's
blocked peer is not advertised, so there is no window scene for the click yet.

## The gap

`Daemon::dispatch` handles one request at a time per client and awaits the operation's
terminal inline:

```rust
let result = { let host = self.host.lock().await; host.disconnect(id, OPERATION_TIMEOUT_MS).await };
```

Consequences, all measured/derived from the current code:

- **No cancellation.** Every long operation runs to its terminal or to
  `OPERATION_TIMEOUT_MS` (10 s). The dashboard has no Cancel control, and there is nothing to
  send even if it had one.
- **No interleaving.** While an operation is in flight, the session loop is not reading, so a
  second request (including `disconnect`) waits in the socket buffer. Scan events and
  adapter/notification frames still arrive (they are pushed by pumps, not by dispatch), so the
  stall is invisible in the UI until someone clicks something.
- **A dropped waiter is not a cancel.** Cancelling by dropping the `wait` future leaves the
  BLeng reservation pending and the terminal unconsumed — the opposite of resource-zero.

## What already exists below the daemon

- BLeng: `begin_*(…) -> Arc<XOperation>` with `operation.wait(ms)` and
  `Bleng::cancel_operation(command_id)`.
- `bleng-supervisor`: every supervised operation handle has `wait(ms)` and `cancel()`; the
  UniFFI views expose both (`cancel_result`), so the RN lane already relies on them.
- The daemon's host (`crates/bleng-host`) collapses the pair into `async fn op(…)` =
  `begin_*` + `wait`, which is why the handle is unreachable from the daemon.

## Why it is not a one-line change

1. The handle must outlive the host call, so the host has to hand it out rather than consume
   it.
2. Cancelling only works if the session keeps reading while the operation is in flight, so
   dispatch needs access to inbound requests — which today live inline in two duplicated
   carrier loops (`serve_stream` for UDS/stdio/duplex, `handle_ws` for the browser).
3. Ordering has to be preserved: a request that arrives during an operation must not be lost
   or silently reordered.

## Candidate designs

**A. `request_id` on every request + `cancel{request_id}`.** Fully asynchronous: per-client
concurrency, out-of-order terminals, several in flight. The most general shape, and the most
invasive: every acknowledgement would have to echo the id to be useful, the client would have
to correlate, and "which connection does this terminal belong to" needs care. Not proposed
now — the desktop clients are sequential by construction (CLI: send/expect; UI: one card per
action).

**B. One in-flight operation + `cancel{operation?}`, with a queued-request slot.** The daemon
stays strictly one-at-a-time per client, so "the operation in flight" is unambiguous and no
id is needed. Requests that arrive during the wait are queued (bounded) and dispatched in
order once it ends, which preserves today's socket-buffer ordering exactly. Chosen.

**C. Cancel only `connect`.** Smallest possible change (`ConnectionHandoff` already exposes
the handle), but asymmetry is a trap: users will expect Cancel everywhere.

## Recommended implementation (B), in four steps

*Shipped as described except step 2, which became the operation slot (`## What shipped`).*
The steps remain the record of the reasoning.

1. **Unify the carrier loops (no behaviour change).** Both carriers feed an
   `mpsc::Receiver<ClientRequest>` and one `serve_session` owns the loop, the lease, the
   writer task and the close notify. This is pure refactoring: the existing 62 desktop tests,
   the 5 Playwright tests and the 10 scenes are the regression gate, and none of them may
   change.
2. **Give the daemon handles.** `crates/bleng-host` returns a `DesktopOperation` for each
   operation (`enum DesktopOperation { Connection(SupervisedConnection), Gatt(…),
   Notification(…), Bond(…), Adapter(…) }` with `wait`, `cancel`, `kind`). The existing
   `async fn` conveniences become `begin(…).wait(…)` so nothing above changes.
3. **Add the frame and the select.** `cancel{operation?}` (`#[serde(default)]`, additive, so
   `PROTOCOL_VERSION` stays 2). While an operation is in flight the session selects between
   `operation.wait(…)` and the request channel: `cancel` cancels (terminal arrives as the
   platform reports it, not as a fabricated success), `quit` cleans up and exits, anything else
   is queued (bound ~32; overflow is an explicit `queue full` refusal, never a silent drop).
   `cancel` with no operation in flight answers "nothing to cancel" rather than failing.
4. **Front ends.** UI: a Cancel control next to a busy card, enabled only while an operation is
   in flight. CLI: Ctrl-C sends `cancel` then `quit` instead of dropping the socket.

## Contracts to keep

- **Cancellation is not rollback.** A cancelled connect may still leave a link; the terminal
  and the lease cleanup decide the outcome. The daemon must not claim resource-zero it did not
  observe.
- **No fabricated terminals.** A cancel produces whatever the platform reports (`Cancelled`
  where the backend supports it, an error otherwise), never a synthetic success.
- **One in-flight operation per client** stays true, so pump frames remain the only
  unsolicited traffic and "the answer to my request" stays unambiguous.
- **No event replay** for a queued client; the queue holds requests, not frames.

## Coverage

Implemented and green (2026-11-27, extended 2026-11-28):

- Daemon (3): cancel during a blocked connect → `cancel_result{connect, requested}`, then the
  platform's `Cancelled` terminal, then the request queued behind it, then normal service;
  cancel with nothing in flight → `cancel_result{null, notInFlight}`; a second lease's cancel →
  `notInFlight` while the owner's own cancel is accepted.
- Protocol (1): `cancel` with no field, with a name, and the `cancel_result` round trip.
- Dashboard (2 reducer tests): an accepted cancel keeps `pending` until the terminal; a
  refusal clears it and logs "nothing was in flight".
- **The click, in both front ends** (2026-11-28): the fake advertises its never-answering
  peer only when a scan filters on that peer's service, so `cancel-connect` (Tauri window,
  12 steps) and a Playwright test drive the real control end to end.
- Regression gate re-run: 70 Rust tests, `desktop::lint`, `desktop::web-gate` (21 unit
  tests), `desktop::desktop-e2e` (7), `tauri::scenes` (11).

Still open, and honest about it:

- A **stuck real** peer: real hardware either completes a connect or times out, so the
  cancelled-connect path is only exercisable against the fake.
- No CLI path: a one-shot CLI has nothing of its own in flight, and Ctrl-C remains "drop the
  lease, let grace clean up".
- Queue overflow refuses (bounded 64) but has no dedicated test.
- Real-RF: no attempt to cancel a real CoreBluetooth connect.
