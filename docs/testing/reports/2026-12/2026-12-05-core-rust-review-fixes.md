# Core Rust review: defects fixed in the contract, engine and both backends

Status: **landed in the working tree 2026-12-05, host-verified only.** No RF, simulator or
device lane was run for this change; every behaviour below is proven by host tests. The Apple RF
lanes (`just tauri::apple-radio-scenes`, `apple-radio-faults`) and the Android lanes must be re-run
before any of it is device evidence.

Scope: `crates/blehub`, `crates/blehub-backend`, `crates/bleng`, `crates/bleng-facts`,
`crates/bleng-host`, `crates/bleng-uniffi` (one enum variant), `platforms/apple`,
`platforms/android`, plus the mechanical fallout in the protocol TS, the ubrn bindings, the RN
end-reason mapping and three standalone Tauri lock files.

## Defects fixed

| # | Where | Defect | Fix |
|---|---|---|---|
| 1 | `blehub-backend/src/shared.rs` | Lost wakeup: the drainer cleared `draining` *after* unlocking the queue that it had seen empty, so a concurrent producer saw a stale `true` and its batch (possibly a terminal) waited for an unrelated later `act`. Affects both backends. | The role is released under the same lock acquisition that observes the empty queue; the guard only covers unwinding. Test `concurrent_producers_never_strand_a_batch`. |
| 2 | `blehub-backend/src/timer.rs` | `TimerService::shutdown` called from an expiry on the timer thread joined its own thread (EDEADLK panic). | Joining is skipped on the timer thread; the sentinel still stops the loop. Test `shutdown_from_an_expiry_on_the_timer_thread_returns`. |
| 3 | `bleng/src/runtime/backend_port.rs` | One ingress budget for everything: when 512 queued events were reached, any non-advertisement event — including a notification burst — faulted the **whole owner** (every link). | Two budgets: *data* (advertisements, notification values; 1024) and *control* (512). Exhausted data drops the item and fails only its own lane (`fail_notification_overflow` → `ValueOverflow`); only exhausted control faults the owner. Tests in `backend_port.rs` and `ingress_overflow_fails_only_the_bound_lane`. |
| 4 | `bleng/src/runtime/operation.rs` | `wait(timeout)` consumed the single result on timeout, so a JS/FFI caller polling with short timeouts lost the real outcome (`OperationResultConsumed`). | A timed-out wait hands its claim back synchronously; a dropped wait hands it back when its private task is torn down. Only a delivered outcome consumes. Tests updated across `bleng`, `bleng-uniffi` and the Tauri plugin to pin the new rule. |
| 5 | `bleng/src/runtime/actor.rs` | Same-connection submissions raced: each dispatch runs on its own blocking task, so admission *refused* (`OperationBusy`) a second command while a sibling had not answered its dispatch — `begin_write` then `begin_read` failed at random. | Same-connection submissions are **parked** and admitted in submission order once the connection has nothing awaiting a dispatch answer (`OperationSpec::admission_scope`). Validation still runs against settled state; parked items keep their submission permit (bounded) and are answered on shutdown. Three tests rewritten from "rejects" to "parks then dispatches in order". |
| 6 | contract + engine + both backends | Service Changed was silent: Apple cleared subscriptions without an event, Android had no `onServiceChanged`. Subscriptions looked alive but never delivered, and the stale route blocked rediscovery (`GattBusy`) forever. | New `BleEvent::GattInvalidated { connection_id, gatt_session_id }`; both backends retire the session's work with terminals and emit it once; the engine drops the committed database and the session's routes; the notification lane ends with the new `NotificationEndReason::GattInvalidated`. Tests: `gatt_invalidation_retires_the_session_and_its_routes_so_rediscovery_can_proceed`, the lane test, and backend state tests. |
| 7 | `bleng/src/lanes/mod.rs` | (found while doing 6) the notification fan-out filter would not have forwarded `GattInvalidated`. | Added to the filter. |
| 8 | `bleng-host/src/lib.rs` | Assembly queried capabilities before opening the owner (twice in total, and a failure there left the backend undisposed); `shutdown` reported a constant `callbacks=0`. | Capabilities come from the opened owner; shutdown returns the backend's own `active_resource_counts()`. |
| 9 | `blehub` ids | Wire decoding of `BluetoothUuid` kept the raw text, so two spellings of one UUID could compare unequal. | Decoding canonicalizes and refuses non-UUID text. Test in `bleng-protocol`. |

Backend-specific fixes are listed in the two subagent summaries recorded in this session; the
headlines:

