# The Android owner's assembly path, settled

Date: 2026-12-03. Candidate: the worktree after `2026-12-01-tauri-plugin-android-distribution.md`,
with the plugin/backend assembly refactor described below. Device: OnePlus PHB110 (`3ac5cc09`),
nRF52840 Multifunction Fault v2 fixture on slot a.

Scope: `integrations/tauri-plugin-bleng`, `crates/bleng-host`'s provider, and the workbench that
consumes them (`tests/consumers/tauri-bleng`). The RN package, the Apple lanes, the wire contract and
the backend crates are **not** touched. This is a design/evidence record, not a release or ABI
statement.

## Why

Android assembled its owner on a path of its own. `init_android()` registered the Kotlin class, built
`blehub_android::AndroidBackend` directly and called `Host::assemble_with`, while every other
platform went through `init(choice)` → `Host::assemble` → `install`. The same work therefore had two
shapes:

- two public entry points whose difference was only *when* the owner choice was decided;
- a backend constructor outside `bleng-host::provider`, so "who names a backend" had two answers;
- the development lane's marker read inside the platform module, although nothing about it is
  Android-specific except the channel (Android cannot set an environment variable for another app's
  process);
- the OS runtime-permission ask repeated at five command sites, so a radio command that did not call
  it (bond, inventory query, GATT I/O) never raised a dialog — it failed on a revoked permission
  instead.

## The shape now

| Layer | Owns | Does not own |
|---|---|---|
| `bleng-host::provider` | constructing every backend (`AppleRust`, `AndroidRust`, `InMemory`), `NotLinked` when this build cannot | knowing the host |
| `init(choice)` (only entry) | setup order: platform preparation → launch marker → `Host::assemble` → `install` | constructing a backend, permission policy |
| `install` (`src/lib.rs`) | adapter lane, `HostState`, `manage`, and the host's permission asker | choosing or building an owner |
| `HostState` | how this host asks for its OS permission (`ask_permission`) | when to ask |
| `submit` / `bond` / `submit_connect`, `initialize` | when to ask (a submission or a snapshot read is a radio use) | the dialog itself |
| `src/android.rs` | three operations: `permission_state`, `request_permission`, `spawn_permission_request` | the check/request split, owner choice, receipts |

## Decisions

### The Android backend is a provider choice

`BackendChoice::AndroidRust` (label `android`, feature `android-rust-backend`) constructs
`AndroidBackend` from `bleng-host`, and answers `ProviderError::NotLinked` on any other
target/feature combination. The plugin's Android dependency is now
`bleng-host = { features = ["android-rust-backend"] }`; its direct `blehub-android` edge is gone.
Constructor failures stay typed (`ProviderError::AndroidRust(BleHubError)`).

### One entry, one setup

