# React Native BLeng integration boundary

> 中文镜像：[`README.zh-CN.md`](README.zh-CN.md)。

Using the package: [`API.md`](API.md) starts with a five-step quick start, then explains the three
shapes and the failure contract.
[`examples/react-native-bleng-quickstart`](../../examples/react-native-bleng-quickstart/README.md)
is a runnable scan → connect → read → subscribe screen. This file describes ownership and build
boundaries instead.

`BlengProvider` / `getBlengCentral()` keep one central per JS runtime, so React Fast Refresh
keeps the same central and live capabilities. A full reload is a new JS runtime and requires
reconnect; mounting or unmounting the provider never starts or closes BLE. Explicit teardown is
`closeBlengCentral()`.

This directory is the production Apple + Android BLeng package line. It is intentionally separate from:

- `tests/consumers/android/bleng`, which is an artifact-only consumer and test oracle.

The formal RN line has its own [clean consumer host](../../tests/consumers/react-native-bleng/README.md)
and has no second source root. Formal native bridge contract tests live in that consumer's
Swift/Kotlin test targets, not in this library.

The maintained mobile modules consume only published production artifacts:

```text
Android: standard RN Android library module + dev.blengine:bleng:0.0.1
Apple:   staged combined apple-bleng UniFFI package (BlengFfi)
```

The Apple package line is staged explicitly with:

```text
pixi run just react-native stage-apple-bleng
```

It stages the combined `BlengFfi` podspec and XCFramework (which includes the Rust CoreBluetooth
backend assembled by `Central.nativeApple`) via `tools/react_native/stage_apple.py`. There is
no separate Swift backend or `BleHubApple` umbrella pod.

The formal iOS consumer has one maintained compile entry:

```text
pixi run just react-native formal-host-ios-build
```

It stages the combined Apple package and proves the checked-in ubrn bindings are fresh; Node and Pod
installation remain explicit prerequisites, not work hidden in the ordinary build. One [build
owner](../../tools/react_native/ios_consumer.py) then validates the installed formal Podspec and
builds the formal CocoaPods App/native-test workspace. The iOS native contract is the bridge itself:
`ios/NativeBlengBridge.mm` installs the generated JSI host objects into a real Hermes runtime and
forwards owner retention to the image. The former Swift/Nitro platform contract, its isolated
compile lane and the Swift/Nitro compile consumer have been retired.

