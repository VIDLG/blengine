# Desktop: a client can cancel the operation it is waiting on (2026-11-27)

Candidate evidence for `PLAN.md` §5.7.1. Offline only (fake backend, real carriers); no radio,
no signing, no TCC. No change under `crates/`. The design record, including the shapes that
were rejected, is
[`docs/research/cross-cutting/desktop-request-cancellation.md`](../../../research/cross-cutting/desktop-request-cancellation.md).

## The gap

`Daemon::dispatch` handled one request at a time per client and awaited the operation's
terminal inline, under the host mutex:

```rust
let result = { let host = self.host.lock().await; host.disconnect(id, OPERATION_TIMEOUT_MS).await };
```

So a client could not abort anything: a connect to a peer that never answers held the session
for the full 10 s, the dashboard had no Cancel control, and there was nothing to send even if
it had one. BLeng and the supervisor both expose `cancel` on every operation; the desktop lane
simply never kept the handle.

## What changed

- **`crates/bleng-host/src/operation.rs`** — `InFlightOperation` (one cloneable arm per BLeng
  operation type, with `kind()` and `cancel()`) and `OperationSlot` (`Arc<Mutex<Option<…>>>`).
  Every host method records its operation before waiting and clears it after; the daemon
  records the three operations it awaits itself (`connect`, `scan_start`, `subscribe`). The
  slot is the only channel that works here: the host mutex is held by the very wait a cancel
  wants to interrupt.
- **`examples/desktop/cli/src/serve.rs`** — the two carrier loops became one `run_session` over
  `Stream<Item = Result<ClientRequest, String>>`: byte carriers reuse `FramedRead`, the
  WebSocket message stream is adapted by `ws_requests` (ping/pong still never become
  requests). While a dispatch waits, the loop keeps reading: `cancel` is answered at once,
  every other request is queued in arrival order (bound 64, `request` error beyond that), and
  `quit` ends the session. A carrier that disappears meanwhile does **not** abandon the
  operation — it finishes exactly as before.
- **Cross-client isolation** — requests that await an operation take a daemon-wide
  `dispatch_guard`. The host mutex already serialized them, so timing is unchanged; the guard
  makes the in-flight operation belong to exactly one lease, so another client's `cancel` is
  answered `cancelled: false` instead of interrupting someone else's connect.
- **Protocol** — `cancel{operation?}` and `cancel_result{operation, cancelled}`, additive, so
  `PROTOCOL_VERSION` stays 2. `--verbose` logs `cancel` / `cancel.failed` with the kind only.
- **Dev fake** — a peer whose connect is never answered (`BLOCKED_PERIPHERAL_ID`) plus a real
  `cancel_operation` that reports a `Cancelled` terminal, so the mechanism is exercised against
  a backend that can cancel rather than one that refuses.
- **Dashboard** — the Connection section offers Cancel while a `connect` is unanswered. The
  daemon accepts `cancel` for every kind; the dashboard tracks the one long wait it issues.

## Semantics

1. **Cancellation is a request, not a result.** `cancel_result{cancelled: true}` means the
   platform accepted it; the operation's own terminal still follows. A cancelled connect may
   still leave a link — the daemon never claims a rollback it did not observe.
2. **Three honest answers**: nothing of this client's in flight (`operation: null`,
   `cancelled: false`), a different kind is (`operation: "…"`, `cancelled: false`), or accepted.
3. **Ordering is preserved**: a request sent behind a long operation runs after it, in order —
   the same order the socket buffer already produced, now bounded and explicit.
4. **One operation at a time** stays true, so pump frames remain the only unsolicited traffic.

## Evidence

- `bleng-session` (3 new, 33 total in the lib):
  - `a_client_can_cancel_the_operation_it_is_waiting_on`: connect to the blocked peer,
    a `status` queued behind it, `cancel{connect}` → `cancel_result{connect, true}` → the
    engine's `Cancelled` terminal (`error[connect]`) → the queued `status` is answered → the
    session is still usable.
  - `cancel_with_nothing_in_flight_is_answered_not_ignored` → `{null, false}`.
  - `another_client_cannot_cancel_your_operation`: a second lease gets `{null, false}`, the
    owner's own cancel is accepted and its terminal follows.
- `bleng-ipc`: `cancel` with no field, with a name, and the `cancel_result`
  round trip.
- Dashboard: 2 new reducer tests (an accepted cancel keeps `pending` until the terminal; a
  refusal clears it and says "nothing was in flight") → 20 unit tests.
- Regression gate re-run after the carrier refactor: **66 Rust tests** (`desktop::test`),
  `desktop::lint` clean apart from the pre-existing `bleng-supervisor` dead-code warning,
  `desktop::web-gate`, **5** Playwright tests against a real `bleng-desktop serve`, and all **10**
  window scenes (`resources at exit: {}` each).

## Not proven

- **A real device cancellation.** No attempt to cancel a CoreBluetooth connect on the Mac; the
  Swift backend accepts `cancel_operation` or refuses it, and only a real run says which.
- **The dashboard click end to end.** The fake's blocked peer is not advertised, so the window
  cannot reach it: covering the click needs a second advertised fake peer, which would break
  every existing `count: 1` assertion in the scenes and browser tests. The button and its
  reducer path are unit-tested; the daemon path is integration-tested.
- **Queue overflow** (bounded 64) has no dedicated test.
- **CLI cancellation.** A one-shot CLI has nothing of its own in flight; Ctrl-C still drops the
  socket and lets the grace window clean up.
- A cancellation that arrives *between* two requests (nothing in flight) is answered rather
  than ignored, but no scene exercises that timing.
