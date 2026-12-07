# Consumer ownership and migration

Consumers validate downstream package boundaries. They do not define a second BLE API or own
production recovery policy. All maintained native consumers use the corresponding published or
staged production image (or, for the BleHub-only ABI gate, the explicitly marked fixture); an RN
source-checkout host does not replace an artifact-only consumer.

## Current maintained lanes

> **2026-12-06 Cross-Platform Scope Trim:** Standalone native Swift/Kotlin SDK artifact consumers
> (`android/bleng/`, `apple/bleng/{ios,macos}`) and `tools/apple/consumer_bleng_ios.py` were
> retired when Step 1 focused strictly on cross-platform packages (React Native + Tauri). The
> prebuilt native binaries (`BlengFfiNative.xcframework` — iOS-only 2-slice — and
> `dev.blengine:bleng` AAR) remain verified via `just ffi::apple-bleng-package` /
> `just ffi::android-bleng-build` (symbol/ELF audits) and consumed directly by `react-native-bleng/`.

| Location | Boundary under test | UI role |
|---|---|---|
| [`react-native-bleng/`](react-native-bleng/README.md) | Formal JS API and its ubrn/native bridge (iOS + Android) | **Only RN App** |
| [`flutter-bleng/`](flutter-bleng/README.md) | Formal Dart/Flutter FFI plugin (`integrations/flutter-bleng`) on Android, iOS, and macOS | **Only Flutter workbench App**; the usage demo is `examples/flutter-bleng-quickstart` |
| [`tauri-bleng/`](tauri-bleng/README.md) | Tauri adapter (`integrations/tauri-plugin-bleng`) driven by the workbench app on macOS, iOS and Android | **Only Tauri workbench App**; the usage demo is `examples/tauri-quickstart` |
| [`desktop/`](desktop/README.md) | The daemon lane's browser carrier: real Chrome against a real `bleng-desktop serve` | **Only desktop browser suite**; the CLI sample is `examples/desktop/cli` |
| [`packaged/`](packaged/README.md) | The packed JavaScript package line: installs the tarballs from `dist/`, then compiles **and runs** a downstream program against them | No UI; artifact-only |

The `packaged` lane is the JavaScript counterpart of "consumers resolve artifacts, not backend
sources". It exists *beside* `react-native-bleng/`, not instead of it: that App is a source-checkout
host (an edit is testable immediately), while `packaged/` answers "did the packed artifact keep
working?" and deliberately repacks first (`just package::smoke`). One directory cannot be both
without either slowing the inner loop or letting the artifact proof go stale.

## Target source layout

```text
consumers/
├── react-native-bleng/          # one formal RN App, native bridge tests and 2×2 in-process RF scenes
│   ├── src/
│   ├── android/
│   └── ios/
├── tauri-bleng/                # Tauri workbench App: Rust + React/Astryx surface, mobile shells
│   ├── src/
│   └── android/
├── desktop/                    # desktop lane consumer: Playwright + real Chrome against `bleng-desktop serve`
│   ├── e2e/
│   └── playwright.config.ts
└── packaged/                   # artifact-only consumer: typechecks and runs the tarballs in `dist/`
    └── src/
```

The three UI consumers own one product surface each: the RN App, the Tauri workbench and the
desktop browser suite. The desktop suite lives here rather than in `frontends/dashboard` because
it spawns the `bleng-desktop` binary, and the UI package may not depend on `examples/` or on a
consumer.

The Tauri lane is the one consumer that does **not** resolve a published package: no
`tauri-plugin-bleng` artifact exists yet, so the workbench app itself is the system under test,
driven over its real command surface. It must switch to the artifact once one is published; the
demo in `examples/tauri-quickstart` then stays a demo and never becomes a second build of the plugin.
The workbench is self-contained (its own crate, shell and mobile bootstrap) and consumes
packages only: `crates/`, `integrations/` and the shared `frontends/dashboard` UI. It never
depends on `examples/`, and the demo never depends on it. Scene plans are **not** a consumer
asset any more: they are lane-neutral data in [`tests/scenes/`](../scenes/README.md), read by the
Tauri executor, the mobile in-process lanes and the desktop consumer's Playwright runner alike.

The `react-native-internal` package and host were deleted on 2026-11-22 once their last C-class
scene moved to the formal App lane; `pixi run just react-native formal-host-check` asserts that no
internal RN dependency survives in the formal autolinking graph.

