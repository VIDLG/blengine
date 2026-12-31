# Tauri and React Native bindings for BLEngine

## Current adapter boundaries

Both adapters use the `Bleng` engine in `crates/bleng` and the Rust backends in `backends/apple`
and `backends/android`. The [desktop application](../../../apps/bleng-cli/README.md) uses `bleng-server` for daemon
sessions and leases, `bleng-wire` for its protocol, `bleng-client` for client transport and
one-shot flows, and `bleng-mcp` for scoped MCP tools. Neither framework adapter depends on those crates.

| Binding | How it reaches `Bleng` | Operation failures in JavaScript |
|---|---|---|
| [React Native](../../../integrations/react-native-bleng/API.md) | Generated `ubrn` JSI bindings call `bleng-ffi` on iOS and Android. `begin*` returns a native handle synchronously. | `BlengOperationError` |
| [Tauri](../../../integrations/tauri-plugin-bleng/API.md) | [`init(BackendChoice)`](../../../integrations/tauri-plugin-bleng/src/lib.rs) assembles `Bleng` directly on macOS, iOS and Android. The guest awaits `begin*` over IPC and wraps the returned ID. | `BlengError` |

On Android, both adapters initialize `BlengSeam`. Tauri compiles the Java sources in its
[Android subproject](../../../integrations/tauri-plugin-bleng/android/build.gradle.kts).
React Native and Flutter share the lean `dev.blengine:bleng` AAR containing the Java seam,
lifecycle support and `libbleng_ffi.so`. Generated Kotlin bindings and JNA stay in internal tests.

Both JS APIs pull events through `nextEvent` or `events()` and expose `isBlengError` and
`isBlengTimeout`. [`bleng-core`](../../../crates/bleng-core/src/contract/facts.rs) defines
`FailureDomain` and `OperationFailure`. The [engine](../../../crates/bleng/src/failure.rs) maps
errors to those records for both adapters and [Flutter](../../../integrations/flutter-bleng/API.md).

Starting with the release after `v0.3.0`, `tauri-bleng-<v>.tgz` bundles the generated types
for `@blengine/tauri-bleng`. `binding::shared-js-update` generates the guest's `core-types.ts`
from `crates/bleng-core/ts/index.ts`. This keeps `@blengine/bleng-core` internal to the wire
schema and dashboard, with no transitive guest dependency. The published `v0.3.0` assets stay
unchanged.

The host also needs [`tauri-plugin-bleng`](../../../integrations/tauri-plugin-bleng/README.md)
from the matching Git tag or checkout path. Enable `apple-backend` on macOS and iOS. Android
links its backend automatically. Grant the required Tauri ACL permissions to the webview.
Tauri uses no mobile UniFFI binary.

React Native uses its `ubrn` bindings. Both packages take their shared JS helpers from
[`tools/abi/shared-js.ts`](../../../tools/abi/shared-js.ts). See the
[operation lifecycle](../react-native/pending-operation-layer.md) and
[native package channels](native-package-channels.md) for details.

> **Historical comparison from November 2026**
>
> The sections from “Scope” through “One failure table, two transports” preserve the original
> design, crate names, API examples and test results. Use the linked API references above for current behavior.

## Scope

- **In scope:** the two adapters (`integrations/react-native-bleng`, `integrations/tauri-plugin-bleng`),
  their Rust bases, their JS surfaces, and the Tauri mobile shape.
- **Out of scope:** any second BLE implementation. Neither adapter owns BLE logic; both end at
  `crates/bleng-supervisor`.

## The shape

```mermaid
graph TD
    sup["bleng-supervisor: runtime, recovery, delivery, resource-zero (frozen)"]
    host["bleng-host: assemble one owner + typed operations"]
    ipc["bleng-protocol: serde + TypeScript schema (ts-rs)"]
    uniffi["bleng-ffi: Stable image (frozen)"]

    rn["react-native-bleng: ubrn JSI begin/wait/cancel + nextEvent"]
    plugin["tauri-plugin-bleng: commands + Channel + guest-js"]
    cli["Desktop application: daemon carriers, leases, CLI"]
    sess["bleng-server: local single-client session (application layer)"]

    sup --> uniffi --> rn
    sup --> host
    host --> plugin
    ipc --> plugin
    host --> sess --> cli
```

