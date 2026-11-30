# Tauri ↔ RN operation parity (2026-11-29) — candidate report

## Question

The two BLE integration surfaces (`@blengine/react-native-bleng` and `@blengine/tauri-bleng`) shared
a vocabulary but not a model. The RN surface — already reviewed and accepted — gives **every**
operation a submission, a wait and a cancel. The Tauri surface gave that only to `connect`; the
other ~15 operations were one-shot promises with no cancel entry, its failures carried no `domain`,
and three capabilities RN exposes (bond progress, companion presence, explicit peripheral adoption)
did not exist. That is a functional gap, not a naming preference: a webview could not withdraw a
read, a write, an MTU request or a scan start.

## Decision

Converge the Tauri surface onto RN's model, and keep the only difference the host forces: a webview
cannot hold a Rust handle across an `invoke`, so a submission travels as `{ operation }` and the
guest wrappers turn it back into `{ wait, cancel }`. Extra convenience stays in JavaScript.

## What changed

**`crates/bleng-host` — one submission path.**

- `operation.rs` gained `PendingCommand<O>` (typed submission: `kind`, `operation()`, `wait`,
  `cancel`) and the `OperationTerminal` trait that names each operation's output type, implemented
  by one macro row per concrete operation.
- Every `Host` method is now `begin_x(...) -> PendingCommand<O>` plus a waiting convenience
  `x(...) = begin_x(...)?.wait(ms)`. The duplicated `slot.record` / `drop` pairs are gone: `wait`
  records the operation in the slot for exactly the duration of the wait.
- `begin_connect` / `begin_auto_connect` split (a bool that changes the contract was removed);
  `begin_bond` / `begin_remove_bond` return `BondPending { command, progress }`;
  `begin_companion_presence` returns the supervisor handoff; `ScanHandle` now wraps the same
  `PendingCommand`, so a scan start has the same cancel path as every other operation.
- New `HostError` variants for bond and companion-presence submission; `bleng-supervisor` lane
  types re-exported so an adapter never depends on `bleng` directly.

**`integrations/tauri-plugin-bleng` — 30 → 38 commands.**

- `commands.txt`: `begin_*` for every operation, one generic `wait_operation` / `cancel_operation`,
  and three lane-bound `wait_*` (`wait_connect`, `wait_scan_started`,
  `wait_subscription_enabled`) that install the lane the submission was bound to. Renames to RN's
  verbs: `begin_adapter_control`, `begin_gatt_cache_refresh`, `begin_device_query`,
  `begin_companion_association`, `begin_scan_stop`, `begin_disable_subscription`.
- New: `begin_auto_connect`, `bond_next`, `begin_companion_presence` + `companion_presence_next`,
  `adopt_peripheral`.
- `pending.rs` owns the submission table: `Labelled<O>` (submission + failure label) implements
  `Pending` (`wait` projects the view, `cancel` asks), `OperationEntry` erases it, and `Submitted`
  records the three lane-bound variants. One map, one cancel path.
- `models.rs` owns the projection (`Project`): read bytes → `ValueView`, `GattDatabase` →
  `GattView`, `MtuInfo` → `MtuView`, `BondState` → `BondView`, records → `DeviceDto[]`, and the
  lane-bound outputs project their own answer too (so no operation type is special-cased in the
  erased wait).
- `error.rs`: `Failure { domain, code, message }` using RN's six domains. `bleng.timeout`,
  `bleng.closed`, `bleng.cancelled` and `delivery.pull_busy` are RN's own words; window bookkeeping
  keeps its own codes (`unknown_operation`, `wrong_operation`, `no_scan`, …) because RN holds
  objects where this surface holds ids.
- `LinkPhase::Ending` was deleted: the lane's end is the single authority, so `disconnect` no
  longer retires a link before its end fact arrives (and `connection_end` can no longer observe
  "not live and no end").

**Consumers.** `guest-js` re-exports the same shapes as RN (`Capability<T>`, `ScanLane`,
`SubscriptionLane`, `BondCapability`, `isFailure`, `isIdle`); the dashboard's Tauri transport and
its stubs moved to `begin*` + `wait`; the workbench's adapter loop reads `bleng.timeout`.