The package ships **two iOS manifests**: `BlengReactNative.podspec` (React Native's current default,
CocoaPods) and `Package.swift` (React Native 0.88's opt-in SwiftPM autolinking, the same
hand-authored community-library shape Reanimated/Screens/SVG use). Both consume the same
`ios/NativeBlengBridge.mm` and generated `cpp/` wrappers. The SwiftPM manifest takes the image as a
`BlengFfiNative` binary target; in this checkout staging links it into `apple/` (git-ignored and
outside npm's `files`), and a published package replaces that target with `url:` + `checksum:`.

`formal-host-ios-build` validates the SwiftPM manifest parses and stops there: the maintained host
still builds through CocoaPods. A full SPM host build is a separate lane until React Native makes
SwiftPM the default (0.89 target).

`formal-host-ios-build` accepts one positional Just argument: omitted or `false` verifies the local
Pods-preparation receipt; `true` explicitly passes Python `--refresh-pods`. Missing or stale
preparation fails closed without adoption or fallback. Explicit refresh invalidates before install
and seals only after successful installation. Source/native byte edits are accepted, while metadata,
schema, dependency-membership or environment drift requires refresh. The host Podfile rejects a
requested prebuilt React Native source fallback.

Missing package dependencies cannot be hidden by the host's explicit Pod dependencies. The build is
unsigned generic iOS Simulator `build-for-testing`: it neither executes native/UI tests nor
installs/launches an App, signs, controls Settings or claims RF/recovery evidence. This formal
source/local-package host is not a clean npm-tarball/artifact-only gate; the native staged-package
consumers retain their independent packaging/provenance responsibilities. The former standalone
Swift/Nitro compile consumer and its duplicate npm/Pod setup have been retired. See the [iOS Pods
preparation boundary](../../tools/react_native/README.md#formal-ios-pods-preparation-boundary) and
[current candidate report](../../docs/testing/reports/2026-11/2026-11-11-ios-pod-preparation-boundary.md).

On Apple, `backends/apple` (crate `bleng-backend-apple`, compiled into `libbleng_ffi.a`) is the only
backend source of truth. Android consumes the published `dev.blengine:bleng` AAR (which includes
`bleng-backend-android` and `BlengSeam`) rather than copying backend sources.

Both platforms expose the same object model through the ubrn (uniffi-bindgen-react-native) JSI
bridge: `NativeBlengBridge` (Kotlin on Android, ObjC++ on iOS) installs the generated host objects,
and the image assembles the Rust `Central` in-process. The Android package is a single root
library module so RN CLI can autolink it directly; it does not require a nested `:library` project.
The C++ is the generated ubrn glue plus one platform install file (`cpp/bleng_bridge.cpp` on
Android, `ios/NativeBlengBridge.mm` on iOS). No hand-written C++ BLeng or UniFFI business interface
is maintained. `createBlengCentral()` exposes typed initialization/close, the approved scan
operation projection, the connect/disconnect operation projection, the GATT
discovery/read/write/RSSI projection, the notification subscription stream and the adapter-state
observation lane (`beginAdapterObservation()`). It does not expose raw UniFFI handles, operation
IDs, or raw BLE commands/events. Owner retirement remains an internal `Central` action, not a JS method.
Notifications are not implemented by importing artifact
consumer code or adding `dev.bleng` dependencies to the legacy integration. Remaining RF/reload
migration must retain meaningful host/HIL evidence before the internal probe and legacy host can be
deleted.

## Owner lifetime

On both platforms, `createBlengCentral()` installs the generated JSI modules into the current engine
on the first `initialize()`, constructs the Rust owner through `Central.nativeApple` /
`Central.nativeAndroid`, and then hands the image the owner's UniFFI handle (`hold`). A missing
install or an invalid pointer fails closed instead of continuing.

The process-wide retention registry tracks each retained `Central` by monotonic `owner_id`. RN's engine teardown (`invalidate()` on
Android, the ObjC++ module destructor on iOS) calls `retire`, which drains the owner under the
image's bounded 10 s budget. A token from an older engine is refused, so a late teardown cannot close
the newer engine's owner. Synchronous callback return is not async cleanup completion or
resource-zero; native consumers may observe the retained result, including cleanup failure. No
lifecycle controls, IDs or raw handles are exported to JS by this mechanism.

The iOS half is the same split, with one fewer seam: `ios/NativeBlengBridge.mm` installs the two
generated host objects into the runtime and forwards `hold`/`retire` to the image's C surface
(`bleng_central_retain` / `bleng_central_retire`). There is no Objective-C owner class and no
Swift bridge; the ObjC++ module's destructor is the engine-teardown signal.

The formal native bundle proves the install path in a real Hermes runtime on the simulator, and the
`Central.nativeApple` owner starts and shuts down there (radio behaviour is a device-scene fact,
not a simulator one). Invalidation cancels pending startup admission; there is no process-global
current-engine registry.

## Platform lifetime (ubrn)

Android's Nitro hybrids, their mapping files, the spec-less lifecycle TurboModule and the Kotlin
engine-lifetime registry were removed. The Android native surface is now one codegen module,
`NativeBlengBridgeModule` (from `specs/NativeBlengBridge.ts`), registered by a minimal
`BlengReactNativePackage`. It loads `libbleng_ffi.so`, hands the Java seam the application
context, installs the generated JSI host objects, and forwards the JS-owned `Central` handle to
the image. `BlengReactNativePackage` registers nothing else on Android.

The Android glue is split by what each layer can actually do:

- **Kotlin** registers the module, parses the pointer and forwards `hold`/`retire` — no lifetime
  state of its own.
- **C++** (`android/src/main/cpp/bleng_bridge.cpp`) only installs the two generated JSI host
  objects. A JSI runtime and ubrn's `registerModule` are C++ APIs, and the `CallInvokerHolder` the
  modules need is an fbjni hybrid object no Java or Rust caller can unwrap.
- **The image** (`crates/bleng-ffi/src/retention/android.rs`, exported through the
  `dev.blengine.bleng.rust.CentralLifetime` seam class) owns the retained owners: it tracks each
  live `Central` by monotonic `owner_id` in a multi-slot retention registry and drives
  `Central::shutdown` under a 10 s budget. Tokens make a late teardown of an old engine refuse to
  close a newer engine's owner.

`AndroidRustCentralOwner` is now test-only: it moved to
`tests/consumers/react-native-bleng/android/app/src/androidTest/`, so the package no longer ships
a Kotlin-level owner nobody in production uses. Its `initializePlatform(context)` performs the
two process-level steps (image load plus `BlengSeam.initialize`) once, and the companion
inventory/presence/association instrumented tests use it directly.

The old Android lifetime registry, its host wiring and the real-device engine-reload gate exercised
that removed layer, so they were deleted with it. The `AndroidRustCentralOwner` tests cover the
surviving backend; the retention state machine has host unit tests in the image, and the
install/hold/retire path is covered by the formal host build, the managed scan and the engine-reload
gate on a real device.

## Connection projection

One failure DTO serves every operation view. `BlengFailureInfo` (`domain`, `code`, `message`,
optional platform details) is produced by Rust in `crates/bleng/src/failure.rs` (wrapped for UniFFI
in `crates/bleng-ffi/src/failure.rs`) and projected mechanically by both platforms through ubrn; scan and connection results never
classify one runtime error differently. `code` is stable, `message` is display-only.

Connecting starts from the capability an advertisement produced: `BlengPeripheral.beginConnect()`
returns a bounded submission, and only a successful `wait()` yields `BlengConnection`. Both
`BlengPeripheral` and `BlengConnection` are Rust-created objects that carry the exact owner context
that produced them; no `ConnectionId`, address, handle or owner identity crosses into JS, and a
capability from a retired owner fails closed instead of addressing a replacement engine.
`BlengConnection.beginDisconnect()` is the only teardown control, and its wait consumes one result.
Cancellation is an independent receipt and never rolls back native state; a failed disconnect leaves
native state unknown, so the UI keeps the capability instead of claiming a closed link.

Declared timeout values are validated by Rust before any submission allocates a command; a projected
`input/invalid_timeout` failure means no command was sent. Submission, waiting, deadlines and
cancellation stay inside BLeng — both platform bridges only forward the Rust DTOs.

Verified: Rust `ffi_scan` integration tests cover success, single-consumer semantics and the
retired-owner refusal of both capabilities; 5 Jest Workbench tests cover the JS path; the formal
App and `androidTest` APKs compile. Not verified: a real-device connect/disconnect against a
peripheral (needs an nRF52840 lease), so this is not RF evidence.

## GATT discovery, characteristic I/O and RSSI

`BlengConnection.beginDiscoverGatt()` returns a bounded submission whose `wait()` produces a
`BlengGattSession`. That session, and everything below it, is a Rust-created capability tree:
`services()` → `BlengGattService` (`uuid()`, `kind()`, `characteristics()`) →
`BlengGattCharacteristic` (`uuid()`, `properties()`, `descriptors()`, `beginRead()`, `beginWrite()`).
No `ConnectionId`, `GattSessionId`, `GattCharacteristicId` or `GattDescriptorId` crosses into JS, so
there is no numeric address to guess at and no second way to reach an attribute.

Design decisions worth keeping:

- **Identity is the capability.** A session's identity is the exact owner + connection + GATT
  session Rust allocated. A later discovery yields a *new* session; capabilities from the previous
  topology are not re-pointed. Submission stays bounded and accepted, and Rust rejects the stale
topology at admission (`bleng.not_ready.gatt_not_ready`) with nothing dispatched — verified by a
  test that rediscovers and then addresses the retired topology.
- **Descriptors are addressable capabilities.** `BlengGattDescriptor` exposes `uuid()`,
  `beginRead()`, and `beginWrite(value)`, scoped to the exact discovered characteristic and GATT
  session. Descriptor writes always expect an ATT response.
- **Two-state service kind.** Both platform contracts answer primary/secondary for every
  discovered service (CoreBluetooth's `isPrimary`, Android's
  `SERVICE_TYPE_PRIMARY`/`SERVICE_TYPE_SECONDARY`), so `primary: bool` projects as
  `'primary' | 'secondary'` with no third `unknown` state to branch on.
- **Absence is distinct from a value.** `BlengReadResult` carries the bytes, so a zero-length read
  is a success; `BlengRssiResult` carries the reading, so `0` and negative dBm are real values.
  Both are tested.
- **Writes are receipts.** A successful write wait means BLeng observed completion, not that the
  peer stored the value; the Workbench says exactly that. Write length validation stays in Rust
  (`MAX_WRITE_VALUE_BYTES`) instead of being mirrored in the bridge.
- **Bounded retention in the App.** The Workbench keeps at most 8 characteristic capabilities and
  reports how many it cannot address, because a capability keeps native state alive.

Verified: 5 Rust `ffi_scan` GATT tests (snapshot projection, single-consumer read/write, replaced
  topology, zero/negative RSSI, retired-supervisor detachment), 6 Jest Workbench GATT tests,
  `snapshot-check`, and both formal App/test graphs compiling.
Not verified: any of it on a real peripheral, or on a real iPhone. No characteristic has been read
from or written to an actual device, so this is not RF or "works with real hardware" evidence.

## Notification subscriptions

A subscription is a **stream**, so it is the one capability that is not a request/response receipt:

```text
BlengGattCharacteristic.beginSubscription(mode)
  → BlengSubscription.waitUntilEnabled(timeoutMs)  → { mode? }
  → BlengSubscription.nextEvent(timeoutMs)         → { value } | { ended } | failure
  → BlengSubscription.beginDisable() → operation.wait(timeoutMs)
```

Design decisions worth keeping:

- **The enable receipt carries the actual mode.** `EnableNotificationsOperation::wait` now returns
  `NotificationSubscription { subscription, actual_mode: Option<NotificationMode> }` instead of
  dropping the mode into the canonical event stream. A caller must not have to observe a second
  channel to learn what its own operation did, and correlating the mode from events would have made
  "the subscription is active but the mode is unknown" a real, silent state. `None` means the
  platform did not report a mode; it is projected as absent, never guessed from the request.
- **One owner, one reader, two lanes.** `SessionObservationProjection` fans the owner's existing
  canonical event stream out to the scan lane and the notification-subscription lane. No second
  reader or runtime exists, and `ObservationProjectionLease` closes both lanes atomically on
  retirement. The FFI ingest object is therefore named `SessionEventProjection`, not a scan-only
  name.
- **The lane exists before the enable is submitted.** `begin_enable_notifications` registers a
  bounded lane under the same lock that then performs the BLeng submission, and the lane binds on
  the `NotificationStateChanged` that carries *its own* enable command id. A value therefore cannot
  slip between the state change and a later registration, and a stale subscription from an earlier
  enable is never mistaken for this one.
- **Overflow fails the stream closed.** A slow consumer cannot silently lose a value: at 64 values
  or 16 KiB the unread backlog is discarded and the stream **ends with `reason: 'overflowed'`** —
  a terminal of this lane, not an operation failure, because the native subscription and every
  other operation keep running (the scan lane ends the same way). `nextEvent` is
  single-pending-pull, and its deadline is the caller's — a timeout is not a stopped subscription.
- **Terminals are explicit, and retained.** `disabled` (the subscription ended), `connectionClosed`
  (the link went away) and `ownerClosed` (this engine retired) are distinct, and retirement is never
  reported as a synthesized native disable. The end of a stream is a *retained fact*: reading
  `nextEvent` again returns the same terminal, because a consumer polling on its own schedule must
  still be able to learn why the stream ended. Exactly-once delivery belongs to the operation
  receipt (`wait`/`waitUntilEnabled`), which is single-consumer. Retirement is the only event that
  replaces a retained terminal. The scan lane obeys the same rule.
- **Disable is addressed through the capability.** The subscription identity never reaches the
  caller: `beginDisable()` uses the identity learned from this subscription's own enable, so a stale
  capability cannot disable someone else's subscription, and calling it before the subscription is
  observed fails with `notification.subscription_unknown` instead of guessing.

Verified: 6 Rust `ffi_scan` notification tests (ordered values including an empty value, actual-mode
receipt and absence, disable terminal, unknown-subscription refusal, overflow fail-closed,
retired-owner terminal, foreign-subscription filtering), 8 Jest Workbench tests, both formal native
graphs compiling, and the macOS artifact consumer re-running the typed-operation chain against the
regenerated package image. Not verified: a real notification from a real peripheral or iPhone, and
the gated RF notification scenarios. See
[notification subscription report](../../docs/testing/reports/2026-11/2026-11-12-rn-notification-subscription.md).

## Internal scan event handoff

The existing native reader also accepts Rust's per-owner `SessionEventProjection`. It synchronously
forwards only scan start/advertisement/stop envelopes to an optional native `scanEventSink`, with
the complete source context fixed by Rust. It does not create a second event reader, buffer or
runtime. The existing raw diagnostic sink and Apple recovery inbox remain separate paths; they
are not added to the formal JS exports.

Rust revokes the endpoint before explicit retirement and on ownership drop. This prevents future
projection, not delivery of envelopes already returned; independently queued consumers must still
compare the full source context. It is not native stop/resource-zero evidence. Apple recovery
advertisement capture is now demand-scoped: subscribe before the recovery scan, select its exact
scan ID, and release on selection/failure/cancellation. Ordinary advertisements have no idle
recovery buffer. Active-capture overflow still fails the owner closed, and terminal/radio history
remains bounded separately; sustained scanning is not established by this change. See [scan projection responsibilities](../../docs/architecture/bleng-recovery.md#scan-event-projection固定来源而非第二个-reader).

The formal JS scan API uses this same reader/projection through Rust's bounded `ScanDelivery`;
it never exports the raw native envelopes or adds a second reader. The native diagnostic sink
remains separate from the product surface.

## Typed initialization result (unfrozen candidate)

```ts
import { createBlengCentral, requireOutcome } from '@blengine/react-native-bleng'

const central = createBlengCentral() // Does not initialize BLE.
const { snapshot } = requireOutcome(await central.initialize())
// snapshot.state, scanAuthorization, connectionAuthorization, name?
const closed = await central.close()
// closed.ownerClosed and closed.failure are independent facts.
```

`initialize(): Promise<BlengInitializeResult>` returns `{ snapshot }` or `{ failure }` — a native
refusal is data, exactly as `close()` reports a cleanup failure. `requireOutcome` is the throwing
view of that same union (built on the one `BlengOperationError`), not a second result type. The
`snapshot` projects the exact `ForeignOwnerStart.adapterSnapshot` returned by Rust initialization.
ubrn only maps the four adapter states, five authorization states and optional name; it does not
infer readiness or reconstruct identity from callbacks.
The scan and connection authorizations are independent. Missing names remain absent and empty
names remain empty. Initialization may succeed with `poweredOff`, `unavailable`, `unknown`,
`denied` or `notDetermined`; success means the session was initialized, not that BLE is usable.

Owner assembly is bounded by the library (currently 30 s). A bound hit is a `{ failure }` with
`code: 'bleng.timeout'`; native work may still be running, so `close()` is the only meaningful next
step. `close()` waits for native cleanup without an upper bound.

`close(): Promise<BlengCloseResult>` reports logical `ownerClosed` separately from an optional
identity-free `{ code, message }` failure projected by Rust. Nonterminal busy retains the owner;
terminal cleanup failure closes it without claiming resource-zero. Repeated close preserves the
first terminal result, including failure, until an explicit new start constructs a new owner.
Unexpected bridge exceptions remain Promise rejections; they do not prove owner closure. A native
start failure is not a rejection — it is the `{ failure }` arm of `initialize()`.

This is a **point-in-time initialization snapshot**. Later radio/permission changes are only
observable through `beginAdapterObservation()` (see [`API.md`](API.md)), never inferred from this DTO. No generation,
command identity or recovery signal is part of this DTO. This replaces the earlier private
`Promise<void>` return; it is not a compatibility shim or an ABI/public-contract freeze.

The formal consumer owns mapping contract tests and UI tests. `pixi run just react-native
formal-host-test` runs its Jest discovery; native mapping assertions require their separate
native runtime gates. Component tests mock this formal package boundary, never the legacy probe.
Factory tests exercise the actual package-source factory with isolated `react-native` dependencies.

## Typed scan projection (unfrozen candidate)

```ts
const submitted = central.beginScan({ serviceUuids: [], allowDuplicates: false })
if ('scan' in submitted) {
  const scan = submitted.scan
  const started = await scan.waitUntilStarted(5000)
  // Check started.failure; accepted submission alone is not scan startup.
  const observed = await scan.nextEvent(5000) // Explicit single pending pull, not a callback loop.
  const stopping = scan.beginStop()
  if ('operation' in stopping) {
    const stopped = await stopping.operation.wait(5000)
    // Check stopped.failure; timeout never implies native stop or automatic retry.
  }
}
```

Start/stop result waits are single-consumer; cancellation remains independent through
`cancelStart()` / `stop.cancel()`. Only a pre-consumption input failure permits another wait of
that original result. A consumed timeout/failure is not a promise of a later successful re-wait.
Advertisements carry an opaque owner-bound peripheral, optional native facts and owned
`ArrayBuffer` bytes; no raw identities enter JS. Rust owns 64-advertisement/256-KiB bounded
observation delivery, exact context binding, timeout/error projection and retirement. Native
`dispose()` ends observation only, not BLE scanning. Overflow fails explicitly, without implicit
stop, retry or owner close. See the [scan contract](../../docs/research/react-native/react-native-bleng-scan-contract.md)
and [candidate evidence](../../docs/testing/reports/2026-11/2026-11-04-formal-rn-scan.md).

## Awaiting one operation

`begin*` stays the submission model. `pendingOperation()` is a derived convenience layer over it for
callers that want `await` without losing the receipt or the cancel control:

```ts
import { pendingOperation, BlengOperationError } from '@blengine/react-native-bleng'

const pending = pendingOperation(characteristic.beginRead(), 5_000) // refuses a refused submission here
try {
  const { value } = await pending.result // the success arm only; failures are thrown
  // ...
} catch (error) {
  if (error instanceof BlengOperationError && error.code === 'bleng.cancelled') {
    // `code` is the only field safe for control flow; `message` is display only.
  }
}
// Cancellation is always explicit: dropping `result` never cancels.
const receipt = await pending.cancel() // receipt.outcome says whether a controller accepted it
```

Three rules make this derived rather than a second operation model: it settles only through the
operation's own bounded `wait`, cancellation only ever happens through an explicit `cancel()` whose
receipt is returned unchanged, and native failures are never re-worded. `beginScan()` and
`beginSubscription()` keep their lane-named controls, so they use the explicit form
`pendingOperation({ operation: { wait: (ms: number) => scan.waitUntilStarted(ms), cancel: () => scan.cancelStart() } }, 5_000)`
rather than a uniform rename that would hide which lane a caller is on. See
[`pending-operation-layer.md`](../../docs/research/react-native/pending-operation-layer.md).

The published BLeng AAR (`dev.blengine:bleng`) already contains the unified `bleng_core + bleng_ffi`
UniFFI Kotlin/native image along with `bleng-backend-android`, preserving the single-image package invariant.