`bleng-host` is the Rust-native sibling of `bleng-ffi`: both compose the supervisor for a kind
of host (Rust front end vs foreign-language front end). Everything above them is a binding.

## Same, because it is not the framework's property

| Axis | Both adapters |
|---|---|
| Role | **Adapter**, not backend: no BLE logic, no second dispatch |
| Base | The same `bleng-supervisor` runtime and the same failure taxonomy |
| Submission | `begin*` → capability → `wait(ms)` / `cancel()`; acceptance is not completion |
| Failures | Data, not exceptions: same `domain` / `code` / `message` / platform details |
| Streams | Lane-named controls (`waitUntilStarted`/`cancelStart`, `waitUntilEnabled`) plus `nextEvent` |
| Owner | One owner per host; backend chosen by the host, never guessed by the adapter |
| Teardown | Explicit `close`/`shutdown` that reports resource-zero |

## Different, because the binding differs

| Axis | React Native (ubrn) | Tauri |
|---|---|---|
| Crossing | Rust ↔ **generated JSI host objects** through `bleng-ffi` | Rust is already in-process; JS ↔ Rust is Tauri IPC (JSON commands, `Channel`) |
| Handles | Native capability objects (UniFFI handles wrapped by JS) with methods | Serializable id + follow-up commands (`{operation}` → `wait`/`cancel`) |
| `begin*` | Synchronous, returns the submission | `invoke` is async; returns a promise (rule: **always `await begin*`**) |
| Streams | Native pull (`nextEvent(ms)`) | Push: each item is delivered to the callback the caller passed to `beginScan`/`subscribe` |
| Lifetime | JS-runtime scoped: a full reload invalidates the native engine | Owner lives in the app process: a webview reload does not recreate it |
| Platforms | iOS + Android | Desktop today; mobile is designed below |
| Audience | Public npm API for third-party apps | First-party adapter for our own hosts |

The first five are binding artifacts. The last two are real differences and must not be hidden.

## Decision: `bleng-server` is application layer

`bleng-server` contains two kinds of code with different owners:

| Content | Owner |
|---|---|
| Leases, grace, reattach, per-client bounded queues, UDS/stdio/HTTP carriers, the one-shot client | **The application** (a daemon that serves several out-of-process clients) |
| "One in-flight operation at a time", correlated to the command that submitted it | Every adapter needs it, but it is ~150 lines of handle table |

Requiring the plugin to depend on the session made the adapter pay for the application's policy and
inherit a wire protocol it does not use. The rule that follows:

- an adapter depends on `bleng-host` (assembly + typed operations) and, when it speaks JSON,
  `bleng-protocol` (the schema);
- `bleng-server` is consumed by the daemon; if another local host needs
  multi-client semantics, that is another application, still not an adapter dependency;
- the plugin implements only the small handle table, the same way the Nitro adapter's native side
  holds UniFFI objects.

This is also what makes the plugin portable: the daemon's carriers and lease policy are exactly the
parts a mobile app has no use for.

## Decision: where UniFFI belongs

UniFFI is the right tool for a **foreign-language** boundary and the wrong tool between two Rust
layers. In the plugin it would:

- sit between Rust and Rust (extra ticket/registry indirection, no new capability);
- expose a **frozen image designed for Swift/Kotlin** (`Foreign*` view objects, only what a foreign
  caller needs) as if it were the internal API;
- not help the webview at all: JS still crosses Tauri IPC, so the UniFFI hop would be pure cost.

Its legitimate places are:

1. React Native (today): `bleng-ffi` produces the Swift/Kotlin surface;
2. a Tauri **mobile** app's platform side (below), where Swift/Kotlin must hand a backend to Rust;
3. never between the Tauri plugin and the core on desktop.

