# `bleng-protocol` / `bleng-host` design audit (2026-11-28)

Scope: a design read of the two non-frozen library crates that every desktop front end goes
through, plus the adapter state they feed. No ABI snapshot moved; no `PROTOCOL_VERSION` change.

Result: five defects fixed (two of them user-visible), four pieces of doc drift corrected, one
gap recorded as open with its evidence. All gates listed at the end were run after the changes.

## Fixed

### 1. `parse_request` exposed a framing error from the data crate

`bleng-protocol` is data — schema, labels, one text form. It also owned `FrameError`, whose
variants are `Io`, `InvalidLength` and `Json`, i.e. *framing*. Only `bleng-server` ever produced
`InvalidLength`, and only `bleng-server` ever consumed the type; the protocol crate was carrying
a carrier's error type so that a pure-schema consumer could see how a byte stream failed.

Fixed: `FrameError` lives in `crates/bleng-server/src/frame.rs` (where it is constructed and
where the length prefix belongs), holding `Json(serde_json::Error)` instead of a re-stringified
detail, and `bleng_protocol::parse_request` returns `serde_json::Error`. The protocol keeps the
part it owns — *which* shape a message has — and the carrier keeps the part it owns — what to do
with a message that has none. `bleng-protocol`'s dependency list is unchanged and still contains
no codec (no `tokio-util`, no `bytes`).

### 2. The operation slot could keep a dead `cancel` target

`crates/bleng-host/src/operation.rs` recorded the in-flight operation with `slot.set(...)` before
a wait and cleared it with `slot.clear()` after. A wait is a future: when it is dropped instead of
finishing — a front end that disconnects, a task the runtime cancels — nothing after the `await`
runs, so the slot kept reporting an operation that no longer existed as the one `cancel` should
interrupt. The daemon cannot tell that answer from a live one: it would report
`cancel_result{cancelled:true}` for an operation that was already over.

Fixed: `OperationSlot::record(op)` returns a `SlotGuard`; dropping it releases exactly that
recording (token-scoped, so a late or nested drop cannot erase a newer one). Every host method and
the daemon's three self-awaited operations (`connect`, `scan_start`, `subscribe`) now hold the
guard across the wait and release it where the old `clear()` sat, so the release point did not
move — only the paths that used to be uncovered are covered.

Evidence: `crates/bleng-host/src/lib_tests.rs` gained
`a_dropped_recording_leaves_the_slot_empty` and `a_stale_guard_does_not_release_a_newer_recording`.

### 3. The plugin reported the radio as of assembly time

`Host::adapter_snapshot()` is the state at assembly; the host owns no pump, by design. The plugin's
`status` and `initialize` returned it verbatim, so a `set_adapter_enabled` was answered correctly
(op the accepted) while the next `status` still showed the old radio state. The plugin now keeps
the newest observation its own adapter lane delivered (`HostState::track_adapter`, seeded from the
assembly snapshot when an owner appears) and `start_view` reads that.

Evidence: `integrations/tauri-plugin-bleng/src/lib_tests.rs`:
`status_reports_the_adapter_the_owner_last_observed` (toggle → poll `status` → `powered_off`).

### 4. Stale module docs after the structural move

- `crates/bleng-host/src/apple.rs`, `provider.rs`: the launcher is in
  `crates/bleng-host/apple-launcher/`, not `platforms/apple` (that package is the backend, and is
  also built into the mobile App).
- `crates/bleng-host/src/session.rs`: \"will eventually be the Swift backend\" — it is.
- `crates/bleng-protocol/README.md`: the `JsonCodec`/`ServerCodec`/`ClientCodec` row described
  types that had already moved to `bleng-server`.
- `crates/bleng-host/README.md`, `docs/research/cross-cutting/desktop-request-cancellation.md`:
  `slot.set`/`slot.clear` → `slot.record`/`drop(guard)`.

## Documented rather than changed

### `ServerFrame::Error.category` stays an open code

The daemon answers `protocol`, `identity`, `request`, `connect`, `notify`, `scan`, `host`; an
adapter that projects a command failure onto the same frame carries its own vocabulary
(`scan_active`, `unknown_operation`, `closed`, …). The dashboard switches on it and treats
`protocol`/`identity` as fatal.

A closed Rust enum would be wrong here, not merely stricter: the plugin's codes are *not* a subset
of the daemon's, and the same field carries both, so any front end would have to widen it back to
`string` — while the enum would silently claim the daemon's vocabulary is the whole one. What the
field needed was the rule, which is now written on the variant: a category is a short code from
whichever boundary answered, and a new spelling is a wire decision.

### `MAX_FRAME_BYTES` stays in the protocol

It reads like a codec constant, but it is a bound on the wire's text form that three places must
agree on (byte-stream length prefix, WebSocket message size, a client that would build something
larger). It now says that where it is defined instead of being an unexplained `64 * 1024`.

### 5. A user-initiated disconnect was attributed `unrequested`