The separate `apple/bleng-rn-ios` source consumer has been retired. Its useful validation is now
owned by the formal App/native-test build (`react-native-bleng/ios/BleHubBlengHostNativeTests`),
which compiles the ubrn bridge and the image into a real Hermes runtime. The canonical entry is
`pixi run just react-native formal-host-ios-build [false|true]`: omitted or `false` verifies the
local Pods-preparation receipt; `true` is the explicit refresh and passes Python `--refresh-pods`.
Missing/stale preparation fails closed without adoption or fallback, and dependency installation
remains explicit. Podspec dependency validation remains ahead of these builds; the host must not
mask a missing formal package dependency or use a requested prebuilt React Native source fallback.
That build is a source/local-package compile gate, not a clean npm-tarball packaging proof — the
latter is [`packaged/`](packaged/README.md) (`just package::smoke`), which installs the packed
tarballs from `dist/` and typechecks a downstream program with no alias back into the checkout. The narrow
CocoaPods snapshot captures local resource drift but is not universal dependency analysis or
complete initial resource-integration proof; see [`tools/react_native/README.md`](../../tools/react_native/README.md)
and [candidate report](../../docs/testing/reports/2026-11/2026-11-11-ios-pod-preparation-boundary.md).

Historical migration of retired native consumer roots:

| Previous root | Current status |
|---|---|
| `android/` (old Gradle root), `android-bleng/`, `android/bleng/` | Retired on 2026-12-06 — RN ships prebuilt `dev.blengine:bleng` AAR (`crates/bleng-ffi/android`); Step 1 ships no standalone Kotlin SDK |
| `android/blehub/` (Kotlin backend consumer, retired 2026-11-30) | Retired — the backend is Rust `backends/android` |
| `apple/ios/`, `apple/macos/`, `apple/blehub/*`, `apple/bleng/*` | Retired on 2026-12-06 — RN ships prebuilt `BlengFfiNative` XCFramework (`crates/bleng-ffi/apple`); Step 1 ships no standalone Swift SDK |
| `apple/bleng-rn-ios/` | Replaced by the formal RN App/native-test compile gate (`react-native-bleng/`); the Swift/Nitro contract lane is retired |

Active tools, Just recipes and staged artifact references use the maintained cross-platform
consumer roots (`react-native-bleng/`, `tauri-bleng/`, `desktop/`, `packaged/`). Historical reports
retain their original commands and paths; never reinterpret old candidate results as current passes.

## Formal RN consumer: separate responsibilities, one App

- **Component/software tests**: `react-native-bleng/src/**/*.test.[jt]s?(x)` tests page/state behavior at the mocked formal package boundary. `formal-host-check` uses installed dependencies for typecheck/autolinking; only explicit `formal-host-install` runs `npm ci`. Component Jest must not discover device E2E bootstraps.
- **Host/controller tests**: `tools/tests/` (mirrored by domain: `react_native/`, `rf/`, `platform/{android,ios}/`, `scenes/`, `packaging/`) mocks actual SDK/install/transport boundaries and verifies ownership, deadlines and cleanup. Reusable synthetic samples belong to `tools/tests/support/`, not another `TestCase` module. Peripheral emulators remain under Peripheral-owned support; live providers never import these fixtures.
- **Native bridge contracts**, under `android/app/src/androidTest` and
  `ios/BleHubBlengHostNativeTests`: directly verify the `ubrn` JSI bridge seam, lifecycle reuse, and
  native cleanup observations. They do not prove UI behavior. Android's owner is Rust
  (`Central.nativeAndroid`), so the Kotlin side is a thin mechanical seam.
  Single-reader observation semantics are tested in Rust (`crates/bleng`, `crates/bleng-ffi`) and
  in the formal Apple native target: only a `nextEvent` observation timeout continues reading; EOF,
  cancellation, other read failures and delivery failures remain terminal. These deterministic tests
  do not prove real-time idle longevity or Hermes reload; see the
  [observation-timeout candidate](../../docs/testing/reports/2026-11/2026-11-10-bleng-event-reader-observation-timeout.md).
  Apple retirement requires an explicit zero `peerCacheEntries` count alongside its other native
  resources; missing is not zero. Native teardown observes the cached `closeResult()` receipt after
  a one-shot `close()` rather than invoking raw shutdown twice. The
  [retirement-contract regression](../../docs/testing/reports/2026-11/2026-11-10-apple-retirement-contract.md)
  covers missing/nonzero peer counts and repeated close observations without changing Rust semantics.