A concrete guard already exists: `crates/bleng-host/build.rs` refuses the static UniFFI staging
package because linking it into a process that already owns `blehub` would duplicate every
`uniffi_*` symbol and create two ticket registries. Adding UniFFI to the plugin would reintroduce
that class of risk for nothing.

## Decision: one schema, generated

`crates/bleng-protocol` is the single source of the wire vocabulary:

- it is the serde projection of the contract (the contract types are UniFFI-only and frozen);
- `cargo test -p bleng-protocol -- --ignored` regenerates `crates/bleng-protocol/ts/` with `ts-rs`;
  the ordinary test run fails when the checked-in files are stale;
- consumers — the daemon, the dashboard, the Tauri guest-js — import the generated files; nobody
  hand-maintains a copy.

`u64` is exported as `number`, not `bigint`: the wire carries a JSON number and `JSON.stringify` on
a `bigint` throws at the call site.

React Native keeps its own TypeScript spec types; the two type sets are aligned by **convention**
(the vocabulary section below), not by a shared package. Extracting a shared package is revisited
only when a second real Tauri consumer exists or a Tauri mobile app genuinely wants one codebase
across both adapters.

## Decision: JS vocabulary alignment, not a shared package

The adapter-facing JS API uses the same verbs and the same failure shape as the ubrn capability layer:

```ts
await initialize();                       // idempotent on Tauri: returns the live state
const scan = accepted(await beginScan(options));
await scan.waitUntilStarted(5_000);
const advertisement = await scan.nextEvent(5_000);
const connect = accepted(await peripheral.beginConnect());
const connection = await connect.wait(5_000);
```

Rules and their reasons:

- **always `await begin*`** — RN returns a value, Tauri returns a promise; `await` is a no-op on a
  value, so one call site works on both;
- **lanes are callbacks in Tauri, pull in RN** — this is the one deliberate divergence. A Tauri
  `Channel` pushes, so `beginScan(onEvent)`/`subscribe(…, onEvent)` hand each item to a callback;
  buffering it into a pull API would add a queue nobody asked for and hide backpressure. Code that
  only `await`s `begin*`/`wait`/`cancel` stays portable; a stream consumer declares its idiom once,
  at the edge where it was chosen;
- **failures are data** with the same fields, so `isBlengFailure`-style branching is shared
  knowledge even without a shared type;
- the shared thing is a **documented convention**, not a checked-in interface: the two type sources
  differ, and a "compatible but not identical" contract would advertise portability it cannot keep.

## Tauri mobile

Tauri mobile apps also run the Rust core in-process; `run_mobile_plugin` exists to delegate to
platform code, not to replace Rust. That makes the plugin the same crate on desktop and mobile, with
one platform-specific prerequisite on Android, the app's `Context`.

| Platform | Backend | How the plugin gets it |
|---|---|---|
| macOS | `platforms/apple` (Rust CoreBluetooth), or the dev fake | The app resolves `BackendChoice::AppleRust` (`init(choice)`); the plugin assembles it through `bleng-host` |
| iOS | `platforms/apple` — the same crate, compiled for the iOS targets | The same name: the plugin creates the central in the app's own process |
| Android | `platforms/android` — Rust backend behind one Java seam | `init(BackendChoice::AndroidRust)`; setup registers the Kotlin class to initialize `BleHubSeam` with the app's `Context` before `bleng-host` constructs the backend |
| Windows/Linux | none yet | — |

The platform code owns only what the platform forces it to own: on Android, the runtime
permission result and the `BluetoothManager` context; on iOS nothing, because CoreBluetooth is
usable from the app's own Rust process. There is no ticket, no UniFFI handoff and no foreign
`BleBackend` object crossing into Rust — a host that has its own stack names it as a
`BackendChoice` variant in `bleng-host::provider`, which is the one place a backend is named and
constructed; the plugin receives only the choice.

Consequences for the plugin:

- `init(choice)` is the only entry. On Android setup registers the shipped Kotlin half first, then
  assembles the chosen backend and installs the owner before webview commands can run.
