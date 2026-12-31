# Trace a GATT read

[简体中文](read-path.zh-CN.md) · [Maintainer handbook](README.md) · [Next · Changes and debugging](maintenance.md)

## Start with a hardware-free experiment

From the repository root in a prepared Pixi environment, run this test. Open the [test source](../../crates/bleng/src/runtime/tests/characteristic_io.rs) and find the function with the same name. Expect one test to run.

```sh
pixi run cargo test --locked -p bleng --lib read_timeout_retains_slot_until_late_domain_and_terminal
```

Two requests target **the same connection, session and characteristic**. Cover the last assertion and predict which bytes the second caller will receive.

| Step | Input | What the engine must remember |
|---|---|---|
| 1 | Command 1 connects and command 2 discovers services | The committed database contains characteristic 30 |
| 2 | Command 3 reads characteristic 30 and the caller times out after 20 ms | The caller has finished waiting. Command 3 still has a reservation |
| 3 | Command 4 reads characteristic 30 again | The two results belong to distinct requests even though the target is identical |
| 4 | Inject `[0, 255]` and a successful terminal for command 3 | This evidence settles only command 3 |
| 5 | Inject `[128]` and a successful terminal for command 4 | The second read returns only `[128]` |

`ScenarioBackend` gives this test control over event order. It verifies L2 correlation. To determine when an operation actually reaches the OS, inspect the L1 queue and native callbacks.

## Where four entry points meet

| Starting point | Follow it to |
|---|---|
| [RN `beginRead`](../../integrations/react-native-bleng/src/facade/gatt.ts) or [Flutter `beginRead`](../../integrations/flutter-bleng/lib/src/facade/gatt.dart) | Generated bindings enter [`CentralGattSession::begin_read_characteristic`](../../crates/bleng-ffi/src/views/gatt.rs). The session already carries the connection and GATT session identity |
| [Tauri `beginReadCharacteristic`](../../integrations/tauri-plugin-bleng/guest-js/index.ts) | The [Rust command](../../integrations/tauri-plugin-bleng/src/commands/gatt.rs) parses string IDs and gives the webview an operation number through the [submission table](../../integrations/tauri-plugin-bleng/src/host/submissions.rs) |
| [Desktop GATT request](../../crates/bleng-server/src/serve/gatt.rs) | The service checks the resources available to the client and uses its own wait and cancellation path into the engine |

Set a breakpoint in [`Bleng::begin_read_characteristic`](../../crates/bleng/src/facade/mod.rs). Every path now has a `connection`, `session` and `characteristic`. If one framework alone misses this breakpoint, start with its input conversion, permissions and handle lifetime.

## Five checkpoints on one request

```mermaid
sequenceDiagram
    participant C as Caller
    participant A as RuntimeOwner and actor
    participant G as BackendGate
    participant B as Platform backend
    C->>A: begin_read_characteristic
    A-->>C: ReadOperation
    A->>A: Check identity and register waiter and reservation
    A->>G: dispatch
    G->>B: ReadCharacteristicCommand
    B-->>G: Admission outcome
    G-->>A: DispatchResolved
    B-->>A: CharacteristicRead via ingress
    B-->>A: CommandCompleted via ingress
    A-->>C: wait receives bytes
```

The diagram shows a common ordering. The caller can start waiting earlier. The backend can emit events before `dispatch` returns.

1. **Submission.** [`RuntimeOwner::submit_operation`](../../crates/bleng/src/runtime/owner.rs) checks the lifecycle, allocates a `CommandId`, creates a result channel and submits a `BeginItem` to a bounded queue. A full queue can reject immediately. Even after a handle is returned the actor may reject the operation.
2. **Admission.** [`BeginRead::handle_begin`](../../crates/bleng/src/runtime/messages/io.rs) calls [`BlengActor::admit_validated_io`](../../crates/bleng/src/runtime/actor.rs). Check initialization, connection, committed topology, read properties and budget. `launch_dispatch` resolves the pre-dispatch cancellation race, reserves the command and uses `spawn_blocking` to call the synchronous [gate](../../crates/bleng-core/src/gate.rs). The reservation records which facts the command still needs. The waiter holds a channel back to the caller. Their lifetimes can differ.
3. **Native queue.** Both platforms use [`OperationLane::try_push_back`](../../crates/bleng-backend-kit/src/lane.rs) to bound active plus queued work per connection. On Apple follow [`read_characteristic`](../../backends/apple/src/backend.rs) into [`drive_io`](../../backends/apple/src/gatt.rs), then the [delegate](../../backends/apple/src/delegate.rs) back into `handle_characteristic_value`. On Android follow [`read_characteristic`](../../backends/android/src/backend.rs) into [`drive_io_loop`](../../backends/android/src/jni_bridge.rs), then `nativeCharacteristicRead` into [`on_characteristic_read`](../../backends/android/src/io.rs). Check whether the native object matches the active operation.
4. **Callbacks meet dispatch results.** [`Shared::act`](../../crates/bleng-backend-kit/src/shared.rs) collects events under the state lock and delivers after releasing it. The [weak ingress handle](../../crates/bleng-core/src/ingress.rs) forwards events to [`BackendPort::on_event`](../../crates/bleng/src/runtime/backend_port.rs). The actor receives them via `handle_ingress_event` and learns the dispatch result via `handle_dispatch_result`. Evidence related to an unresolved dispatch can require buffering. If a backend rejects synchronously but also produces evidence owned by that command, inspect the fault path in [`CommandProgress::resolve_rejected_dispatch`](../../crates/bleng/src/runtime/reservations/command_progress.rs).
5. **Settlement.** In [`IoSlot::matches_domain`, `record_event` and `waiter_result`](../../crates/bleng/src/runtime/reservations/io.rs), check command, connection, session and characteristic IDs. Read success needs a matching `CharacteristicRead` and a successful `CommandCompleted`. A failed terminal can settle the waiter directly. `settle_waiter_if_ready` delivers the result. `BeginRead::decode_success` checks the target again and extracts bytes. Other operation kinds can require only terminal evidence. Check their individual rules.

