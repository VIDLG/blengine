# Changes and debugging · Find the responsible layer

[简体中文](maintenance.zh-CN.md) · [Maintainer handbook](README.md) · [Trace a read](read-path.md)

## Start with an incident

“The page closed but the device is still scanning.” First establish whether the app stopped scanning, exited iteration or shut down the owner. `detach()` ends local observation. To end the native scan, submit a stop and inspect its receipt. To release the backend, await shutdown and check resource counts. An empty list alone cannot tell you what the radio is doing.

For a reproducer, record the OS and host, build version or digest, fixture slot, operation kind, available correlation IDs, event order and structured error. Establish which page, process, owner and connection changed. Keep only necessary local correlation data. Omit device addresses, application payloads and credentials.

| Symptom | Start with | Discriminating experiment |
|---|---|---|
| `begin_*` returned a handle but nothing happened at the peer | [Submission](../../crates/bleng/src/runtime/owner.rs), [actor admission](../../crates/bleng/src/runtime/actor.rs), [gate](../../crates/bleng-core/src/gate.rs) | Did the command reach `BleBackend::dispatch`? Inject full queue, stale session, synchronous rejection and failure after acceptance separately |
| Read timed out, then returned an old value | [Read walkthrough](read-path.md), [I/O reservations](../../crates/bleng/src/runtime/reservations/io.rs) | Target the same characteristic with different bytes. Reverse the domain and terminal arrival order. Check that old evidence cannot complete the new command |
| RSSI or reads stall after services change | [Apple `discovery_blocks_io`](../../backends/apple/src/model.rs), [Android admission](../../backends/android/src/backend.rs) | Invalidate an in-flight discovery. New I/O must stay blocked until the old callback drains. Test callback arrival and watchdog expiry separately |
| A slow subscription on A affects B | [`BackendPort`](../../crates/bleng/src/runtime/backend_port.rs), [notification regressions](../../crates/bleng/src/lanes/notification_tests.rs) | Pause pulls on A and keep consuming B. Inspect `overflow_on_a_slow_link_does_not_drop_or_reorder_peer_batches` |
| A timed Tauri scan keeps running | [`begin_scan`](../../integrations/tauri-plugin-bleng/src/commands/scan.rs), [`ScanTimer`](../../integrations/tauri-plugin-bleng/src/host/scan.rs) | Supply `millis` and delay claiming the start receipt. Timing begins on engine confirmation. Check that a stop for an old session cannot reach a new one |
| JS continues polling after iterator exit | `pullLaneEvents` in [RN](../../integrations/react-native-bleng/src/facade/events.ts) and [Tauri](../../integrations/tauri-plugin-bleng/guest-js/index.ts) | Request `return()` during an idle `next()`. After that pull settles, retries should cease. Detach leaves native scan and subscription control intact. A rejected `delivery.pull_busy` consumer never owns the other pull |
| Resources remain busy after close | [Assembly and cleanup](../../crates/bleng/src/cleanup.rs), [FFI close tests](../../crates/bleng-ffi/src/tests/close.rs) | Separate cancellation before and after ownership transfer, cleanup failure and process death. Inspect `last_close()` and the `callbacks`, `connections`, `pending_io` and `peripherals` counts |

## Trace a startup failure through shutdown

Suppose the host exits before `start()` returns. Establish **who has taken responsibility for disposing the backend**. These checkpoints tell you more than the closed flag on `Central`.

1. **Before assembly.** Rust [`Bleng::new`](../../crates/bleng/src/facade/mod.rs) creates the runtime. `Bleng::open` combines assembly and initialization. RN and Flutter enter through [`Central::start` and `AssemblyBackend`](../../crates/bleng-ffi/src/central.rs). Until gate construction takes ownership, the FFI handoff object owns rollback. Compare disposal counts before and after transfer in the [startup cancellation tests](../../crates/bleng-ffi/src/tests/close.rs).
2. **During assembly.** [`BackendPort::assemble_backend`](../../crates/bleng/src/runtime/backend_port.rs) constructs the gate under lifecycle admission. Once `BackendGate::new` takes over, failed capability checks or ingress binding trigger rollback. Check remaining resources even after a successful `dispose()`. If close races with assembly, follow [`AssemblyAdmission`](../../crates/bleng/src/cleanup.rs) to see when the permit commits or releases.
3. **During shutdown.** [`ShutdownCoordinator::coordinate_shutdown`](../../crates/bleng/src/runtime/owner.rs) revokes observations, initiates cleanup and waits for both the actor and the cleanup outcome. `BackendGate::dispose` takes the backend and releases the command lock before draining ingress and cleaning up platform objects. Dropping the last `Bleng` requests closure. Explicit `shutdown()` lets the caller inspect its result. Read `cancelled_close_waiter_does_not_cancel_owner_shutdown` in the [assembly race tests](../../crates/bleng/src/runtime/tests/assembly.rs) to see why cleanup must outlive its waiter.