- **Shared UI E2E**: the formal App's rendered surface is driven in-process on both platforms via
  the unified file-IPC scene harness (`tools/rf/inproc_driver.py` + `frontends/scene-contract/` +
  `react-native-bleng/src/sceneRunner.ts`, bridged by `SceneBridgeModule.kt` on Android and the
  App's `Documents/` container on iOS), over the pinned machine surface. Device preparation,
  ownership, installation, signing and failure cleanup remain host responsibilities. No
  UI-automation server, XCTest UI driver, or Android instrumentation scene runner is part of either
  lane anymore.

### The unified in-process scene runner (iOS & Android)

A scene is a **host-owned declarative plan**, not a procedure inside an automation server or UI test
target. The host writes the scene plan JSON into the App's file-IPC directory and
`tools/rf/inproc_driver.py` (`tools/rf/{ios,android}_runner.py`) exchanges plan, handoff, and
receipt files directly with `react-native-bleng/src/sceneRunner.ts` (using `SceneBridgeModule.kt`
on Android and `devicectl device copy` into the App's `Documents/` container on iOS). There is no
WebDriverAgent, no Appium server, no XCTest UI-driver `.xctestrun`, no instrumentation test APK for
scenes, and no element-id round trip.

Steps are `wait`, `waitAny`, `still`, `tap`, `tapWhen`, `tapUntil`, `read`, `setText`, `handoff`,
`activate` and `background`. A condition is a conjunction on one element: `exists`, `label`,
`labelContains`, `enabled`, and `status` — the last one matches `key=value` pairs of the
`run-status` projection below, so a poll is one element read whose facts cannot disagree. `tapUntil`
is the bounded pull loop the App requires for scan/notification events; it may also declare
`advance` (below) so a step cannot settle on a value an earlier command left behind.

Two steps exist because two scenario shapes cannot be expressed by `wait`:

- **`waitAny`** is a bounded disjunction over 2..8 conditions; it reports which one held
  (`observed["waitAny"]` = its index). One question can have two legitimate answers — a refused CCC
  disable can keep delivering or stop locally — and which answers are acceptable is the host's
  decision, not the driver's.
- **`still`** is a temporal assertion: the condition must keep holding for `for` seconds, sampled
  every poll interval. "Nothing may change" is not a wait — a wait for a state that is already true
  returns instantly — so a quiet window needs its own step (`recovery` cycle 0 passive-disconnect,
  `connect-failure`, and `cancel-connect`).

A scene is a list of phases, because the firmware decides where the host must act: `scan` and `io`
are one run of the App; `notification`/`indication` are `subscribe` → host emits → `collect`;
`inventory-adopt` runs `open` (connected inventory + key/platform adopt + disconnect) → `reconnect`
(no-scan reconnect via adopted handle); `cancel-connect` cancels an in-flight standing connect and
proves no ghost initiator links after advertising resumes; `cancellation` is `open` → host arms a
held read → `hold` → host confirms the hold → `queue` (submit and cancel behind it) → host releases
→ `settle`; `write-reject` and the `ccc-*-reject` pair park one write or CCC write and refuse it;
and `recovery`/`recovery-ten` repeat one peer-ended cycle N times on the same owner (cycle 0 verifies
the full passive-disconnect quiet window and control withdrawal, and their phase list is derived
from `scene.cycles`, not written out by hand). A later phase only re-enters the App
(`activate` + `state=started`); it never restarts the session, re-scans or re-links. A repeated
cycle's first step after the link ends *does* scan again — a scan is a run in the App, so its read
lane and view start fresh. Scenes live in
`tools.rf.driver.PHASES`; the runner routes a scene to this driver by name. A scene that acts on
GATT declares its target from the fixture profile (`subscription_target`, `io_target`,
`read_write_target`), never from a position in the topology, and `GATT_TARGET_KEYS` states exactly
which fields each scene needs.

A read the host distinguishes from an earlier one must be told apart by a **settled count**, not by
the phase or the rendered text: the App keeps showing the previous read's value and keeps
`gattRead=done` between reads. `gattReadTotal` and `descriptorReadTotal` are those counts, published
*after* the outcome, so observing one advance also means the new rendering is on screen.

A `tapUntil` whose expected value can equal the value already on screen declares
`"advance": "<count field>"`. The step then records the field's current value when it starts and is
only satisfied once that counter is strictly greater **and** the `until` condition holds — so the tap
actually happens instead of being skipped by a condition that was already true. After each tap with
`advance`, the driver waits for that counter to move before deciding whether to tap again: polling a
pending operation is not a retry, and re-tapping it would record the same command twice and overflow
the App's bounded action window. `descriptor-io` needs this for its final "unchanged" read: the value
it expects (`0000`) is the value the cleared read already left on screen, and only the count proves a
fresh read reached the peer.

A scene whose record must be the **whole session** refuses a window that dropped any action: the
`omitted=<n>` header of `action-ledger` must be `0`. A derivation may compare a suffix only if it says
why (the `recovery` scene does, because it spans one App window per cycle).

A read the host needs later must have a **unique `as` name in its plan**: the receipt is one flat
name→text map and a repeated name silently overwrites the earlier read (`io` reused `initial` and
the host then decoded a characteristic rendering as a `run-status` frame).

Three rules make this a contract rather than a convenience:

- **The plan cannot scroll.** There is no `swipe`/`scrollTo`/coordinate step and a unit test fails if
  one is added. Android omits off-viewport `ScrollView` children from its tree, so a gesture-based
  scene would be platform-specific and only as accurate as input injection. A fact a scene needs
  belongs in the pinned region above, not behind a swipe.
- **The contract is atomic file IPC on both platforms.** The host pushes the plan JSON into the
  App's container (via `adb` into external files for `SceneBridgeModule.kt` on Android, or via
  `devicectl device copy` into `Documents/` on iOS), coordinates peer actions through
  `handoff-request-<action>` / `handoff-ack-<action>` files (contract in
  `tests/scenes/spec/handoffs.json`), and collects `bleng-scene-receipt.json` once the App finishes
  (contract in `tests/scenes/spec/receipts.json`). The host clears stale IPC files before each run.
- **The bundle names its driver.** The inner result states `driver.kind`; an in-process run
  publishes `driver/record.json` (plan, exit status, receipt hashes) and claims no automation
  server, helper APK, XCTest runner or WebDriver because it owns none. A failed scene still
  publishes its receipt, result and text diagnostics.

### The `run-status` projection (contract between the App and a UI scene)

A UI scene polls far more often than it acts, so the App publishes every scalar fact a scene needs
as **one pinned text node**, `run-status`, instead of one element per fact. The encoder is
`react-native-bleng/src/runStatus.ts`; the contract itself (key set + strict decode) is
`tools/rf/run_status.py`, which the host and both native scene drivers use — the
driver's `status` condition matches the same pairs inside the test process (a malformed frame
there simply does not satisfy a condition; the strict rejection happens when the host decodes a
`read` of the same node).
Both sides declare the same key set, and the host fails the run on a missing, unexpected,
unparsable, empty or duplicated field — a drifted projection must not silently stop being checked.