## Three outcomes that are easy to confuse

| Observation | What it establishes | Next action |
|---|---|---|
| `bleng.timeout` | The wait deadline elapsed. [`ResultClaim`](../../crates/bleng/src/runtime/operation.rs) returns the unconsumed ticket to its slot | A caller retaining the operation can wait on the same handle again. Submitting another write could write twice |
| `cancel()` returns `requested` | Cancellation was accepted. It can prevent native submission before dispatch. Platform constraints apply once submitted | Read the original operation result. Cancellation alone cannot guarantee remote rollback |
| `bleng.operation.timeout` | The operation failed with a timeout, possibly from the platform or watchdog | Check whether the link retired before deciding whether to create a new connection and operation |

Only one waiter can claim a result at a time. Follow [`Operation::wait`](../../crates/bleng/src/facade/operations.rs) and [`ResultSlot::claim_wait_until`](../../crates/bleng/src/runtime/operation.rs) to understand deadlines and dropped waits. After consumption the FFI handle can report `bleng.operation_result_consumed` while Tauri returns `unknown_operation` for an ID already removed. Both representations are recorded under `afterTerminal` in the [shared contract](../../testkits/facade-contract.json).

## What if notifications arrive alongside the read?

For one characteristic instance on one connection and session, a pending read and an enable or disable exclude each other. Writes and ordinary descriptor operations can queue in either order. Only the subscription operation owns CCCD writes. [L2 reservations](../../crates/bleng/src/runtime/reservations/connection.rs) and [L1 admission](../../crates/bleng-backend-kit/src/notifications.rs) apply the same [conflict matrix](../../crates/bleng-core/src/contract/capabilities.rs) to different evidence. L2 reports a busy operation. L1 rejects a conflicting direct dispatch with `InvalidState` before emitting any events.

- **Apple** uses one CoreBluetooth callback for both sources. Even after a successful disable, a late value could look like a read reply. The [backend](../../backends/apple/src/model.rs) remembers the [native object by weak identity](../../backends/apple/src/native.rs) until deallocation or link retirement. A new session ID can still refer to the same object. If the read remains blocked after rediscovery, explicitly reconnect and discover again. A new subscription can use the object. Never treat the next update as proof of a read.
- **Android** API 33+ delivers a separate byte array for each source. During a stable subscription an explicit read can complete while a notification remains queued for its own consumer. Android 31–32 reads a mutable characteristic value and retains exclusive access. If invalidation races with JNI submission, the submitter finishes [deferred unregister](../../backends/android/src/io.rs) after returning from JNI. The [link](../../backends/android/src/link.rs) holds subsequent native I/O, including re-enabling notifications, until all its cleanup finishes. Other links can proceed.

## How long is the database valid?

`Bleng::begin_discover_gatt_lane` creates the operation and a revocation signal together. The [discovery reservation](../../crates/bleng/src/runtime/reservations/gatt.rs) moves its guard into the committed database. Native invalidation, successful replacement or refresh, link loss and shutdown release the guard. Failed rediscovery leaves a still-valid previous database intact. A late waiter can receive a successful historical receipt with an already revoked session.

Observe `validity.invalidated()` in Rust, `session.awaitInvalidated()` in RN and Flutter, `awaitGattInvalidated(connection, session)` in Tauri or `gattInvalidated` on the daemon. A timed-out observation can be retried. Discard stale handles and explicitly rediscover on a live connection. Only install results belonging to the current owner, connection and session. If a client missed events during a transport gap, discard unverified cached topology on reattachment.

Before charging a scan lane's pending observation budget, `BlengActor` resolves the advertisement's session to its original start command. A late advertisement cannot consume a successor's slots. Start and stop control events still reach detached observers.

For notifications on other handles, follow [`ObservationRouter::publish_routed`](../../crates/bleng/src/lanes/mod.rs) and [notification routing](../../crates/bleng/src/lanes/notification.rs) by subscription ID and GATT session. After `GattInvalidated`, old-session values must stay out of new subscriptions.

Try two more tests. The [facade test](../../crates/bleng/src/tests/facade_tests.rs) separates `wait` from `cancel`. The [multi-device test](../../crates/bleng/src/runtime/tests/multi_device.rs) reuses characteristic IDs across two peers to check routing isolation.

```sh
pixi run cargo test --locked -p bleng --lib public_read_operation_wait_and_cancel_are_independent
pixi run cargo test --locked -p bleng --lib one_gate_two_peripherals_keep_gatt_operations_and_notification_routes_independent
```

If command 4 receives command 3's value, where would you look first? Inspect the `CommandId` L1 put on the event. If that ID is already wrong, investigate native callback correlation. If it is 3, follow L2 `matches_domain` and waiter routing. If the engine delivered correctly, check the L3 operation or handle mapping.