- **Apple** — teardown CoreBluetooth calls (watchdog expiry, dispose, didDisconnect) now run under
  the state lock, matching the SAFETY claim; every delegate method is `catch_unwind`-guarded and
  fails closed; an *orphan fence* stops a retired operation's late native reply from completing
  the next operation on the same attribute; write-without-response capacity expiry fails only the
  parked write instead of retiring the link; adapter loss now settles in-flight connect/disconnect
  commands; a failed value update without a read is no longer delivered as a notification;
  restored peripherals are pinned and given the delegate (a restored *link* still has no contract
  representation — see limits).
- **Android** — `onServiceChanged` (API 31+); RSSI and MTU no longer share one I/O key (an
  unsolicited MTU change used to fail an active RSSI read); every JNI entry is `catch_unwind`-
  guarded, threads attach permanently with a local frame per call, and pending exceptions are
  always cleared; a scan start/stop race that could orphan a platform scan and a bond-receiver race
  that could hang a bond forever are closed; Android's 5-starts/30 s scan throttle is refused at
  dispatch with a typed `ResourceExhausted` instead of silently returning nothing;
  `CompanionDeviceService` handles the API 31–32 `String` overloads.

## Cleanups

- `CommandDispatchError::FfiContract` and `EventSinkError::UnexpectedCallback` (never constructed)
  removed; `BleHubError::FfiContract` renamed `ContractViolation` (failure code
  `contract_violation`; the RN reason table follows).
- `BLEHUB_CONTRACT_VERSION` 7 → 8 (new event variant).
- The ambiguous generic `From<StreamSubmissionError> for OperationFailure` (it mapped
  `Unavailable` to a different domain than the adapter/companion functions) removed; it had no
  caller.
- `bleng` runtime: two named worker threads per owner instead of one per CPU.
- `scopeguard` moved to `bleng`'s dev-dependencies (test-only use); the three standalone Tauri
  lock files lose that edge.
- `CancelOutcome::Requested` now documents the engine rule it relies on: cancellation wins over an
  outcome that arrived just before the answer, so a backend must answer `AlreadyTerminal` for work
  it already completed.

## Reviewed snapshot change

`api-snapshots/bleng-{rust,kotlin,swift}.txt`: one appended variant,
`ForeignNotificationEndReason::GattInvalidated` (Kotlin `GATT_INVALIDATED`, Swift
`gattInvalidated`). The three `blehub` DTO snapshots did not change. The freeze inventory and the
ubrn bindings were regenerated from the same image; the RN mapping reads ordinal 4 as
`'gattInvalidated'`, which `BlengEndReason` now includes.

## Commands run (all green)

```text
pixi run env -u RUSTC_WRAPPER cargo fmt --all -- --check
pixi run env -u RUSTC_WRAPPER cargo clippy --workspace --all-targets -- -D warnings
pixi run env -u RUSTC_WRAPPER cargo test --workspace --no-fail-fast   # outside the sandbox: server/CLI tests bind sockets
pixi run env -u RUSTC_WRAPPER cargo test -p bleng                      # 336 lib tests, repeated 5x for the claim-return races
pixi run env -u RUSTC_WRAPPER just binding::snapshot-check
pixi run env -u RUSTC_WRAPPER just binding::freeze-inventory-check
pixi run env -u RUSTC_WRAPPER just react-native::ubrn-generated-check
pixi run env -u RUSTC_WRAPPER just tauri::plugin-test                  # 32 passed
pixi run env -u RUSTC_WRAPPER just tauri::plugin-lint
pixi run env -u RUSTC_WRAPPER just desktop::api-parity
pixi run python -m unittest tools.tests.test_layering
(integrations/react-native-bleng) npm run typecheck
(tests/consumers/react-native-bleng) npx --no-install jest --runInBand  # 242 passed
(frontends/dashboard) pnpm test                                         # 86 passed
```

Backend agents additionally ran `cargo clippy -p blehub-android --target {aarch64,x86_64}-linux-android`,
the seam's `javac -Werror` against android-37, the five seam tooling tests, and an offline
`cargo check -p blehub-apple --target {aarch64-apple-ios,aarch64-apple-ios-sim}`.

## Limits and follow-ups

- **No device evidence.** Service Changed needs a fixture that changes its database; the API 31–32
  companion path needs such a phone; the Apple threading/panic/fence changes need the Mac RF lanes.
- A restored CoreBluetooth link cannot become a `Connection`: no event lets a backend announce a
  link it did not open. Adopting it today is `query_devices(Connected)` + `connect`.
- Notification delivery is still one value per pull across JSI; a batch pull would need a new
  UniFFI method and RN adoption.
- The per-operation boilerplate in `bleng/src/facade/operations.rs` (one hand-written handle per
  operation) was left as is: collapsing it into a generic handle would expose the private
  `OperationSpec` types in the public interface and is a separate, behaviour-free refactor.