## Verification (host-only, no radio)

| command | result |
|---|---|
| `cargo test --workspace` | **35 suites, 0 failures** |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo fmt --all --check` | clean |
| plugin: `cargo test --features dev-fake-backend` | **22 passed** |
| plugin: `cargo clippy --all-targets --features dev-fake-backend -- -D warnings` | clean |
| workbench consumer: `cargo test --manifest-path tests/consumers/tauri-bleng/Cargo.toml` | **14 passed** |
| dashboard: `npm run typecheck` / `npm test` | clean / **71 passed** |
| `python -m unittest tools.tests.tauri_mobile.test_api_docs` | **7 passed** |
| `python -m tools.freeze_inventory --check` | fresh |
| `npm run check:mermaid` | 30 diagrams · 362 files |

Not run: `tauri::gate`'s bundle/window steps (they need a GUI launch), any RF lane, and the
Android/iOS scene lanes. `api-snapshots/*` are untouched by this change (no `blehub` / `bleng` /
`bleng-supervisor` public shape moved).

## What is deliberately not identical

- **Transport of a failure.** RN resolves with a `{ failure }` arm; a Tauri command rejects, and the
  rejection payload *is* the failure object. The fields and the codes are the same.
- **Capability identity.** RN returns an object; Tauri returns a per-window number that dies with
  the webview, exactly as an RN handle dies with its JS runtime.
- **`wait` projection.** One generic `wait_operation` answers with the view the submission implied,
  because the submission already fixed the type. RN's typed `.wait()` and this are the same fact;
  the TS wrappers declare the type per verb.
- **Full BLeng code taxonomy.** `error.rs` maps the four codes a window branches on
  (`bleng.timeout`, `bleng.cancelled`, `bleng.closed`, `bleng.disconnected`) and defaults the rest
  to `bleng.failed`. The complete projection is the native bridge's `bleng_failure`, which lives
  behind the supervisor's `ffi` feature and is not linked into a desktop app. Promoting that
  mapping to an FFI-free module is the follow-up if a window ever needs the finer codes.

## Second pass: one failure table, one set of helpers

The first pass left a documented divergence: the Tauri adapter mapped only four BLeng codes and
defaulted the rest to `bleng.failed`, because the full projection lived inside
`bleng-supervisor/src/ffi/failure.rs` behind the `ffi` feature. That is a duplicate taxonomy with a
shorter arm, so it was removed by extraction rather than by copying.

**`crates/bleng-supervisor/src/failure.rs` (new, FFI-free)** owns the whole table:
`FailureDomain`, `OperationFailure { domain, code, message, platform_details }`, and one `From` /
`bleng_failure` / `dispatch_failure` / `hub_failure` / `ble_failure` row per error type — including
the six submission errors and the three delivery lanes, whose mappings had been copy-pasted into
`connection_view.rs`, `notification_view.rs`, `gatt_view.rs`, `companion_presence_view.rs` and
`scan_view.rs`. Those five files keep their `ForeignOperationFailure` shape and now delegate.

**`crates/bleng-host`** implements `From<HostError> for OperationFailure`, so a host error has one
projection regardless of which adapter renders it (`lifecycle` for assembly/recovery, `submission`
for a refused `begin_*`, `operation` for a wait's terminal, `delivery` for a lane pull).

**`crates/bleng-protocol`** gained the three genuinely shared helpers: `PlatformDetailsDto` (the
wire mirror of `PlatformErrorDetails`, now exported to TypeScript), `canonical_uuids` and
`parse_id`. The daemon, the Tauri plugin and the scan-filter path had each spelled the same two
refusals; they now answer with one sentence from one place (`bleng-server/src/serve` and the plugin
were migrated).

**`integrations/tauri-plugin-bleng/src/error.rs`** is now only a *rendering*: it converts the shared
projection to JSON (manual `Serialize`, because `serde` must not become a dependency of the core
crates for a label), and adds the codes only a window can produce (`unknown_operation`,
`wrong_operation`, `no_scan`, `scan_active`, `bleng.timeout` for its own idle bound).

What stayed adapter-local, deliberately:

| piece | why not `crates/` |
|---|---|
| `pending.rs` (`Labelled` / `OperationEntry` / `Submitted`) | it is the IPC bridge: a numeric id to a held submission plus a `serde_json` projection. The generic half (a `PendingCommand` that waits and cancels) already lives in `bleng-host`. |
| `host.rs` (`HostState`, link registry, adapter version, scan/subscription tables) | window bookkeeping. `bleng-server`'s lease model is a different thing (per-client leases, frames, grace and teardown), so sharing it would mean inventing a third model. |
| `models.rs` views (`StartView`, `GattView`, `MtuView`, `ScanEventView`, ...) | this package's answer vocabulary; they reuse the protocol's field types (`GattServiceDto`, `DeviceDto`, `BondStateDto`, ...) rather than mirroring them. |

Snapshot impact: none. `api-snapshots/supervisor-*.txt` are generated from the FFI image's source
list, and `failure.rs` is Rust-host support, not part of that image
(`ForeignOperationFailureDomain` and `ForeignOperationFailure` keep their exact shape). The three new
`bleng-protocol` helpers are not in the freeze inventory either; `ts/index.ts` was regenerated for
`PlatformDetailsDto`.

Verification after the second pass: `cargo test --workspace` 35 suites with 0 failures,
`cargo test -p bleng-supervisor --features ffi` 130 + 15 + 22 + 8 + 29 with 0 failures (the FFI code
assertions still pass through the delegating bridge), `cargo clippy --workspace --all-targets` and
the plugin's clippy clean, plugin 22 / workbench 14 / dashboard 71 / docs 14,
`freeze_inventory --check` fresh, mermaid 30 diagrams.

## Third pass: the infrastructure is enough

Reviewing the adapter after the extraction found three more cases of "the layer below already
answers this":

- **`Labelled` is gone.** `bleng_host::PendingCommand` *is* a submission (kind, wait, cancel), so a
  wrapper that added a presentation label was a second identity. `pending.rs` now implements
  `Pending` directly for `PendingCommand<O>` and names a failed terminal by the shared
  `OperationKindDto`; the 20 `plain(..., "begin_x")` call sites lost their argument (149 → 126
  lines, one fewer concept, one fewer vocabulary: `read_characteristic`, not `begin_read_characteristic`).
- **The adapter's submission codes now match the FFI's**, which is what the shared table is for. The
  first extraction wrote `AdapterSubmissionError` with the generic lane convention
  (`delivery.owner_retired`); the React Native bridge had always reported
  `adapter.owner_retired` / `adapter.observation_unavailable`. `ffi/adapter_view.rs` now delegates to
  the same `From`, so the two surfaces cannot disagree, and a test pins it.
- **No speculative `pub`.** `dispatch_failure` and `hub_failure` are internal steps of
  `bleng_failure`, and `ble_failure` is reached through the FFI views' wrapper; none is re-exported.
  `OperationFailure::with_platform_details` (added but unused) was deleted.

Decision recorded: `crates/bleng-supervisor/src/failure.rs` is **not** added to
`SUPERVISOR_RUST_SOURCES` in `tools/api_snapshots.py`. The snapshot is the mechanical stand-in for
the foreign image a binding signer reviews; `failure.rs` is FFI-free Rust-host support with no
foreign declaration. Adding it would widen the freeze surface without anything to sign. The reason
is now a comment above that list, so a later reader does not "fix" it.

Known cosmetic gap left alone: `bleng-server/src/serve/dispatch.rs` still reports one coarse sentence
("connection, session and characteristic must be decimal u64") for a multi-id request, while the
shared `parse_id` names the field. It is pre-existing, no test asserts it and nothing is broken; a
per-field message is a diagnostics polish, not part of this convergence.

Verification after the third pass: `cargo test --workspace` 35 suites / 0 failures (exit 0), plugin
22, workbench 14, `cargo clippy --workspace --all-targets` and the plugin's clippy clean,
`cargo fmt --check` clean.

## Fourth pass: the window's bookkeeping owns its invariants

Two of the window's five concerns carried a lock here and a `Notify` over there, with the rule
"record the fact, then wake the pull" written as a convention in a comment. A comment is not an
invariant, so both became one struct each:

- **`AdapterWatch`** — latest snapshot, monotonic version, and the waiter, with one `track` that
  converts the contract snapshot to the wire `AdapterDto`, bumps the version and wakes parked pulls.
  `HostState` lost three fields and six one-line accessors; the assembly-time seed moved into
  construction, which also removed the `try_lock` dance `seed_adapter` needed.
- **`LinkRegistry`** — the map, the bounded retention order, *and* the wake-up, so `record_end`
  notifies as part of recording. The two properties the code used to assert in comments are now
  structural: no pull can observe "not live and no end", and no end can be recorded without waking
  someone.

The module doc now states the split: two shapes own a lock and a waiter because they have a local
invariant; the plain maps do not, because their invariant spans a command (held under the owner
mutex or a lane handle).

Verification: same suite list, all green — `cargo test --workspace` exit 0 / 35 suites, plugin 22,
workbench 14, dashboard typecheck + 71, docs 14, workspace and plugin clippy clean, fmt clean,
quickstart build clean, inventory fresh, mermaid 30 diagrams.

## Fifth pass: the scene lane found a real regression

Two things were still open from the review: the daemon's coarse multi-id refusal, and the fact that
the *new* commands had no test beyond the ones they happened to share with older ones.

**The workbench's fake-backend scene lane was run, not just argued about** — 19 plans over the real
window and `guest-js` (`.work/desktop-scenes/`). It caught a regression in the first attempt:
`cancel-connect` failed with `unknown_operation`, because every `wait_*` *took* the submission out of
the table before awaiting it. A cancel arriving while the wait was parked therefore had nothing to
reach — the exact contract this whole convergence is about, broken by the refactor that introduced
the generic wait. The fix is structural:

- `HostState::submission` clones a submission out of the table **without consuming it**, and the
  four `wait_*` await on that clone; `cancel_operation` therefore reaches the same operation while
  its own wait is parked.
- `finish_wait` decides when the id is spent: a **caller deadline does not spend it** (the operation
  is still in flight — `cancel_operation` still withdraws it, and the retry that learns
  `bleng.operation_result_consumed` is what spends it), every other answer does. A wrong-kind wait
  spends nothing at all and leaves the submission intact.
- Tests pin both halves: `a_cancel_during_a_wait_reaches_the_same_operation` (the parked wait settles
  with `bleng.cancelled`) and `a_deadline_does_not_spend_the_submission`.

**Coverage of all 38 commands** grew from 22 to 30 mock-runtime tests, adding: descriptor read/write
plus MTU/priority/cache-refresh (and the stale-session refusal a refresh causes), bond progress +
receipt + unbond, the two `not_supported` refusals (standing auto-connect, companion association)
which arrive at the *operation's* terminal, `adopt_peripheral` (valid key then connect, and the
input refusal), the wrong-kind wait, and the companion-presence lane (`no_companion_presence` before,
`bleng.timeout` while the fake reports no associations).

**The daemon** stopped reporting one sentence for three ids: `serve::parse_ids` reports the first
field it could not parse (`` `characteristic` `three` is not a decimal id ``), from the same
`bleng_protocol::parse_id` the plugin and the CLI use. Six request paths were rewritten onto it.

**Docs updated in lockstep**: the API pages state the one-shot-wait / deadline rule and the shared
failure table; the plugin README's test count and coverage description; the workbench README's scene
inventory (it listed 15 of the 19 fake plans and still spoke of `Channel`s, which were removed) and
an explicit note that `adopt_peripheral` and companion presence have no control in the sample's
pinned surface, so they are covered at the adapter level and by no plan.

Verification: `cargo test --workspace` exit 0 / 35 suites; plugin 30; workbench 14; **the 19
fake-backend scenes all pass on the real window**; dashboard typecheck + 71; docs 14; workspace and
plugin clippy clean; fmt clean; inventory fresh; mermaid 30 diagrams. The device/radio lanes were
not run (they need the fixture and a human), so nothing here is RF evidence.

## Sixth pass: adoption is now an explicit step on every carrier

The last RN capability with no consumer was `adoptPeripheral`: an inventory record is *data*, and
the step from "a row in a list" to "a peer I may address" was only expressible on the RN surface.
It is now a first-class request on the wire and a control in the sample:

- `ClientRequest::AdoptPeripheral { key }` → `ServerFrame::PeripheralAdopted { peripheral }`. The
  daemon answers it at the request boundary (`parse_id`, so a malformed key is a request error) and
  connects nothing; the plugin's `adopt_peripheral` already did the same. Adding a request/frame
  is wire-compatible, so `PROTOCOL_VERSION` is unchanged and `ts/index.ts` was regenerated.
- the dashboard's `Inventory` section gained a per-row `Adopt` button, the transport maps it to
  `adoptPeripheral`, and the reducer logs `adopted peripheral <key>` — so a plan can observe it.
- new plan `tests/scenes/adopt.json`: scan → connect → `Connected` inventory → `Adopt` → the log
  line. It passes **on both carriers**: the real Tauri window (`tauri::scenes`, WKWebView) and the
  real daemon in headless Chrome (`tests/consumers/desktop`, WebSocket).

Companion presence stays without a control, deliberately: it is Android-association-only, the dev
fake has no associations to report, and RN has no managed scene for it either. Its coverage is the
adapter-level test (`no_companion_presence` before, `bleng.timeout` while silent) and the Android
inventory scenes that exercise the association model indirectly.

A trap worth recording: `tests/consumers/desktop` resolves the daemon from
`CARGO_TARGET_DIR ?? .work/cargo-target`, so building `-p bleng-desktop-cli` into the default
`target/` silently drives a **stale** daemon. The first browser run of `adopt` failed exactly that
way — the page was an older embedded dashboard, with a device row and no button. Build the consumer
lane's binary through the repo's target dir (`just desktop::desktop-e2e`, or
`CARGO_TARGET_DIR=.work/cargo-target cargo build -p bleng-desktop-cli`).

Verification after this pass: the 20 fake plans pass on the Tauri window, the same 20 pass in the
browser suite (27 tests: 7 carrier specs + 20 plans), dashboard 72, `cargo test --workspace` exit 0.

## Seventh pass: the RN lane catches up on `adopt`

The sixth pass gave adoption a Tauri plan and both Tauri carriers, but the RN workbench only *read*
inventories: `adoptPeripheral` existed in the contract and in the API docs with no consumer control
and no scene. The scene catalog recorded that honestly as the one `gap` row
(`tauri::gate`'s `test_scene_catalog` found it, then failed on it), so this pass closes it the same
way the Tauri side was closed:

- **App**: `ScanView` gained `adoptPhase` and the opaque `deviceKeys` list (the keys the last
  completed inventory reported), the action publishes one answer, and the control lives on the
  Probe page beside the other capability probes — not in `CommandConsole`, whose fixed height is
  what seventeen observation scenes depend on.
- **Adopt is a submission, not an operation**: the bridge answers `{ peripheral }` or `{ failure }`
  synchronously, so the App records one ledger action (`adopt`), publishes `adopt=done|unsupported|
  failed`, and never invents a wait. The linked peer's own key is preferred when the inventory
  reported it, so the capability and the live link name the same device.
- **Scene**: `adopt` (`PHASES.adopt`, `ADOPT_SCENE`, `ADOPT_LEDGER`, plan `adopt`) — scan → connect
  → `connected` inventory → Probe page → Adopt → the platform's answer. It also joined
  `sequence.ORDER` and got its `formal-host-{android,ios}-managed-adopt` recipes.
- **Projection**: `adopt` is a new `run-status` key on both sides (`runStatus.ts`,
  `run_status.py`, `runStatus.test.ts`, `tests/consumers/README.md`), so the scene asserts a scalar
  rather than a log line.
- **Catalog**: the `adopt` row is now `shared` (21 shared, 10 lane-specific, 0 gaps).

Two real defects surfaced while doing this, both invisible to `cargo test`:

1. `tools/api_snapshots.py` carried Rust `//` comment lines inside a Python tuple — it did not
   import at all. `ruff check tools` is what catches it; the snapshot test suite (33) now passes.
2. `tools/freeze_inventory.py` still scanned the *FFI view* for failure codes, which the second
   pass had turned into a delegating wrapper — so the `bleng.<code>` group rendered empty and the
   test failed. It now scans the FFI-free table (`crates/bleng-supervisor/src/failure.rs`) and the
   inventory was regenerated.

Verification: RN consumer `tsc --noEmit` clean and jest **187 passed** (19 suites; three new adopt
cases: the linked peer's key, a platform refusal as `unsupported`, and the control disabled before
any inventory exists); `tools/tests` **1191 passed / 21 skipped**; `ruff check tools`
clean; `just --fmt --check` clean; scene catalog report `21 shared, 10 lane-specific, 0 gaps`.

Documentation closed in the same pass: `docs/testing/mobile-scene-lanes.md` (both lanes, a
`[x]`/`[ ]` status board, the run order, and the judgement rules) linked from
`docs/testing/README.md` and `AGENTS.md`; both API pages gained a "what `adoptPeripheral` is/is not"
block that also corrects an over-claim — an unallocated key is refused by the **backend at the
first command's operation terminal** (`bleng.dispatch_rejected.invalid_request`), not by the
constructor; the RN consumer README's managed-scene table now lists all 21 scenes.

Not claimed: the new scene has **not** run on the iOS simulator, nor has the iOS sequence been
re-run on this candidate, and there is no iOS RF evidence for `adopt`. It *has* run on both
Android lanes: the Tauri Android fake lane (20/20 on the rebuilt APK, `adopted peripheral 1`) and
the RN managed sequence (21/21, eighth pass below).

## Seventh-pass build notes

Two build-time findings from the Tauri Android run:

- `tools/tauri_mobile/android_owner_bootstrap.py` only *appended* the BleHub Maven dependency when
  the current coordinate was absent. After the `dev.blehub` → `dev.blengine` rename, re-patching a
  generated project left **both** lines and Gradle failed resolving the retired artifact. It now
  drops every `:blehub-android` implementation line and inserts the current one, with a regression
  test (`test_a_retired_artifact_coordinate_is_rewritten`).
- The Android build must use the rustup `cargo`; the pixi environment ships its own cargo without
  the Android std crates, so `pixi run cargo tauri android build` fails with `can't find crate for
  `core``/`std`` before Gradle even starts. Both notes are now in `APP.md` and the mobile checklist.

## Eighth pass: RN `adopt` on a device, and 21/21

The Tauri lane had shown that the missing item above was real (the installed APK predated the
dashboard's `Adopt` control). The RN side needed the same treatment for a different reason: the
installed consumer APK was from 2026-11-25 and carried no Adopt control at all. Rebuilt from this
tree (`app-debug.apk` sha256 `86591cd8…`, `app-debug-androidTest.apk` `a5ef4460…` — the debug
variant bundles JS because this consumer sets `debuggableVariants = []`), then admitted explicitly
(`--authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root`,
fixture `jlink:1050252028`, image `multifunction-rf-v2-a`):

- single scene `adopt`: **passed** — `devices=done`, `devicesCount=1`, `devicesPeer=yes`,
  `devicesKind=connected`, `adopt=done`, `failure=none`, and `link` still `connected` at the end
  (35 steps); `cleanup_errors=[]`.
- full sequence: **21/21 passed in one run** (12.3 min, `.work/android-native-sequence/2026-11-29-a`,
  21 bundles, every one `cleanup_errors=[]`, `host_gate=pending`). This is the first Android run
  that includes `adopt`, and it re-validated the other twenty against the App changes made for it
  (the view/action/projection additions touch every run, not only this scene).

Two environment traps paid for during this pass, now in the mobile checklist:

- **The phone must be awake and unlocked.** The first attempt failed at step 1 (`activate`, 32 s)
  with the launcher in front — `am start` cannot put an activity on a sleeping/locked display, and
  the driver's foreground check then never matches. It is not a product defect: the same APK
  launched and ran manually seconds later.
- **The App must be stopped before a run.** The producer is one-shot and refuses a live process
  (`Android App/UID already running; refusing takeover or incomplete cleanup`); after a manual
  check, `adb shell am force-stop <app-id>` is the operator's step.

The Tauri iOS simulator and the RN iOS sequence still have no `adopt` run, and iOS remains without
any RF lane.

## Ninth pass: `platformId` (a reviewed ABI change) and Android's ATT code

The device-identity proposal (`docs/research/cross-cutting/device-identity.md`) split into two
reviewed changes; this is the first, and it is deliberately the one that needs **no** new operation:

- **Canonical**: `blehub::DeviceRecord` gained `platform_id: Option<String>` — the platform's own
  identity for the same peer (Android address, Apple `CBPeripheral.identifier`). It is opaque to
  callers (store/compare, never parse or log), may be absent, and promises nothing across platforms,
  OS versions or reinstalls. `bleng-protocol::DeviceDto` (whose `From` is destructured so a new field
  cannot be dropped silently), the supervisor's `ForeignDeviceRecord`, the RN spec
  (`BlengDeviceInfo.platformId?`) and the Tauri guest type (through `DeviceDto`) all carry it.
- **Backends**: Android's `inventoryDevices` (connected/bonded) and `companionDevices`, Apple's
  `connectedPeripheralRecords`, and the testkit fake now report it. The RN Android/iOS bridges pass
  it through.
- **What it buys today**: an app can persist a platform identity, then on the next launch match it
  against `beginDeviceQuery('connected' | 'bonded')` and adopt that record's `key`. That is the
  Android reboot/reconnect path and the iOS restored-link path.
- **What it does not buy yet**: adopting *by* the platform identity. A peer no inventory reports
  (iOS "system knows it, not connected") still needs `adoptPlatform`, which needs a new runtime
  command/event and its own review — the proposal's second half stays open, and the API docs say so.
- **ATT (same pass)**: `PlatformErrorDetails.att_code` already existed and iOS filled it; Android did
  not. `gattError` now sets `attCode` when the status is in the ATT range `0x01–0x11` (a remote ATT
  error), while stack-level `GATT_*` codes stay only in `status`. A JVM unit test pins both sides
  (`AndroidBackendErrorsTest`).

Reviewed surface: all nine `api-snapshots/*.txt` were regenerated with the change (the diff is part
of this review), `crates/bleng-protocol/ts/index.ts` was regenerated, and
`docs/research/bleng/abi-freeze-inventory.md` was re-rendered.

Verification: `cargo test --workspace` (35 suites) green; `binding snapshot-check` +
`bleng-snapshot-check` verified; `test_api_snapshots` 33; `test_freeze_inventory` fresh;
`apple check` (macOS + generic iOS Swift builds) green; `ffi android-backend-publish`,
`ffi android-bleng-build`, `ffi android-backend-check` (`:library:testDebugUnitTest`, including the
new `AndroidBackendErrorsTest`) and `react-native bleng-android-unit-test` green; RN consumer
typecheck + jest **187**; RN **iOS** consumer build green (`formal-host-ios-build --refresh-pods`,
which compiles `BlengAdapterMapping.swift` against the regenerated BLeng Swift bindings); Tauri
plugin **30** tests; dashboard typecheck + **72** tests; `tauri::gate`; browser suite
`desktop::desktop-e2e` **27 passed** (the daemon's `devices` frame now carries the field).

One tooling quirk paid for here: iOS Pod preparation fingerprints an Android build report
(`integrations/react-native-bleng/android/build/reports/tests/testDebugUnitTest/js/report.js`), so
running the Android unit tests makes the next iOS consumer build report `stale Pods preparation`
until `--refresh-pods`. It is not a product defect; the explicit refresh is the documented fix.

Not claimed: no device run exercises `platformId` yet (the Android 21/21 sequence and the Tauri
20/20 run predate it), and `adoptPlatform` does not exist.
