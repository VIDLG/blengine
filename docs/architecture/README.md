# BLEngine maintainer handbook · Start here

[English](README.md) · [简体中文](README.zh-CN.md) · [Documentation](../README.md)

**Start with [`Bleng::begin_read_characteristic`](../../crates/bleng/src/facade/mod.rs) and [a read test](../../crates/bleng/src/runtime/tests/characteristic_io.rs).** The first shows what the caller submits. The second shows which facts the engine must receive before it can return bytes. Follow the same questions when reading writes, discovery and subscriptions.

| Task | Suggested route | Question to answer |
|---|---|---|
| Take over the project | This page → [Trace a read](read-path.md) → [Changes and debugging](maintenance.md) | Who can settle an operation, and on what evidence? |
| Investigate an incident | [Start from a symptom](maintenance.md) → [Operation timeline](read-path.md) | Did submission fail, did completion stall, or did delivery fail? |
| Add a feature or platform | [Responsibilities](#responsibilities) → [Change checklist](maintenance.md) → [Plan §§2 and 16](../../.plan/PLAN.md) | Where does the rule belong and which consumers need tests? |
| Integrate with an app | [RN](../../integrations/react-native-bleng/API.md) · [Flutter](../../integrations/flutter-bleng/API.md) · [Tauri](../../integrations/tauri-plugin-bleng/API.md) | How does a caller obtain handles, read results and shut down? |

## Why these boundaries exist

A page submits a read and stops waiting after 20 ms. The peripheral replies after 40 ms. Meanwhile another page reads the same characteristic. Routing by UUID could give the old response to the new caller. Releasing the native slot on a caller deadline could start a second operation while the OS still considers the first active. A single queue across devices would let a slow peripheral stall every other device.

BLEngine separates three decisions.

1. **Who may use this object?** Each owner manages its connections and GATT sessions. Handles identify provenance and lifetime. A UUID can occur on multiple devices or on several characteristic instances on one device.
2. **How far did the platform get?** A backend knows what the OS accepted, which native object produced a callback and what can still be cancelled. Each link progresses independently and retains correlation for outstanding callbacks.
3. **What can the caller conclude now?** The engine pairs callbacks with commands, distinguishes caller deadlines from terminal results and routes observations. Frameworks expose those results through their own transports. Device selection, business retries and resubscription belong to the app.

## Responsibilities

Arrows show call and callback flow. The [layering test](../../tools/tests/test_layering.py) independently checks declared dependencies.

```mermaid
flowchart TD
    Mobile[RN and Flutter] --> FFI[bleng-ffi Central]
    FFI --> Engine[Bleng]
    Webview[Tauri WebView] --> Plugin[tauri-plugin-bleng]
    Plugin --> Engine
    Agent[DSH or Zed] --> MCP[bleng-mcp]
    MCP --> Client[bleng-client]
    Commands[Desktop commands] --> Client
    Client --> Server[bleng-server and bleng-wire]
    Server --> Engine
    Engine --> Owner[RuntimeOwner and BlengActor]
    Owner --> Gate[BackendGate]
    Gate --> Native[BleBackend implementation]
    Native --> Ingress[BackendEventIngressHandle]
    Ingress --> Port[BackendPort]
    Port --> Owner
    Owner --> Wait[One operation result]
    Owner --> Router[ObservationRouter]
    Router --> Streams[Scan, link and notification lanes]
```

| Layer | Source entry points | Decisions owned here |
|---|---|---|
| L0 contract | [`bleng-core`](../../crates/bleng-core/src/lib.rs) · [`BackendGate`](../../crates/bleng-core/src/gate.rs) | Commands, events, values, errors and `BleBackend`. Synchronous validation, binding, dispatch, cancellation and exclusion against close. Higher layers track connections and async waits. |
| L0 backend infrastructure | [`bleng-backend-kit`](../../crates/bleng-backend-kit/src/lib.rs) | Per-link operation queue, watchdogs, scan predicates and delivery after locked mutation. Native objects stay on each platform. |
| L1 platform | [Apple](../../backends/apple/src/backend.rs) · [Android](../../backends/android/src/backend.rs) · [In-memory](../../backends/in-memory/src/environment.rs) | Translate commands to native calls, correlate callbacks, serialize GATT and handle invalidation and cleanup. The in-memory implementation provides repeatable offline behavior. |
| L2 engine | [`Bleng`](../../crates/bleng/src/facade/mod.rs) · [`RuntimeOwner`](../../crates/bleng/src/runtime/owner.rs) · [`BlengActor`](../../crates/bleng/src/runtime/actor.rs) | Bounded submission, identity checks, reservations, completion rules, event routing and shutdown in one owner generation. `provider` selects explicitly enabled backends. |
| L3 integration | [FFI](../../crates/bleng-ffi/src/central.rs) · [Tauri](../../integrations/tauri-plugin-bleng/src/lib.rs) · [Server](../../crates/bleng-server/src/serve/mod.rs) · [Wire](../../crates/bleng-wire/src/lib.rs) | Foreign handles, webview operation tables, client leases and transport encoding. Tauri calls Rust in process. The desktop service manages multiple clients. |

**Where should an abstraction live?** A limit shared by the engine and both backends belongs in the L0 contract. The backend kit owns the queue algorithm. L2 still checks whether the request belongs to the current session. L1 declares whether the platform can distinguish read replies and notification snapshots. L0 owns [the conflict matrix](../../crates/bleng-core/src/contract/capabilities.rs). Both L1 and L2 apply it using the facts each layer owns. The webview operation table belongs to Tauri. Ask which component has the facts to decide before sharing code.

The [CLI](../../apps/bleng-cli/) assembles one `bleng-desktop` binary. Its [MCP adapter](../../crates/bleng-mcp/) and one-shot daemon commands share the [client channel](../../crates/bleng-client/src/channel.rs). Only the server owns BLE leases. An MCP `deviceRef` is a scoped reference, not a platform ID or proof of device identity.

## Which files should I change?

Work inward from the symptom until you find the first incorrect decision. If Dashboard still shows a connection, look for its `ConnectionStateChanged`. When the engine and host both received the end, follow the UI projection. When only one platform failed to emit the end, inspect its callback correlation and watchdog.

| Directory | How to use it |
|---|---|
| [crates](../../crates/README.md) and [backends](../../backends/README.md) | Read the caller contract in `crates/bleng/src/facade`, then follow `runtime`, `lanes` and the platform implementation. Rust data definitions in `bleng-core` own the shared contract |
| [integrations](../../integrations/README.md) | Handwritten facades own language conventions, arguments and lifecycle. Regenerate TS and Dart bindings and symbol anchors from their sources |
| [frontends](../../frontends/README.md) and [examples](../../examples/) | The former owns Dashboard and the scene contract. The latter demonstrates usage. Compare a sample to its package API when debugging |
| [testkits](../../testkits/README.md) and [tests](../../tests/README.md) | Scripted backends control callback order. `tests/consumers` exercises downstream apps, `tests/scenes` defines scenarios and `tests/peripherals` operates hardware fixtures |
| [just](../../just/) and [tools](../../tools/README.md) | Find the script behind the recipe. Builds, device leases, evidence checks and packaging have separate owners. `.work/` and `dist/` contain local outputs |

## Understand identity before recovery

| Identity | Scope | What changes its validity |
|---|---|---|
| `Bleng` / owner | One runtime generation. RN and Flutter use `Central.start` to assemble and initialize it. `owner_id()` coordinates retention and retirement within a process | Explicit shutdown ends the generation. A closed FFI `Central` cannot restart |
| `PeripheralId` | A peripheral retained by one backend. For identity across launches, check the platform limits of `begin_adopt_platform` | Reacquire after eviction, native object invalidation or manager replacement |
| `ConnectionId` | One link lifecycle | Reconnection allocates a fresh ID, even for the same device |
| `GattSessionId` and attribute IDs | Committed GATT topology on that connection | Rediscover after invalidation, successful replacement or disconnect. A failed discovery can preserve the previous topology only while it remains valid |
| `SubscriptionId` | A subscription on a specific connection, session and characteristic | Subscribe again as needed after disable, invalidation or disconnect |
| `CommandId` | One submission and its callbacks | Another `wait` on the operation uses the same command. Another `begin_*` submits a new command |

Independent owners can allocate equal numbers. Tauri reuses a `ResourceScope` across `reopen` calls to continue scan, connection, GATT session and subscription ID sequences. Old callbacks, peripheral handles and operation capabilities stay with the retiring owner.

- **same-owner** keeps the original `Bleng` and backend. The [Apple manager](../../backends/apple/src/backend.rs) can be replaced under specific conditions. Process identity alone cannot establish whether replacement happened.
- **fresh-owner** retires the previous owner within the process, verifies cleanup and zero resources, then assembles a new `Bleng` and backend. The mobile FFI path requires a new `Central`.
- **fresh-process** requires a new process and boot identity. The old process disappearing cannot establish zero resources. A restoration callback proves the OS handed back state. Subsequent connection, reads or subscriptions establish application recovery.

## Which sources answer which questions?

[Project rules](../../AGENTS.md) and the [approved plan](../../.plan/PLAN.md) define constraints and exit conditions. This handbook explains the implementation. Pick a validation path in the [testing guide](../testing/README.md). Check equipment, hashes and failure scope in [candidate reports](../testing/reports/README.md). [Research](../research/README.md) preserves the background of earlier decisions, including the former Supervisor proposal in the [historical recovery design](bleng-recovery.md). Follow the source links above for the maintained implementation.