## Check the owner, link and database separately

`shutdown()` returns the backend's raw resource counters. `shutdown_checked()` also requires zero counters. A host retaining the raw receipt uses `verify_resource_zero` before installing a successor. If a replacement is interrupted during assembly and cleanup cannot be verified, its predecessor's clean shutdown cannot authorize another attempt.

A `Requested` end records disconnect intent. A failed command can leave a live connection or coincide with a real link loss. The [daemon watcher](../../crates/bleng-server/src/serve/connection.rs) coordinates with the disconnect waiter per link so the lease learns about the end in both event orders. On a transport gap, rebuild from the lease's live inventory and discard unverified GATT trees. See the [session lifetime walkthrough](read-path.md).

Inventory lookups and platform adoptions have separate limits of 32 unresolved commands per kind. A waiter timeout leaves the reservation occupied until settlement. During live discovery, RSSI and Android MTU negotiation can queue behind the discovery watchdog. An orphan callback blocks new work. Snapshot MTU queries and priority receipts release the discovery barrier once dispatched unless cancellation is outstanding.

## Three decisions to keep aligned

**Who defines the error?** Read [`failure.rs`](../../crates/bleng/src/failure.rs) and the [shared cases](../../testkits/facade-contract.json), then the [FFI](../../crates/bleng-ffi/src/failure.rs) and [Tauri](../../integrations/tauri-plugin-bleng/src/error.rs) projections. Branch on `domain` and `code`, preserving `platform` for diagnosis. `bleng.timeout` allows another wait. `bleng.operation.timeout` has settled the operation. Adapters validate transport inputs such as argument types, IPC encoding and window handles. Production Rust code still enforces ownership, admission, deadlines and cleanup. Adapters must preserve the resulting failure domain, code and platform details.

For a [Tauri scan end](../../integrations/tauri-plugin-bleng/src/views.rs) with `reason: "failed"`, branch on the typed `failure`. The existing `error` string mirrors `failure.message` for display. A clean end has no `failure` and `error` is `null`. A delivery failure rejects the pull.

**Which budget ran out?** New commands pass through the bounded [owner submission queue](../../crates/bleng/src/runtime/owner.rs). I/O and subscription transitions on each link share [`MAX_PENDING_IO_PER_CONNECTION`](../../crates/bleng-core/src/contract/types.rs). L2 checks [reservations](../../crates/bleng/src/runtime/reservations/connection.rs). L1 checks the [queue](../../crates/bleng-backend-kit/src/lane.rs) to protect direct gate callers too. Discovery, stable subscription routes and link lifecycles have separate rules. Preserve the failure stage when interpreting `OperationBusy` in the engine and `ResourceExhausted` during backend dispatch.

**Which event can be lost safely?** `BackendPort` acquires separate control and data permits before sending to the actor. Under data pressure, advertisements can be dropped and counted. Losing a notification value fails the affected notification observation. If control evidence cannot enter the queue, the runtime faults because a command could otherwise lose the only evidence needed for settlement. Ingress permits and per-consumer backlog bounds are distinct. Exercise both pressure points when changing either.

**Shared JavaScript behavior.** [shared-js.ts](../../tools/abi/shared-js.ts) owns iterator exit, idle retries and validation for MTU, numeric scan filters and wait deadlines. RN and Tauri supply error classes, pulls and detach functions. Run `pixi run just binding::shared-js-update` after edits and include both generated package files with the source. `pixi run just binding::shared-js-check` checks them. Rust wait and batch limits live in [bleng-core](../../crates/bleng-core/src/contract/types.rs). Extend the [shared cases](../../testkits/facade-contract.json) when changing limits.

## How to approach a change

Suppose a request asks for a new characteristic read option. Does every backend need to understand this option? A page-specific wait budget already fits `wait(timeout_ms)` and belongs at the caller. If it changes what the platform must do, trace the following path.