`ConnectionLane::expect_operator_disconnect` is the marker that makes a link end
`ConnectionEndBy::Operator` instead of `Unrequested`. It had exactly one caller in the whole tree —
the UniFFI connection view (`crates/bleng-supervisor/src/ffi/connection_view.rs`), i.e. the React
Native path — and that caller marked the lane **after** the submission returned, which the platform
may beat with the terminal it caused. Every other path (the daemon, the CLI, the Tauri plugin, the
scenes) went through `SessionSupervisor::begin_disconnect`, which could not see a lane at all: the
supervisor holds no projection reference. So on those paths a user-requested disconnect was
reported as `by: unrequested` — a wrong fact in the one place a user diagnoses a link — and a
library-only build reported the marker as dead code.

Fixed. The seam is the supervisor, because that is where every disconnect is submitted:

- `begin_disconnect` now marks the owner's connection lanes **before** the submission. Order
  matters — the platform may publish the resulting terminal while the command is still in flight,
  and attribution is decided when that event is offered, not when the command returns. The UniFFI
  view's own late mark was removed: one owner of the fact, in the right order.
- The mark carries the **connection id**, not a flag: `LaneState.operator_disconnect:
  Option<ConnectionId>`. A lane tracking a different link ignores it, and a lane still `Connecting`
  remembers it and attributes its terminal only if that is the link it binds to. `transition`
  compares the mark with the ending connection, so "this capability asked" and "this link ended"
  are the same statement instead of two that can drift.
- A lane whose end is already retained still keeps it: the first terminal is the truth.

Evidence: `crates/bleng-supervisor/src/tests/connection_delivery.rs` (mark for another connection
is ignored; a mark while `Connecting` only attributes the matching link),
`crates/bleng-host/src/lib_tests.rs::a_disconnect_through_the_host_is_attributed_to_the_operator`
(the real submission path through the fake backend) and
`integrations/tauri-plugin-bleng/src/lib_tests.rs::a_disconnect_reaches_the_window_as_the_operators_request`
(the event a window actually receives). The reviewed BLeng API snapshots are unchanged (the
marker and the new projection method are `pub(crate)`) and `binding bleng-snapshot-check` passes.

What did **not** change: the daemon still answers `Disconnected` and sends no `ConnectionEnded`
frame for a disconnect it was asked to perform — that is its own UX choice, and it now agrees with
the attribution instead of relying on a second, unrelated condition (`present == false`).

## Open gaps (recorded, not fixed)

### 1. A bounded scan is stopped by its own timer even if the caller cancelled the start

`integrations/tauri-plugin-bleng/src/commands.rs::spawn_bounded_stop` sleeps `millis` and then
stops the scan only if that session is still the window's live lane (`take_scan_if`). So the timer
can never stop a *newer* scan, and a cancelled scan start never becomes a running scan. It is
fail-closed by construction; recorded here so the next reader does not have to re-derive it.

### 6. The wire vocabulary was split between enums and loose labels

Requests carried typed enums (`WriteTypeDto`, `ConnectionPriorityDto`, …) while every *answer* that
named a closed set carried a `String` produced by a free `*_label` function. Two consequences:

- the generated TypeScript gave consumers `state: string`, `priority: string`, `kind: string`, … so
  a front end's `switch` was unchecked and a typo in the daemon was invisible until it reached a
  screen;
- the two vocabularies that `bleng-supervisor` owns (`ConnectionEndBy`,
  `NotificationEndReason`) had **no** label here at all, so `bleng-server` and the Tauri adapter each
  spelled the same three words in their own `match`.

Fixed, with one rule: **every closed set that the contract owns is an enum in this crate** —
`PlatformDto`, `AdapterStateDto`, `AuthorizationStateDto`, `BondStateDto`, `NotificationModeStateDto`
(new; the request-side `NotificationModeDto` may say `platform_default`, an answer never can), and
`Display` + `From<contract>` added to the existing `ConnectionPriorityDto`/`DeviceQueryKindDto`.
`Display` is the single spelling, `serde` emits the same text, and
`every_wire_value_spells_itself_the_same_way_twice` pins both plus uniqueness per family. Frames
carry those enums; `ts/` now exports literal unions and the guest-js views use them, so the
dashboard's comparisons are checked instead of remembered.