Encoding: `key=value` pairs joined by `;`, in this order.

| Key | Meaning |
|---|---|
| `state` | Session lifecycle state (`idle` … `closedWithError`). |
| `page` | Selected workbench page (`Tests`, `Current run`, `Evidence`). |
| `scan`, `link`, `gatt`, `notify` | The run's four phases, as the panels show them. `notify` is `unverified` after a refused *disable*: the peer still has the CCC enabled, while whether this client still receives is a platform fact the App may not claim either way. |
| `linkEnd` | What ended the link, once something did: `none` before an end, then `operator` (a disconnect this App submitted), `unrequested` (the link ended and nobody here asked) or `owner` (the engine retired, which ends the observation rather than proving the link is down). A link that ended stays ended: the projection is the single writer of `link`, so a late command receipt cannot resurrect it. |
| `scanTotal`, `notifyTotal` | Advertisement and value counts, not unique devices or deliveries. |
| `notifyMode` | `none` with no subscription, `unknown` when one exists but reports no mode, otherwise the reported mode. |
| `gattRead` | The read lane's terminal: `none` before a read, `waiting` while its wait is outstanding, then `done`, `cancelled` (the operator cancelled it) or `failed`. |
| `gattReads` | Active/pending GATT read count. |
| `gattReadTotal` | Settled GATT reads, monotonic. A scene advances it (via `advance`) to prove a fresh read settled. |
| `scanTimeout` | The observation-timeout input, or `unknown` if it is not a usable number. |
| `scanFilter` | The declared service filter in canonical comma-separated form, `none`, or `unknown`. |
| `gattTarget` | The characteristic UUID the action strip acts on, as declared; `none` when undeclared. |
| `gattMatch` | `none` / `invalid` / `ambiguous` / `one`: how that declaration resolved in the discovered topology. |
| `gattProps` | The resolved row's platform-reported capabilities (`read,write,notify…`), or `none`. |
| `mtu`, `mtuWrites`, `mtuQueryTotal` | Link MTU query terminal (`none`/`pending`/`done`/`unsupported`/`failed`), reported max write sizes, and monotonic settled MTU query counter. |
| `mtuRequest`, `priority`, `refresh` | MTU request, connection priority, and GATT cache refresh terminals (`none`/`pending`/`done`/`unsupported`/`failed`); `unsupported` is a first-class platform answer. |
| `descriptor` | The CCCD read lane's terminal: `none`, `done`, `absent` (the characteristic has no CCCD) or `failed`. |
| `descriptorValue` | The CCCD bytes the peer reported, lowercase hex without separators, or `none` before a read. |
| `descriptorWrite` | The CCCD write's terminal: `none`, `done` or `failed`. |
| `descriptorReadTotal` | Settled descriptor reads, monotonic. A scene advances it (via `advance`) to prove a fresh read even when the expected bytes equal the value already on screen. |
| `devices` | The `connected` inventory query's terminal: `none`, `pending`, `done`, `unsupported` or `failed`. |
| `devicesCount` | Entries the completed inventory returned, or `none` before one. |
| `devicesPeer` | Whether that inventory contained the peer this run is linked to (`yes`/`no`), or `none` before a query. A list that omits the peer is a divergence, not a success. |
| `devicesKind` | Which inventory the last completed query asked for: `connected`, `bonded`, `companion`, or `none`. |
| `adopt` | The adopt lane's answer: `none`, `pending`, `done`, `unsupported` or `failed`. Adopting one inventory key is a *submission* with no wait, so the answer is the platform's own; `unsupported` is a refusal, never a timeout. |
| `platformAdopt`, `platformAdoptMatches` | The platform-identity adopt operation terminal (`none`/`pending`/`done`/`unsupported`/`failed`) and whether the resolved capability matched the live link key (`yes`/`no`/`none`). |
| `auto` | The standing "connect when the peer appears" lane: `none`, `pending`, `done`, `unsupported` or `failed`. `unsupported` is a platform answer (CoreBluetooth has no auto-connect), never a timeout. |
| `failure` | The failure the run is showing: `<platform>/<platform code>` when the platform reported one, else `<domain>/<code>`, else `none`. The sentence itself stays in the panel a human reads, so an unbounded string can never push a command out of the screen. |