- No `bleng-server` on mobile (it was the daemon's carriers and lease policy).
- No platform session object crosses into Rust on either mobile target.
- Permissions/capabilities stay per platform; the JS surface does not change.

What does **not** change on mobile: the command surface, the pull cursors, the schema, the
`guest-js` package, and the handle model. That is the point of keeping the adapter above
`bleng-host`.

## Open items

1. ~~The plugin still has to be rewritten~~ — **done (2026-11-28)**: `integrations/tauri-plugin-bleng`
   now depends on `bleng-host` + `bleng-protocol` only (no `bleng-server`) and exposes typed
   commands from `commands.txt`. **Updated 2026-11-29**: the surface is the React Native operation
   model verb for verb — every operation has a `begin_*` submission, the generic `wait_operation` /
   `cancel_operation` pair, and three lane-bound `wait_*`; streams are pull cursors
   (`scan_next`, `subscription_next`, `companion_presence_next`, `bond_next`, `adapter_next`) and
   there are **no event topics** (`bleng://adapter` / `bleng://connection` were retired). 38
   commands, 22 mock-runtime tests, 71 dashboard unit tests, the same window scenes.
2. Tauri mobile has a real-device pass: Android assembled the Kotlin backend and passed
   `radio-gatt`, `radio-io`, `radio-write-commit`, `mobile-radio-notify`,
   `mobile-radio-descriptor` and a 12 s `mobile-radio-background` window. iOS has assembly and
   in-process fake-backend scenes on a simulator; physical-device iOS BLE is still open.
3. Windows/Linux need a backend before the question is interesting.
4. The RN side is intentionally untouched: the shared contract is a convention, and RN's behaviour
   tests stay authoritative for its own surface.

## Test coverage next to RN (2026-11-29)

Same shape, not yet the same depth:

| | RN consumer | Tauri consumer |
|---|---|---|
| App | `tests/consumers/react-native-bleng` | `tests/consumers/tauri-bleng` |
| Plans | 20 managed scenes, one vocabulary | 14 fake-backend plans + radio variants |
| UI driver | in-process XCTest / instrumentation | in-process webview executor (`--scene`), no WDA/Appium |
| Real RF | Android sequence 20/20; iOS sequence 20/20 (re-passed on the current image) | macOS: 8 radio scenes + 2 peer-decided write faults; Android: gatt / io / write-commit / notify / descriptor / 12 s background / peer-decided write-reject and write-commit |
| iOS | XCTest scenes on a physical phone | 14 fake-backend scenes on the simulator, plus the Apple bootstrap; **no physical RF** |
| Native contract | 4 native lanes + 6 artifact consumers | plugin's 15 mock-runtime tests; no published artifact to consume yet |
| Guards | Jest, workbench-id guard, API doc guard | 17 workbench tests, plan ↔ `data-testid` guard, `commands.txt` ↔ `guest-js` ↔ `API.md`/`API.zh.md` guard |

The gap to 1:1 is scene breadth, not architecture: `passive-disconnect`, the `ccc-*-reject`
descriptor refusals, `recovery`/`recovery-ten`, and iOS physical RF. None of those changes the
ABI or the package boundary.

The cross-lane decision record (shared contract, different schemas, shared guards) is
[`scene-plan-architecture.md`](../cross-cutting/scene-plan-architecture.md).

## One failure table, two transports

The two surfaces share more than a vocabulary now: the *projection* is one module.
`crates/bleng-supervisor/src/failure.rs` (FFI-free) owns `FailureDomain`, `OperationFailure` and one
row per error type; the UniFFI views convert it to `ForeignOperationFailure`, and `bleng-host`
implements `From<HostError>` over the same table. A product adapter therefore renders a failure
without classifying anything itself — the Tauri plugin only adds the codes a *window* can produce on
its own (an unknown operation id, a second scan, its own idle bound).

The two transports stay different, on purpose: React Native resolves with a `{ failure }` arm,
Tauri rejects, and the rejection payload is the failure object. Same fields, same `domain`, same
`code`; only the place it arrives differs.