`init_android()` is gone. Android apps call `init(BackendChoice::AndroidRust)`, exactly as macOS and
iOS call `init(BackendChoice::AppleRust)`. Setup registers the shipped Kotlin class (which is what
hands the seam the app's `Context`), keeps `Arc<PermissionRequest>`, builds the asker, resolves the
launch marker, assembles and installs. A `dev-fake-backend` build may still name another owner from
the single-use marker; the feature is the opt-in.

### The launch marker is launch policy

`take_requested_owner` now lives next to `install` in `src/lib.rs`, is gated
`all(target_os = "android", feature = "dev-fake-backend")`, and answers
`Result<Option<BackendChoice>, _>`: the file's text is parsed where it is read, a read failure or an
empty file is "no request", and an unparsable name fails setup instead of silently running the radio.
The mechanism is portable (Tauri's app data directory plus plain file IO); the gate is Android
because that is the only platform whose launch cannot name its owner any other way. The
receipt-vocabulary guard was broadened from one file to the plugin's whole `src/`, so it still pins
the marker literal and now also catches any other receipt literal a module might grow.

### Permission is a property of submitting an operation

`HostState` carries the asker (`Arc<dyn Fn() + Send + Sync>`) installed by setup: Android's raises
the dialog, every other platform has nothing to ask. The submission paths call it, so a new command
that goes through `submit` cannot forget it. `initialize` asks too (reading the snapshot is a radio
use). The previous five-name list is retired, together with `request_bluetooth_permissions`, and the
`AppHandle` parameter it forced on `initialize`, `begin_adapter_control`, `begin_scan`,
`begin_connect` and `begin_auto_connect`.

The ask is fire-and-forget: a submission is never parked on a human's tap. The backend reports the
authorization it actually has, and a refusal is not an error.

### `android.rs` is three operations

`PermissionRequest<R>` is an opaque handle (Tauri's `PluginHandle` plus the mutex that keeps one
dialog pending — Tauri stores a single `requestPermissionsCallback`). Its methods are private; the
module exposes `permission_state(app)` (observe), `request_permission(app)` (ask and wait) and
`spawn_permission_request(app)` (ask and do not wait). The `check_permissions` / `request_permissions`
distinction now lives where the two commands do, in `commands.rs`, and the platform module has no
boolean. The reply must hold exactly one declared group; any other arity is a warning and `None`,
never an arbitrary pick from an unordered map.

## Deliberately not done

- `Option<String>` conflates "no Kotlin half" with "the call failed". Both callers react the same
  way (fall back to the adapter snapshot), so a typed variant would only add branches.
- Tauri's command names are string literals; an enum would be a mirror of someone else's vocabulary.
- The ask never waits for the answer (see above).
- The `radio` alias is not pinned in Rust; the single-group check exposes drift without copying the
  Kotlin declaration.
- `take_requested_owner` and the asker have no unit test: both need the Android target, the
  `dev-fake-backend` feature and a real `AppHandle`. Their evidence is the device lane below.

## Evidence

### Offline

| Command | Result |
|---|---|
| `pixi run just tauri::plugin-test` | 30 passed, 1 ignored |
| `pixi run cargo clippy --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --features dev-fake-backend --all-targets -- -D warnings` | clean |
| `pixi run python -m unittest tools.tests.test_receipt_vocabulary tools.tests.test_plugin_jni tools.tests.test_plugin_permissions tools.tests.test_layering -q` | 22 passed |
| `pixi run just fmt` | no changes |

The plugin was also type-checked for `aarch64-linux-android`, with and without `dev-fake-backend`,
using the system (rustup) toolchain: `pixi run just tauri::mobile-check` fails closed because the
pinned pixi toolchain has no Android std, so `cargo check --target aarch64-linux-android` was run
directly.

### Device

Commands:

```sh
cd tests/consumers/tauri-bleng
cargo tauri android init --ci --skip-targets-install
CARGO_PROFILE_DEV_STRIP=debuginfo cargo tauri android build --debug --target aarch64 --apk \
  --config '{"build":{"beforeBuildCommand":"true"}}'
pixi run python -m tools.android.install_apk --device physical --serial 3ac5cc09 \
  --apk tests/consumers/tauri-bleng/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk \
  --log .work/desktop-radio/apk-install.log
pixi run just tauri::android-rust-radio
pixi run python -m tools.tauri_mobile.android_scene --backend fake --plan tests/scenes/adapter.json
```

Results:

| Lane | Outcome |
|---|---|
| `mobile-radio-scan-company`, `mobile-radio-scan`, `radio-gatt`, `mobile-radio-adopt-platform`, `mobile-radio-descriptor`, `mobile-radio-notify` | six `scene=passed`, `radio_sequence_status=0`, `notification=applied` |
| `mobile-radio-background` | `scene=passed notification=applied background=away:12s` |
| `auto-connect` | `scene=passed`, `peer-withdraw` / `peer-return` acknowledged |
| fake marker + in-memory owner (`adapter.json`) | `scene=passed backend=fake` |

Every plan reported `android_bootstrap=installed adapter=poweredOn`. Fixture sessions:
`.work/desktop-radio/session-a-20261203T032237Z`, `…T032421Z`, `…T032450Z`; install log
`.work/desktop-radio/apk-install.log`.

### Review follow-up: retirement bounds the window's submissions

A review of `src/host.rs` found that `operations` (and `bonds`) only shrank when a `wait_*` consumed
an entry, so a window that submitted operations and never waited kept them for the window's whole
life. `take_owner` now clears both maps when the owner retires — no terminal can arrive afterwards,
so the entries cannot complete — and `wait_operation` / `cancel_operation` answer `bleng.closed`
rather than blaming the id (`unknown_operation`) for a submission the shutdown released. A `wait_*`
already in flight is unaffected: it cloned its submission out and observes its lane closing. Pinned
by `waiting_on_a_submission_after_retirement_is_bleng_closed` (plugin tests: 31 passed, 1 ignored).

Pull lanes (`scan`, `subscriptions`, `links`, `companion_presence`) are deliberately **not** cleared:
their deliveries close with the owner, so a pull still answers the truthful lane failure instead of
"no lane".

## Follow-up: one record per fact

A review of the view module (`src/models.rs` at the time; now `src/views.rs`) found that its command
answers reused the protocol's DTOs correctly but
projected two facts in the adapter that the crate split assigns elsewhere, and that one field spelled
the same fact differently from the wire:

| Before | After |
|---|---|
| `MtuView` (adapter) | `bleng_protocol::MtuDto` with `From<MtuInfo>` — a contract type, so it belongs with `AdapterDto`/`DeviceDto` |
| `CompanionPresenceView` (adapter) | `bleng_protocol::CompanionPresenceDto` + `bleng_host::companion_presence` — a supervisor type, so its conversion belongs beside the other runtime→wire mappings |
| `ConnectionEndedView.error` | `…message`, the word `ServerFrame::ConnectionEnded` already uses, so the dashboard's carrier translation is now a field-for-field copy |

`views.rs` keeps the envelopes (operation ids, lane ids, the fields a command already knows) and
the `Project` table; it no longer defines a payload. The two new records are exported by the schema
generator explicitly (`export_tests.rs`), because no frame reaches them and `ts-rs` only walks the
frames' dependency graph.

What this deliberately does **not** do: move `views.rs` into `bleng-protocol`. The views are
Tauri-independent in mechanism but they are one adapter's answer vocabulary (`OperationView`,
`scan_next` items, `StartView.scan`), keyed to commands and cursors the wire does not have; the
protocol's version is compared exactly at `hello`, and a plugin-only change must not invite a wire
bump. The remaining Rust↔TypeScript duplication (hand-written `guest-js` interfaces) is a generation
problem in the plugin, not a reason to relocate the crate.

Verified: `pixi run just desktop::test` (90 passed, including the schema-staleness check), plugin
tests 31 passed, clippy clean, `pixi run just desktop::web-check` and `web-test` (86 passed),
`pixi run just desktop::quickstart-ui` built.

## Follow-up: a subscription lane owns its ids

A review of the three pull lanes found the subscription lane trusting ids it had issued rather than
recording them, and retiring itself when a disable was merely submitted:

| Before | After |
|---|---|
| `subscription_next(connection, session, subscription, characteristic)` echoed the caller's ids | `subscription_next(subscription)` — the entry records the link/session/characteristic at enable, and the answer is built from that record |
| `begin_disable_subscription(connection, session, subscription)` trusted caller ids | `begin_disable_subscription(subscription)` — the link and session come from the lane; an unknown subscription is `no_subscription` |
| the lane was dropped when the disable was accepted | it is retired when the disable *completes*; a failed disable leaves the subscription open and still pullable |

The same review confirmed the other two lanes: `wait_connect` spawns its end watcher after `links.track`, which is safe because `ConnectionLane` retains the end; and retirement ends a live link with `ownerClosed`, so `connection_end` resolves with a real end rather than timing out (a test written to prove the opposite disproved it and was removed).

Verified: plugin tests 31 passed, clippy clean, dashboard typecheck and 86 tests, `aarch64-linux-android`
with and without `dev-fake-backend`, and the device lane — rebuilt APK, `android-rust-radio` 8/8
`scene=passed`, including `mobile-radio-notify`, `mobile-radio-descriptor` and `background`, which
tap Unsubscribe and wait for its log line through the new disable path. Not proven: the
failed-disable branch needs a peer that refuses the CCCD write (`just tauri::radio-ccc-disable-reject`
is the window lane for it).

## Follow-up: one handle per submission

`pending.rs` stored the same command twice for the lane-bound submissions (an erased `OperationEntry`
next to the concrete `PendingCommand`). The rule is now: a variant stores exactly what its own wait
needs, the erased handle is derived, and the enum itself is the handle the adapter holds.

- `Submitted` forwards `cancel` to the erased command (one line; the `delegate` dependency is gone with
  the other forwards). The generic `wait_operation` exit is `Submitted::waitable()`, which answers the
  command to await **and** the subscription a successful disable retires; it exists only for `Plain` /
  `DisableSubscription`, so a lane-bound submission cannot be waited generically at all (and cannot
  name a subscription). The refusal is returned before `finish_generic_wait`, so asking the wrong
  exit cannot spend the id the lane-bound `wait_*` still needs. Both `wait_operation` and
  `cancel_operation` go through the same non-consuming lookup (`HostState::submission`); the former
  `HostState::pending` was a second path to the same entry and is gone.
- The three lane-bound extractors (`into_connect`, `into_scan_start`, `into_enable_subscription`)
  take the clone out of the table and answer the variant's own fields, or the **actual
  `OperationKind`** — the only thing the caller needs for `wrong_operation`. They are `into_` because
  they consume that clone; the table still owns the original, so a refusal spends nothing.
- The lane-bound variants are named for what they hold: `Connect.lane`, `ScanStart.handle` +
  `stop_after_ms` (the request's `millis`, applied after the start confirms), and
  `EnableSubscription.delivery` + `target` (the link/session/characteristic the lane is bound to).
  `DisableSubscription.subscription` is the id its *completion* retires; none of these can be read
  back from the operation type, so each is stored at submission.
- The common handle is `&dyn Pending`: `Pending` carries `kind`, so there is no stored `kind` field
  and no wrapper struct. `Plain` stores the trait object; a lane-bound variant borrows its concrete
  command through `pending()`, so the generic exits clone no `Arc`. `Submitted::plain(command)` is
  the only constructor `commands.rs` needs.
- `Pending` is crate-private and not re-exported; `Submitted` is the handle the adapter holds.
- `take_submission` returns `()`: its `Option` was always discarded, and dropping the `Submitted`
  (with any lane it held) is exactly the retirement the call exists for.

The same pass moved the table's policy out of `commands.rs` and onto `HostState`, so no command call
site can hold half of it:

| Before | After |
|---|---|
| `next_operation()` then `put_submission()` at six call sites | `register_submission(Submitted)` — an id exists only with the entry it names |
| `submission(...).ok_or_else(unknown)` repeated in every command | `submission_or_unknown(operation)` |
| each command matched `Submitted` to pull out its lane, then decided whether a caller deadline spends the id | `into_connect` / `into_scan_start` / `into_enable_subscription` extractors, and `finish_submission(operation, result)` owns the id-spend rule |
| `is_caller_deadline` lived in `commands.rs` next to one caller | it lives beside `finish_submission`, its only reader |

The extractors return `Result<_, OperationKind>`: a wrong verb comes back as its kind, so the call
site names the verb in its refusal (`wrong_operation(operation, kind, "wait_connect")`) and nothing
was consumed. `into_enable_subscription` answers a named `SubscriptionEnable` rather than
a three-tuple — the three fields are read together into `SubscriptionEntry`, and clippy's
`type_complexity` was the same fact stated less legibly. After this pass `commands.rs` contains no
`match Submitted` at all; `rg 'Submitted::'` finds construction sites only.

The second half of the same rule — *a lane is installed with the answer that created it* — moved too,
because each install mutates a `HostState` table while the command also spends a submission id:

| Before (`commands.rs`) | After (`HostState`) |
|---|---|
| `set_scan` + `spawn_bounded_stop` as two adjacent calls | `install_scan(session, handle, stop_after_ms)` — the lane and its deadline are one fact |
| `links.track` + a hand-spawned end watcher | `install_link(connection, lane)` — the connect table and its pump cannot disagree |
| `track_subscription(id, entry)` | `install_subscription(id, entry)` (same rule, named for when it happens) |
| `finish_submission` then `take_subscription` only on success | `finish_generic_wait(operation, &wait, result)` — both tables live in `HostState`, so the disable-retires-its-lane rule does too |

`SCAN_START_TIMEOUT_MS` and the bounded-stop task moved with `install_scan`; `set_scan`,
`take_subscription` and the public constant are gone. `ConnectionEndedView::new` now takes the
contract's `ConnectionId` like every other id in the view layer, so the plugin converts to `u64` in
exactly one place (`LinkRegistry`'s key). After this pass a `wait_*` body is: extract → await →
`finish_submission` → install, with no table access or `spawn` in `commands.rs`.

The host-error projection is single and serializable at its owner: the plugin's `Failure` **is**
`bleng_host::OperationFailure` (re-exported, not copied), so the domain/code table, the JSON shape and
`Display`/`Error` all come from the supervisor; a window still has failures the host cannot name (an
unknown id, a second scan, an idle pull), which are associated functions on `FailureExt`.

Verified: plugin tests 31 passed, clippy clean, `just fmt` no changes, and
`aarch64-linux-android --lib` clean.

## Follow-up: the view module (`views.rs`)

The module holds command **answers**, not domain models, so `src/models.rs` became `src/views.rs`.
Review findings turned into four changes:

- `Project` is a crate-private **consuming projection**, not a `From`: `self -> View` (an associated
  type per verb) followed by `project()` serializing that view for the IPC boundary. It cannot be one
  `Into<Value>` because the shape differs per verb (`Vec<u8>` becomes base64, `GattDatabase` becomes
  `{session, services}`, ids become decimal strings), and the bound has to be nameable over the
  foreign outputs `bleng`/`blehub` hand back. The method is now `into_view`, which says it consumes.
- `ScanEventView::Ended.reason` was a bare `String` while `guest-js` already declared
  `"requested" | "systemSuspended" | "failed"`. It is now the closed `ScanEndReason` enum; the JSON is
  byte-identical, and Rust can no longer emit a fourth word.
- `OperationView`'s doc claimed only interruptible operations return one — every `begin_*` does, since
  the terminal is what is interruptible. `CancelView`'s doc carried a duplicated sentence and a
  redundant `bleng_host::CancelOutcome` path; both fixed.
- Advertisement `services` carry the contract's `BluetoothUuid` instead of pre-flattened strings: it
  serializes as canonical text, so the `string[]` on the wire is unchanged and there is one shape
  fewer to maintain.
- The three lane-bound `Project` impls were only satisfying the blanket bound while the typed waits
  hand-built the same envelopes. `wait_connect`, `wait_scan_started`, `wait_subscription_enabled`
  and `status` now return `into_view()`, so each envelope is written once (the
  `From<NotificationSubscription>` twin is gone with it).
- Every view declares `rename_all = "camelCase"`, and the two tagged lane enums also declare
  `rename_all_fields`, so the module's naming rule is enforced for fields added later instead of
  relying on every field happening to be a single word.

- `StartView` carried `scanning: bool` + `scanSession: Option<String>`, two fields for one fact read
  under two separate locks; a stop between the reads could produce an inconsistent pair (and the
  dashboard silently mapped that to `idle`). It now carries the protocol's tagged `ScanState`,
  built from one `scan_lane()` read. `HostState::scan_session()` is gone.
- `AdapterWatch` had the same split shape for `adapter` + `adapterVersion`: `track` wrote the snapshot
  and the version in two steps, and `status` / `adapter_next` read them in two, so one observation's
  snapshot could be paired with another's version. Both now live under one lock and are answered as
  a pair by `snapshot()`; `latest()` / `version()` are gone.

- `CancelView::new` was a one-line wrapper no other view had, so commands construct the view
  directly. `ScanEventView::from_event -> Option` became `TryFrom<ScanEvent>` (the confirmed start is
  answered with the event itself), and the one-off `stop_reason` helper is inlined into it.

`ScanEndReason` is re-exported beside the other views, so a Rust consumer can name the type of a
field it receives.

Verified: plugin tests 31 passed + 1 ignored, clippy clean, `aarch64-linux-android --lib` clean,
dashboard typecheck + 86 tests, `just fmt` no changes.

## Follow-up: one model for the ABI and the wire

The client protocol carried a second copy of every value type it shipped: `AdapterDto`,
`DeviceDto`, `GattServiceDto`/`GattCharacteristicDto`/`GattDescriptorDto`/`PropertiesDto`,
`MtuDto`, `BondStateDto`, `PlatformDto`, `AdapterStateDto`, `AuthorizationStateDto`,
`PlatformDetailsDto`, `CancelOutcomeDto`, and four request/result enums — each with a `From` impl
that destructured the contract type field by field. The contract records are already the only
canonical shape; the wire copy added a place to forget a field and a second name for one fact.

`blehub` now owns both projections. Two features, off by default:

| Feature | Adds | Who enables it |
|---|---|---|
| `wire` | `serde::{Serialize, Deserialize}` on the contract records, their enums and the ids | `bleng-protocol` (and therefore every Rust host) |
| `ts` | `ts_rs::TS` on the same items | the schema crate only |

A phone build that never names `wire` carries no serde. The ids serialize as **decimal strings**
from one impl per newtype (`ConnectionId`, `GattCharacteristicId`, …), not from a per-field helper;
`BluetoothUuid` serializes as its text; every wire enum's `Display` and serde spelling are now one
implementation of one decision, pinned by `every_wire_value_spells_itself_the_same_way_twice`.

What `bleng-protocol` still owns is only what the client wire adds:

- `ClientRequest` / `ServerFrame`, `PROTOCOL_VERSION`, `ScanState`, `Subscription`;
- closed vocabularies that are **not** BLE facts (`ErrorCategory`, `OperationKind`, `AdoptSource`,
  the supervisor's `ConnectionEndReason` / `NotificationEndReason`);
- `ScanFilters` and `scan_options` — a client-side request predicate with string UUIDs and base64
  bytes, not a mirror of `ScanOptions`;
- the text codec (`to_json` / `parse_request`) and `base64_*`.

`project_gatt` and `cancel_outcome` are gone: a discovery frame carries `Vec<GattService>` directly,
and a cancel result carries `blehub::CancelOutcome`. `bleng-host/wire.rs` now maps only the two
supervisor vocabularies, which genuinely live in a different crate.

The `Dto` suffix was the mirror's marker, so it went with the mirrors:

| Was | Now |
|---|---|
| `ErrorCategoryDto`, `OperationKindDto`, `AdoptSourceDto` | `ErrorCategory`, `OperationKind`, `AdoptSource` |
| `ConnectionEndReasonDto`, `NotificationEndReasonDto` | `ConnectionEndReason`, `NotificationEndReason` |
| `CompanionPresenceDto`, `SubscriptionDto` | `CompanionPresence`, `Subscription` |
| `ManufacturerDataFilterDto` | `ManufacturerDataPredicate` |

The last one keeps a distinct name on purpose: the contract's `ManufacturerDataFilter` holds bytes
while the wire predicate holds base64 text, so two names for two shapes is honest. The other two
collisions are with the **supervisor** (`NotificationEndReason`, `CompanionPresence`) and only meet
in `bleng-host/wire.rs`, which imports the protocol side as `Wire*` there. `ts/` was regenerated, the
dashboard's `DeviceRecordDto` alias and the guest package's re-exports follow the same rule, and no
`Dto` remains in a Rust or TypeScript identifier.

One consequence worth naming: the reviewed Rust API snapshot is extracted from **source text**, so
the nine id newtypes are written out literally rather than generated by a macro. A macro-generated
`pub struct` is invisible to the snapshot, and silently dropping it from a reviewed artifact would
be worse than the repetition.

`ts-rs` is now a **dev-dependency** of `bleng-protocol`, and the `TS` derives are `#[cfg(test)]`: the
schema is a test artifact, so the ordinary test run still compares `ts/index.ts`, while a normal
build — including a phone's — never links `ts-rs` (`cargo tree --target aarch64-linux-android -i
ts-rs` reports the package absent).

Verified on the current tree:

| Command | Result |
|---|---|
| `pixi run cargo test -p blehub -p bleng-protocol -p bleng-host -p bleng-server` | 60 + 11 + 13 (+1 ignored) + 4 + 41 passed |
| `pixi run cargo test -p bleng-protocol -- --ignored` | regenerated `ts/index.ts`; the staleness test then passes |
| `pixi run just tauri::plugin-test` | 32 passed, 1 ignored |
| `pixi run just desktop::test` | 90 passed |
| `pixi run just desktop::web-check` / `web-test` | typecheck clean; 86 passed |
| `pixi run cargo clippy --workspace --all-targets -- -D warnings` | clean |
| plugin clippy (`--features dev-fake-backend --all-targets`) | clean |
| `cargo check --target aarch64-linux-android --lib` | clean |
| `cargo tree --target aarch64-linux-android -i ts-rs` | package absent (dev-dependency only) |
| `pixi run just binding::snapshot-check` / `bleng-snapshot-check` | 3 + 6 reviewed snapshots verified, unchanged |
| `pixi run just fmt` | no changes |

The rename pass re-ran the same gates on the final tree: protocol/host/server tests
11 + (13, 1 ignored) + 4 + 41 passed, plugin tests 31 + 1 ignored, workspace clippy clean,
`aarch64-linux-android --lib` clean, dashboard typecheck clean + 86 tests, workbench and quickstart
`cargo check --locked` clean, `just lint` clean, and the `binding` / `bleng` snapshot checks still
verify 3 + 6 unchanged. `tests/consumers/tauri-bleng/Cargo.lock` and
`examples/tauri-quickstart/Cargo.lock` were refreshed offline: `bleng-protocol` no longer carries
`ts-rs` in a normal build, so both separate workspaces had to resolve the smaller graph once.

Device (OnePlus PHB110, serial `3ac5cc09`, nRF52840 fixture slot a): the workbench APK was rebuilt
from the final tree (ts-rs absent from the dependency graph; 68,965,258-byte debug universal APK) and
installed, then `pixi run just tauri::android-rust-radio` passed all three lanes —
`mobile-radio-scan-company`/`scan`/`radio-gatt`/`adopt-platform`/`descriptor`/`notify`, `background`
(`away:12s`, `notification=applied`) and `auto-connect` (peer withdrawn and returned) — with
`radio_sequence_status=0`. Fixture sessions `…/session-a-20261203T044234Z` and
`…/session-a-20261203T044303Z`.

## Follow-up: one type per runtime fact (`bleng-facts`)

The wire carried second shapes of facts only the runtime could produce: `NotificationEndReason`,
`CompanionPresence` and (under a different name) the connection-end vocabulary. `bleng-host` mapped
them in `wire.rs`; `bleng-protocol` could not depend on the runtime, so a `From` and a `Wire*` alias
were the tax. The facts now live in a data-only crate, `crates/bleng-facts`:

| Fact | Before | After |
|---|---|---|
| operation kind | `bleng_protocol::OperationKind`, imported by `bleng-host` | `bleng_facts::OperationKind`, re-exported by the protocol |
| link end | `bleng_supervisor::ConnectionEndBy::{Operator, Unrequested, Owner}` + wire `ConnectionEndReason` | `ConnectionEndReason::{Requested, Unrequested, OwnerClosed}`, one type |
| subscription end | runtime `Disabled` + wire `Requested` | one enum: runtime variant `Disabled`, serde spelling `requested` |
| companion presence | two identical structs | one struct |

`bleng-facts` mirrors `blehub`'s feature split (`wire` = serde, `ts` = ts-rs), so a phone build still
carries no serde for this vocabulary. `bleng-supervisor` uses the types directly; `bleng-protocol`
re-exports them for the wire; `bleng-host` now depends on `bleng-facts` and **not** on
`bleng-protocol`, and `wire.rs` (three conversions plus their tests) is deleted.

The exported ABI does not change: the FFI views keep their own names (`ForeignConnectionEndBy`,
`ForeignNotificationEndReason`, `ForeignCompanionPresence`) and map from the shared facts, so the
reviewed Kotlin/Swift snapshots verify unchanged. The JSON wire is also byte-identical —
`ts/index.ts` regenerates with the same string values.

`Display` is derived now, not hand-written: `strum::Display` with `serialize_all = "camelCase"`
for the label enums (plus `#[strum(serialize = ...)]` where the wire word differs from the variant:
`NotificationEndReason::Disabled` → `requested`, `NotificationModeRequest::RequireNotification` →
`notification`), and `derive_more::Display` for the ten id newtypes in `blehub`. That deleted the
match boilerplate in `bleng-facts`, `bleng-protocol`, `blehub` and the supervisor's `FailureDomain`;
the pinned vocabulary tests prove every string is unchanged, and both snapshot checks still verify.

Verified on the final tree: `just desktop test` 89 passed + 1 ignored, plugin tests 31 + 1 ignored,
`just lint` clean (workspace clippy + layering), dashboard typecheck + 86 tests, workbench and
quickstart `cargo check --locked`, `aarch64-linux-android --lib` clean, `just fmt` no changes, and
`binding` / `bleng` snapshot checks still verify 3 + 6 unchanged. The separate workspaces' lock
files were refreshed offline for the new `crates/bleng-facts` path dependency.

## Follow-up: the failure projection (`error.rs`)

The audit ended by removing the module's duplicate *data*, not just its wording:

- `Failure` is now `pub use bleng_host::OperationFailure as Failure`, not a four-field copy. The
  shared type already owns the wire spelling (serde behind `wire`, enabled through
  `bleng-host/wire`) and implements `Display`/`Error`, so the plugin has no second struct, no
  `From` field-copy, no hand-written serializer, and no reason for `thiserror`.
- Window-local failures are associated functions on `FailureExt`, an extension trait: the type
  belongs to the host crate, so an inherent impl cannot add them. That is the only reason the trait
  exists; the shared constructors (`new`, `input`, and a new `operation`) are inherent. The three
  delivery errors need no method: `notification_delivery_failure` / `companion_presence_delivery_failure`
  / `bond_progress_failure` already *are* the shared mapper, so the call sites use them directly. The
  remaining constructors stay because each owns a stable `code` (the field front ends branch on);
  inlining them would scatter `bleng.timeout`, `unknown_operation`, … across `commands.rs`.
- `OperationFailure.platform_details` is boxed (the failure is the `Err` arm of every result); the
  FFI view stays unboxed, so the reviewed ABI is unchanged. Its Rust field keeps the precise name
  while the wire field is `platform`.
- `Failure::encode_failed`'s doc said the failure "must not be reported as an operation failure"
  while the constructor assigned domain `operation`. The domain stays (`operation` is the path the
  fault happened on); the doc now says it is a plugin-side projection fault, not a BLE result.
- `wrong_operation`'s message read `"operation 3 is a connect submission, not wait_connect"`, which
  treats a command name as a type. It now reads `"... is a connect submission, so wait_connect cannot
  answer it"`.
- The one-call `submission`/`lifecycle` wrappers are gone; `terminal` and `encode_failed` share one
  private `prefixed(kind)` instead of each formatting the operation name.
- `the_failure_wire_vocabulary_is_stable` now pins the exact key set the guest `Failure` interface
  promises (six domain words, `code`/`message`, `platform` omitted when absent and named `platform`
  on the wire when present). An added shared field fails that test instead of leaking to the wire.
- The phone images do not enable `wire`, so no serde derives land in a radio-only build.

Verified: plugin tests 32 passed + 1 ignored, clippy clean, `aarch64-linux-android --lib` clean,
workspace clippy clean (supervisor `--features ffi` tests 135 + 15 + 22 + 8 + 29 passed), and both
snapshot checks still verify 3 + 6 unchanged.

### The error system across the crates

The audit then crossed the whole path, and the layering holds:

| layer | type | job |
|---|---|---|
| `blehub` | `BleEventError`, `BleHubError`, `CommandDispatchError` | the frozen contract's own categories |
| `bleng` | `BlengError` + private runtime faults | one public taxonomy; private faults map many-to-one |
| `bleng-supervisor` | one submission/delivery error per lane, and `OperationFailure` | the single flat projection (six domains, dotted `code`) |
| `bleng-host` | `HostError`, `ProviderError` | *which boundary* refused, plus the one `From` into the projection |
| surfaces | `ForeignOperationFailure`, the plugin's `Failure`, `ServerFrame::Error` | the same fields rendered per carrier |

- **`OperationFailure` belongs in `bleng-supervisor`.** Its sixteen mappings must see `bleng`,
  `blehub` and the supervisor's own errors at once; `bleng-facts` has no dependencies (it can hold
  the vocabulary, not the table), and the FFI views depend on the supervisor, so moving it to
  `bleng-host` would point an arrow back at the crate that consumes it.
- **`HostError` is not a duplicate of `OperationFailure`.** One is causal (“the producer or the scan
  lane refused this submission”), the other is what the failure is called; collapsing them would
  lose the distinction a caller uses to know what it may retry.
- **`ErrorCategory` (daemon wire) and `FailureDomain` (runtime) stay two sets.** `Protocol` and
  `Identity` are carrier concepts with no runtime analogue, and a category is the request class the
  daemon was executing.

Two real inconsistencies were fixed:

- **Every lane's `Owner` arm now delegates to `From<SupervisorOperationError>`.** The adapter and
  companion-presence lanes used to flatten the supervisor's reason to a sentence
  (`adapter.observation_rejected`), which contradicted the comment above the impls and was the only
  place a structured reason became text. They now report `supervisor.no_active_session`,
  `bleng.busy.scan`, … like the four sibling lanes; the lane-specific `owner_retired` /
  `unavailable` codes stay because the React Native bridge already reports those.
- **The daemon no longer drops the structured code.** `send_host_error` used to send
  `category: host, code: None, message: error.to_string()`, so a socket client could not branch on
  the word a Tauri window or the RN bridge reports. It now projects through `OperationFailure` and
  carries `code`; `category` remains the daemon's request class (`host`, and `connect`/`notify` for
  those two terminals), and it takes `impl Into<HostError>` so a wait terminal's `BlengError`
  projects the same way. `a_companion_association_reaches_the_backend_and_is_refused_honestly`
  pins `bleng.dispatch_rejected.not_supported` on the wire.
- **The daemon's error frame is now the shared failure plus one boundary.** `ServerFrame::Error`
  gained `domain: Option<FailureDomain>` and `platform: Option<PlatformErrorDetails>` (both `null`
  when absent), so a socket client reads the same `domain`/`code`/`message`/`platform` a Tauri
  window and the React Native bridge report. `FailureDomain` moved from `bleng-supervisor` to
  `bleng-facts` (it is pure vocabulary with no runtime dependency), so the protocol can name it
  without depending on the runtime, and the supervisor re-exports it so no consumer changed.
  `send_host_error` fills `domain`/`code`/`message`/`platform` from `OperationFailure`; carrier and
  request refusals send `domain: null, platform: null`. `PROTOCOL_VERSION` moved 6 → 9 (7 added
  `platform`, 8 added `domain`, 9 removed the lane arms below), the generated TypeScript names
  `FailureDomain`, and the two error fixtures pin the shape. The dashboard renders the platform
  identity from `frame.platform` (no longer re-parsed out of `message`) and logs
  `category/domain/code`; the Tauri carrier passes the guest failure's `domain` and `platform`
  structurally.
- **`category` is one axis: the boundary.** It was `protocol`/`identity`/`request` plus the three
  lanes `scan`/`connect`/`notify` and `host`/`adapter`, which conflated *who answered* with *which
  request* and made a connect submission (`host`) and its terminal (`connect`) look unrelated. With
  `domain` on the wire the path is explicit, so the lane arms went: `category` is now
  `protocol`/`identity`/`request`/`host`/`adapter`, the daemon's own validation and every host or
  engine refusal included. A client already knows which request it sent, the family is in `code`,
  and whether it was a refused submission or a failed terminal is in `domain`; splitting `category`
  per family would have duplicated `code` and still not answered that last question.
- **The one-shot client keeps the identity suffix.** `bleng-server/src/client.rs` prints one line
  per refusal, so it composes `PlatformErrorDetails::identity()` when the frame carries a platform
  record. That helper was `fn` and is now `pub` so the daemon client reuses the contract's own rule
  instead of a third copy; this is a deliberate additive Rust public-API change (the Foreign
  bindings are unchanged because an inherent method on a `uniffi::Record` is not exported), and
  `api-snapshots/rust.txt` gained exactly that four-line `impl`. Pinned by
  `an_error_frame_renders_the_platform_identity_the_engine_uses`.

Verified: `bleng-supervisor` lib tests 66 passed (including the new
`an_observation_lane_owner_refusal_keeps_the_supervisors_own_code`) and its `--features ffi`
suites 136 + 15 + 22 + 8 + 29 passed after `FailureDomain` moved to `bleng-facts`; `bleng-server`
42 passed,
`bleng-protocol` 13 + 4 passed (schema-current + fixtures round-trip on the new field),
`just desktop test` 90 passed + 1 ignored (including the client identity test), dashboard typecheck
clean and 86 tests passed, plugin 32 passed + 1 ignored, workbench and quickstart `cargo check`
clean, workspace clippy clean. Snapshots: `bleng-*` verify 6 unchanged; `blehub` verifies 3 with
`rust.txt` carrying the one deliberate `PlatformErrorDetails::identity()` addition (kotlin/swift
unchanged).

## What this does not prove

- **The dialog itself.** The lab phone pre-grants `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT` (`pm grant`),
  so `request()` returns at the `granted` check and no dialog is shown. These runs prove the call
  path and the assembly, not the human "Allow" tap or a denial.
- iOS and desktop behaviour: the asker is a no-op there and was not re-run.
- Radio behaviour beyond the eight plans and the 12 s away window; no soak or Doze claim.
- The fake run proves marker consumption and in-memory assembly, not radio.
- Any release, ABI-freeze or packaging claim.

## When to revisit

Treat the shape as settled until one of these is true: an operation must wait for the permission
answer before it is submitted; a second `@Permission` group is declared; a custom rationale or
guidance UI is needed (that belongs in Kotlin); or another platform gains an OS dialog of its own.
Otherwise a new command only needs to go through `submit`.

## References

- `integrations/tauri-plugin-bleng/src/lib.rs` — entry, setup, `install`, `take_requested_owner`
- `integrations/tauri-plugin-bleng/src/android.rs` — the permission bridge
- `integrations/tauri-plugin-bleng/src/host.rs` — `HostState::ask_permission`
- `integrations/tauri-plugin-bleng/src/commands.rs` — `submit` / `bond` / `submit_connect`
- `crates/bleng-host/src/provider.rs` — `BackendChoice::AndroidRust`
- [`../cross-cutting/backend-ffi-seams.md`](../../../research/cross-cutting/backend-ffi-seams.md),
  [`tauri-mobile-bootstrap.md`](../../../research/integrations/tauri-mobile-bootstrap.md),
  [`tauri-and-react-native-adapters.md`](../../../research/integrations/tauri-and-react-native-adapters.md)
- `tests/consumers/tauri-bleng/APP.md`, `integrations/tauri-plugin-bleng/README.md`