Rules the two sides rely on:

- The projection is *derived in the same render pass* as the labelled elements, so it is a second
  presentation of one view state, not a second source of truth.
- It carries no errors, result lines, topology rows or sample text. Those are free-form
  observations and stay in their own elements, so a diagnostic can never masquerade as a result.
- `none` means the App has no such value; `unknown` means it has a value it cannot honour. A scene
  that needs the value fails either way instead of guessing.
- The host derives what it can (for example the omitted-sample count comes from the total and the
  retained samples) rather than trusting a second number that could disagree.

#### The action ledger (`action-ledger`)

A scene has to establish that the App *recorded* the actions it dispatched, but
`lifecycle-evidence` is prose inside the scroll container, which a scene may not read. The
same bounded list is therefore also published as one pinned node, `action-ledger`:

```text
omitted=0
1|start|succeeded|
2|notify-pull|succeeded|ended: disabled
```

Line 0 is `omitted=<n>` (entries the bounded window dropped); each further line is
`sequence|action|result|detail`, with an empty detail when there is none, and `|` /
newlines stripped from every value so one entry can never become two. The encoder is
`src/actionLedger.ts`, the strict decoder is `tools/rf/action_ledger.py`. An
unparsable line, a gap in the sequence or a foreign action/result is drift and fails the
scene. The node is the last one in the pinned block on purpose: it grows with the run, and
everything a scene taps must stay above it.

The fourth segment is the action's own outcome sentence. The App stores it in `Observation.error`
and the encoder emits it as `detail`; the two names disagreeing once meant every failed action
reached the machine ledger with an empty outcome. `actionLedger.test.ts` pins that mapping, and a
scene that needs a failure's identity asserts it from this segment.

#### The connection-end lane

A link has exactly one terminal, and the App observes it on the connection capability that owns the
link (`BlengConnection.awaitEnd`). The lane is registered by Rust with the connect submission, so it
cannot miss the end it is about, and the end is *retained*: a caller that starts observing late — or
that was busy when the link ended — still learns what happened. No command has to fail first, which
is why passive-disconnect observation (`recovery` cycle 0) no longer submits a read to discover an
end.