1. **Define semantics and a counterexample.** Which identities does the request need? When does an unsupported operation fail? Which events prove success? What survives cancellation, timeout, invalidation, disconnect and a late callback? Build a failing case with the [scripted backend](../../testkits/bleng-testkit/src/scenario_backend.rs).
2. **Define the smallest contract.** Check DTOs, validation and completion in [commands](../../crates/bleng-core/src/contract/commands.rs) and [events](../../crates/bleng-core/src/contract/events.rs). Put shared native rules in [backend-kit](../../crates/bleng-backend-kit/src/). Check platform support against [capabilities](../../crates/bleng-core/src/contract/capabilities.rs).
3. **Cover the platforms and engine.** Give Apple, Android and the in-memory backend explicit behavior. Follow [messages](../../crates/bleng/src/runtime/messages/) → [reservations](../../crates/bleng/src/runtime/reservations/) → [facade](../../crates/bleng/src/facade/) for submission, correlation and results. Continuous observations also need [lanes](../../crates/bleng/src/lanes/). When adding a waiter, verify that another device can still progress.
4. **Check each consumer.** RN and Flutter share [FFI views](../../crates/bleng-ffi/src/views/). Check Tauri [commands](../../integrations/tauri-plugin-bleng/src/commands/), [permissions](../../integrations/tauri-plugin-bleng/permissions/) and [guest](../../integrations/tauri-plugin-bleng/guest-js/index.ts). For desktop protocol changes check [wire](../../crates/bleng-wire/) and [server](../../crates/bleng-server/). Decide which entry points should expose the feature. Align behavior while preserving actual platform and transport constraints.
5. **Select tests and record the result.** Put white-box interleavings in sibling `*_tests.rs` files or `src/tests/` (no inline `mod tests` in production modules) and keep test-only helpers in test modules rather than scattered `#[cfg(test)]` methods on production types. Black-box tests under a crate's `tests/` use only the public API, wire or scenario surface. Put cross-framework behavior in the [facade contract](../../testkits/facade-contract.json). Keep both languages of the API docs current. Regenerate projections with their owning tools. Changes to the six [API snapshots](../../api-snapshots/) require independent review. Investigate the source of a diff first.

## Where diagnostics go

Libraries, backends and adapters emit `tracing` records and install no subscriber; the process entry point (CLI, app, test harness) installs the sink. `eprintln!` belongs only to CLI output and receipts, prefixed with `bleng: `. Do not add a print to production code for convenience.

## Run checks from narrow to broad

Run from the repository root. For first-time setup see [project setup](../../README.md) and [test prerequisites](../testing/README.md).

| Change | Start with | Then cover |
|---|---|---|
| Engine and lifecycle | `pixi run just test::bleng` | `pixi run just test::core test::conformance` |
| Shared platform queue | `pixi run cargo test --locked -p bleng-backend-kit --lib` | On macOS run `pixi run cargo test --locked -p bleng-backend-apple -p bleng-backend-android --lib` and confirm platform tests were discovered |
| Facades and failures | `pixi run just binding::api-parity test::facade-contract` | `pixi run just react-native::ubrn-generated-check flutter::generated-check`, then the affected hosts |
| Tooling and fixtures | `pixi run just test::tools lifecycle` | `pixi run just test::tools-fixture` |
| Delivery | `pixi run just package::test` | `pixi run just package::smoke` exercises installed npm packages. For native delivery see [package checks](../testing/README.md) |

Run `pixi run just fmt`, `pixi run just lint` and `pixi run just verify` before submitting. For Markdown also run `pixi run just docs-check-mermaid`. `verify` includes API inventory and shared facade behavior. The complete tooling suite, `test::offline-stress`, `tauri::gate`, `desktop::desktop-e2e` and physical RF runs have separate entry points. `package::gate` accepts an empty `dist/`, so it cannot establish that packages were produced. The [justfile](../../justfile) defines coverage.

## What counts as a fix?

A regression test should reproduce the previous failure and protect neighboring resources. For example, when cancelling a queued read on A, also check that B receives values in order, the next operation on A cannot receive a late reply, and shutdown reaches zero resources. For platform evidence follow the [mobile guide](../testing/mobile-scene-lanes.md) with designated devices, candidate digests, fresh leases and new output directories. Distinguish offline models, ordinary hardware scenarios and system disruption experiments. State untested paths in the [report](../testing/reports/README.md).