The two facts the **engine host** owns got the same treatment — `ConnectionEndByDto` and
`NotificationEndReasonDto`, so `ConnectionEnded.by` and `NotificationEnded.reason` are closed sets on
the wire too — with one difference: their source enums live in `bleng-supervisor`, which this crate
must not depend on (that would put `tokio` and the `ts-rs` proc macro under every supervisor build,
including a phone's). The conversion therefore lives in `crates/bleng-host/src/wire.rs`
(`connection_end_by`, `notification_end_reason`): one exhaustive match beside the re-exports of those
types, called by the daemon's frames and the adapter's event. That removed the last three copies of
these words (the daemon's map, the plugin's event map and the plugin's inline match) without an ABI
move.

**The last enum-as-string on the wire.** `cancel{operation}` and `cancel_result{operation}` carried the
operation kind as a string, so the dashboard's "what am I waiting for" (`pending`) was a bare
`string` and the daemon compared strings. It is now `OperationKindDto` (19 arms, one per BLeng
operation a host can submit): `InFlightOperation::kind()` *returns* it, so `bleng-host`'s mapping
and the wire's spelling are the same code, and `OperationSlot::kind()` hands typed values to the
daemon. An unknown name is now a parse error instead of a silent "mismatch", which is the honest
answer — a client sending one does not speak this vocabulary. `Error.category` is the only
enum-shaped field still spelled as a code, by design.

**One shape per fact, where the fact is the same.** The adapter snapshot was the only field-for-field
duplicate left: `ServerFrame::Adapter { state, scan_authorization, connection_authorization, name }`
and the plugin's `AdapterView` had identical fields, and both spelled the conversions separately.
Now `AdapterDto` is the one struct — `From<&AdapterSnapshot>` (destructured, like `DeviceDto`), the
`adapter` frame carries it with `#[serde(flatten)]` so the JSON stays `{"type":"adapter","state":…}`,
and the plugin returns it from `initialize` and emits it on `bleng://adapter`. `AdapterView` is gone;
guest-js keeps the name as a type alias, because it is published API.

Two things were checked rather than assumed: a flatten inside an internally tagged enum serialises
into the same map (so key order and bytes are unchanged — the exact-JSON test pins that), and ts-rs
inlines the flattened fields *and* can export the named type when it is listed as a third root
(`export_tests.rs`), so a host can still name `AdapterDto`. A new shared fixture
(`fixtures/frame/adapter.json`) is parsed by both languages, which is also the deserialisation path
for a flattened variant — the one serde treats differently from serialisation.

**Why the concepts were not moved down into `blehub`.** That was the alternative on the table: one
enum shared by supervisor and wire, nothing to map. It was rejected because `ConnectionEndBy::Owner`
and `NotificationEndReason::OwnerClosed` are *host lifecycle* facts ("the owner retired, so
observation ended"), not BLE facts, and `blehub` is the frozen BLE contract: the move would have put
a host notion in the engine's ABI, changed the reviewed snapshots of two package lines, and made
`bleng-supervisor`'s public API depend on a rename in the contract. Mapping at the boundary is what
this crate already does for every contract enum (`AdapterState` → `AdapterStateDto`); only the home
of the `From` differs, because the source type is one layer up. `Error.category` remains a code, by
design (it carries adapter codes as well as the daemon's).

The wire bytes did not change — `{"state":"powered_off"}` is the same string it always was — so
`PROTOCOL_VERSION` stays 3 and the fixtures needed no edit. 81 protocol/host/server/CLI tests, the
plugin's 15, the dashboard's 52 and the fixture suite all pass unchanged apart from comparisons that
now go through `Display`.

## Additional slice in the same pass: the mobile owner seam

`examples/tauri-mobile` gained the one function a platform bootstrap calls,
`install_owner(app, backend, label)`: it assembles the owner through `Host::assemble_with` and hands
it to `tauri_plugin_bleng::deliver_backend`. That replaces the doc comment that said "the next slice
will do this" with a tested contract — one delivery accepted, a second refused (`owner_active`), a
delivery after shutdown refused (`closed`) — driven through the real plugin setup hook under
`tauri::test::MockRuntime` (`pixi run just desktop::mobile-test`). The platform half (Swift
`@_cdecl` + `CBCentralManager`, Kotlin `BluetoothManager`, manifest/plist keys, the human
`tauri ios/android init`) is specified in
[`docs/research/integrations/tauri-mobile-bootstrap.md`](../../../research/integrations/tauri-mobile-bootstrap.md)
and remains unproven, because no Xcode/Gradle project exists here. The cross-checks for
iOS/Android targets still pass with the host toolchain.

## Gates run after the changes

```text
pixi run just desktop::check          # 0 errors, 0 warnings
pixi run just desktop::test           # 80 passed, 1 ignored
pixi run just desktop::lint           # no issues
pixi run cargo test --offline -p bleng-supervisor                  # 55 + 22 + 8 + 29
pixi run cargo test --offline -p bleng-protocol -p bleng-server    # 10+4, 40
pixi run cargo test --offline --manifest-path integrations/tauri-plugin-bleng/Cargo.toml  # 15 passed
pixi run just desktop::plugin-lint    # 0 errors
pixi run just desktop::mobile-test    # 3 passed, 1 ignored (doc)
pixi run just desktop::web-gate       # 52 passed (4 files)
pixi run just desktop::scenes         # 11/11
pixi run just desktop::web-e2e        # 7/7
pixi run just binding snapshot-check        # 3 reviewed snapshots verified
pixi run just binding bleng-snapshot-check  # 6 reviewed snapshots verified (32 package tests OK)
pixi run just binding freeze-inventory-check
cargo check --manifest-path examples/tauri-mobile/Cargo.toml --target aarch64-apple-ios    --lib
cargo check --manifest-path examples/tauri-mobile/Cargo.toml --target aarch64-linux-android --lib
```

Not run: the macOS Apple window (`desktop::app-run apple` needs the TCC prompt a person must
answer) and any RF lane. Nothing in this change touches the radio path — the fake, the daemon and
the plugin's mock-runtime tests are the evidence.
