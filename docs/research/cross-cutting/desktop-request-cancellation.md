# Desktop daemon request cancellation

The daemon accepts one foreground operation per carrier session and up to 16 standing
connections per lease. The bounded queue holds up to 64 additional requests, not an event
replay log. A reconnect can reattach to a lease during grace, but cannot recover its old
carrier's queue. See the [desktop guide](../../testing/desktop.md) for client examples.

## Request identity

`connect` accepts an optional `requestId` of 1–64 UTF-8 bytes. Use a unique ID per attempt.
A duplicate in the queue, foreground slot or standing connections is refused before submission.
The refusal is not labelled as the original request's terminal. The `connected` or terminal
`error` frame echoes the accepted request's ID.

`cancel` is read while a foreground operation waits. The session polls dispatch first so a
buffered cancellation cannot overtake installation of the foreground slot. Selection remains
local to the lease:

- With `requestId`, target only that connect. A mismatched operation kind or a miss returns
  `notInFlight`; it never falls back to another attempt.
- Without an ID, prefer the foreground operation. An explicit `connect` can target the latest
  standing connection when the foreground kind differs. With no foreground operation the latest
  standing connection is eligible.
- A queued connect has no platform operation. Removing it releases its queue slot, answers
  `requested`, then returns its `bleng.cancelled` terminal without submitting to the backend.

## Contracts to keep

[OperationSlot](../../../crates/bleng-server/src/serve/operation.rs) records the cancellation
handle while the waiter owns the result. A token prevents an old guard from clearing a newer
recording. Standing connects are indexed in the [lease](../../../crates/bleng-server/src/serve/leases.rs)
so reusing a textual client ID cannot transfer an old attempt to a new lease.

For a submitted operation, `cancelResult` carries `bleng_core::CancelOutcome` and, when known,
the attempt's `requestId`. `requested` is not rollback. Neither a cancel receipt nor a cancellation
fault (`error.cancelRequestId`) spends the original wait. Only the operation terminal closes it.
An abandoned waiter does not prove the backend stopped. The daemon must reap a late successful
connection, scan or subscription and must not publish it to an unrelated lease.

## Coverage

- `pixi run just desktop::test` exercises [carrier sessions](../../../crates/bleng-server/src/serve_tests.rs),
  ownership, queued and concurrent cancellation, admission limits, reattachment and late cleanup.
- `pixi run just desktop::web-test` checks per-attempt pending state and the Tauri transport.
- `pixi run just binding::ts-check` verifies the generated wire types. Schema changes belong in
  [bleng-wire](../../../crates/bleng-wire/src/lib.rs), never in a second handwritten frame list.

These are offline tests. They do not establish that a platform accepted cancellation or that a
remote device rolled back a previously submitted operation.