Attribution is a fact about this capability, never a guess about the peer. `operator` means a
disconnect this App submitted is the command that produced the terminal; every other terminal is
`unrequested`, because "the link ended and we did not ask" is all a central can know. A platform
error is carried as reported, and its absence is not evidence of a clean peer request. `owner` is the
end of observation, not evidence that the link is down.

A caller deadline is its own bound, not a link fact: timing out reports an observation failure and
the end stays readable. At most one pull is pending per connection, so two consumers cannot report
one end twice.

### Pinned commands vs. readable content

The App is split into two regions, and the split is load-bearing:

- **Pinned (never inside a scroll container):** the `run-status` projection, the newest observation
  (`scan-latest`, `notify-latest`), the startup snapshot, the last outcome of the commands
  (`gatt-result`, `gatt-cancel`, `gatt-error`, `notify-error`, `rssi-value`, `rssi-error`), and every
  command the scenario can issue — session start/close (on **every** page), scan start/pull/stop,
  connect/disconnect/discover/RSSI, the GATT target and write inputs with
  read/write/subscribe/cancel-read, notification pull/disable, the two scan configuration inputs,
  and the `probe-console` families (auto-connect today) on their own page.
- **Content (the `workbench-content` ScrollView):** narration, the topology index with full rows and
  descriptors, bounded sample lists, the evidence trace, and the scan start/stop cancel controls.
  A human reads it; a scenario never needs it. The GATT read's cancellation is the exception that
  proves the rule: a scene has to drive it, so `cancel-gatt-read` is pinned while the scan cancel
  pair stays human-only until the cancellation scene drives those too.

A result line is machine surface for the same reason a command is: a scene reads the outcome of the
command it just issued. The subscription's own failure detail is the same kind of fact — it is the
outcome of *Enable* or *Disable*, so it lives in the pinned console with the write's, not in the
notification panel. Measured on the managed iPhone lane (`ios-managed-io-r2`), a `gatt-result`
sitting in the content was found by accessibility id and had text, while `is_displayed` was `false`
for every observation — the value existed and a scene could never read it. iOS reports off-screen
children as not displayed instead of omitting them from the tree, so "present" and "observable" are
different facts, and only a pinned element is both.

Android omits off-viewport `ScrollView` children from the accessibility tree, so anything a scenario
must touch would have to be dragged to — and a drag is only as accurate as the automation server's
gesture injection. Measured on the physical device: `mobile: swipeGesture` (area form) returns HTTP
200 and moves the content **0 px**, `mobile: scrollGesture` with an element handle also moves
**0 px**, and `mobile: dragGesture` with explicit coordinates moves a fixed ~216 px regardless of
its `speed` argument. That is not a tuning problem; it is why the layout is the design.

So the scenario asserts its own acceptance criterion: `_require_no_gesture` fails a run that had to
scroll, naming the count and the identifiers. A regression that puts a command back into the
content fails by name instead of leaving a run that is merely slower and sometimes wrong. The
reveal machinery remains for content a failure path still reads (an error detail, the evidence
trace), and is covered by reader-level tests rather than by a scenario.

Characteristics are addressed by **declared UUID**, never by a row key: a row key is an artifact of
discovery order and means nothing on another peer. The App resolves the declaration against its own
projection and reports `gattMatch`; the host acts only on `one`.

- **Physical RF and verdict**: named host scenarios, the live provider and scenario ledgers/bundles own real BLE evidence and cleanup. Neither a UI driver nor its idle/synchronization result owns BLE policy, fixture provisioning or resource-zero.

Rust and direct UniFFI tests remain under `crates/` and `tests/consumers/`. Their deterministic,
FFI and artifact results complement these RN tests; none substitutes for a real RF gate.
The [layer responsibility guide](../../docs/research/cross-cutting/testing-layer-responsibilities.md#21-正式-rn-consumer-的具体责任落点)
maps these checks to the maintained owners. Detox evaluation is a bounded UI-only
comparison, not an adopted second framework, a replacement for native/RF gates, or permission
to delete legacy coverage; see the [evaluation report](../../docs/testing/reports/2026-11/2026-11-08-rn-test-responsibilities-and-ui-tool-evaluation.md).

## Legacy host retirement

`react-native-internal` and its transitional host were deleted on 2026-11-22 after their scenarios
migrated to the formal 18-scene managed RF harness (`tools/rf/` + `frontends/scene-contract/`).
Historical reports under `docs/testing/reports/` remain unchanged; their results never transfer to a
new package or candidate.
