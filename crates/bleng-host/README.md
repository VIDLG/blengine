# `bleng-host` — the composition root for one owner

This crate answers one question: *"start one BLE owner on this machine and let me use it."* It
picks a backend, assembles BLeng **through the supervisor**, and exposes typed operations. It owns
no transport, no framing, no clients, no UI and no timers.

```text
BackendChoice ──▶ provider::backend ──▶ OwnerSession ──▶ SessionSupervisor ──▶ Bleng
                   (apple; or a backend        (the platform boundary)     (recovery, lanes)     │
                    the caller injected)                                                   ▼
                                                       Host { supervisor, context, … }
```

`BackendChoice` names only the backend this crate can build for real: `AppleRust` — the Rust
CoreBluetooth backend in `platforms/apple-rust`, linked with `apple-rust-backend`. A caller that has
its own backend — a lab backend, a platform stack assembled elsewhere, the in-memory double in
`testkits/blehub-testkit`'s `environment` half — uses `Host::assemble_with(backend, label)`, the same seam iOS/Android use.
No test double lives in this crate or is reachable from a production build of it.

There is no second Apple backend: a build without `apple-rust-backend`, or on a non-Apple target,
fails as a typed `NotLinked` instead of silently substituting a double.

## Reading order

| Step | File | What to look for |
|---|---|---|
| 1 | `src/lib.rs` module doc + `HostError` | the contract with callers: every failure is typed, nothing panics |
| 2 | `Host::assemble` / `assemble_with` | backend → capabilities → recovery context → supervisor → `start()`; the returned adapter snapshot is *observed*, not guessed |
| 3 | `src/provider.rs` | `BackendChoice::AppleRust` — the backend this crate can build *for real* — and why an unlinked Apple build is a typed `NotLinked` instead of a silent substitute |
| 4 | `assemble_with` + `bleng_supervisor::NativeSessionFactory::from_backend` | the supervisor's platform boundary: the host hands its backend to the factory, and the resource list `shutdown` must prove zero comes back from the supervisor |
| 5 | `src/operation.rs` | `OperationSlot` / `InFlightOperation` / `SlotGuard`: a handle to "what this host is waiting on", usable while the host itself is borrowed; `InFlightOperation` is a wire `kind` plus `Arc<dyn bleng::PendingOperation>`, so adding an operation never adds a second list here; the guard, not a separate call, ends the recording |
| 6 | one simple operation — `set_adapter_enabled` | `begin_*` → `slot.record(...)` → `wait(timeout)` → `drop(recorded)`; that shape repeats, and the guard is what ends the recording (even when the wait future is dropped) |
| 7 | one handoff — `begin_connect` | `ConnectionHandoff { operation, lane }`: the result is polled once, the **end** is observed separately |
| 8 | one lane — `begin_scan` → `ScanHandle` | `wait_started` (the typed start) + `next_event` (advertisements, then the terminal) |
| 9 | `shutdown` (line ~241) | `&mut self`: shutdown **consumes** the owner and returns the supervisor's `ResourceSnapshot` |
| 10 | `src/wire.rs` | the two supervisor vocabularies (`by`, notification end reason) mapped to the protocol's own enums |

## The three rules this crate encodes

1. **Submission is not delivery.** `begin_scan`, `begin_connect`, `begin_notifications` return
   `Ok` when the platform *accepted* the command. The BLE answer is the operation's `wait`, and
   the ongoing stream is the lane. A caller must never treat `Ok` as "it worked".
2. **One operation in flight.** Every `begin_*` is bounded by the supervisor's single-operation
   contract, which is why `Host` is used behind one mutex by every front end.
3. **Shutdown is a proof, not a cleanup call.** `shutdown` returns the resource counters the
   platform session reported; `{"callbacks": 0}` is the evidence, an empty map is not.

## Public surface (what a front end may call)

Every operation has a **submission** (`begin_*`, returning a `PendingCommand` or a lane handoff)
and a **waiting convenience** with the same verb (`read_characteristic(...)` is exactly
`begin_read_characteristic(...)?.wait(ms)`). One path submits, so no operation can be reached
without its typed identity, its slot recording and its cancellation.

- life cycle: `assemble(BackendChoice)` or **`assemble_with(backend, label)`** (the mobile seam: the
  platform creates the BLE stack and hands it over), `capabilities()`, `adapter_snapshot()`,
  `shutdown()`
- adapter: `begin_observe_adapter()` → `AdapterHandoff`, `begin_set_adapter_enabled(enabled)` →
  `PendingCommand`, `set_adapter_enabled(enabled, timeout_ms)`
- scan: `begin_scan(ScanOptions)` → `ScanHandle` (`wait_started`, `cancel_start`, `next_event`),
  `begin_stop_scan(session)` → `PendingCommand`, `stop_scan(session, timeout_ms)`
- link: `begin_connect(peripheral)` / `begin_auto_connect(peripheral)` → `ConnectionHandoff`,
  `begin_disconnect(connection)` → `PendingCommand`, `disconnect(connection, timeout_ms)`
- GATT: `begin_discover_gatt`, `begin_read_characteristic`, `begin_write_characteristic`,
  `begin_read_descriptor`, `begin_write_descriptor`, `begin_read_rssi`, `begin_query_mtu`,
  `begin_request_mtu`, `begin_set_connection_priority`, `begin_refresh_gatt_cache` — each also as a
  waiting convenience with the same verb
- system: `begin_bond(pin)` / `begin_remove_bond()` → `BondPending` (terminal + progress lane),
  `begin_query_devices(kind, service_uuids)`, `begin_associate_companion(...)`,
  `begin_companion_presence()` → `CompanionPresenceHandoff`
- notifications: `begin_notifications(...)` → `NotificationHandoff`,
  `begin_disable_notifications(...)` → `PendingCommand`, `disable_notifications(...)`

The two supervisor facts a client renders are **mapped** here (`connection_end_by`,
`notification_end_reason`) into the protocol's own enums (`ConnectionEndByDto`,
`NotificationEndReasonDto`). The wire enum lives in `bleng-protocol` so a front end switches on a
closed set; the conversion cannot live there, because a schema must not depend on the runtime crate.
Every Rust host already sees both types through this crate, so this is the one place they meet.

Types an adapter needs are re-exported here (`ScanOptions`, `ConnectionHandoff`,
`ConnectOperation`, `NotificationEvent`, `ResourceSnapshot`, labels' inputs, …), so a consumer does
not have to depend on `blehub`/`bleng` for a name.

## The Apple backend

`src/apple_rust.rs` links `platforms/apple-rust` (`blehub-apple`) when `apple-rust-backend` is on
an Apple target, and constructs `AppleBackend` directly. That is why there is no Swift package, no
`@_cdecl` launcher, no UniFFI staging and no backend handoff in this crate: the Rust process is the
only owner of the radio, so there is no second runtime to reconcile. Enable the feature on macOS
and iOS; the crate is empty elsewhere, so a normal build costs nothing.

## Tests

`src/lib_tests.rs` exercises an injected backend end to end — `testkits/blehub-testkit` supplies an
in-memory one, and the injection uses the same `assemble_with` seam a phone uses. Integration-shaped tests live with the
front ends (`examples/desktop/cli/tests/`, the plugin's mock-runtime tests). Gate:
`pixi run just desktop test` (and `just desktop apple-rust-build` or `desktop::check-apple` when
touching the Apple path).
