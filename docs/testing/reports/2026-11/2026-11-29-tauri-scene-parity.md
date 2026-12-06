# Tauri scene parity: inventories, auto-connect, and peer-decided write faults

Date: 2026-11-29. Scope: three fake-backend plans and two Android peer-fault lanes, closing the
scene-breadth gap recorded against the RN workbench. No BLE semantics changed.

## Added

| Plan | What it proves |
|---|---|
| `devices-query.json` | after a link is up, the `connected` inventory contains that peer (a read-only record, not a capability) |
| `devices-kinds.json` | with no peer and no link: `bonded` answers with an empty list, and `companion` is a typed refusal (`query_devices(companion)`) rather than a silent empty answer |
| `auto-connect.json` | the standing-link toggle reaches the backend; the dev fake refuses with its own wording (`the dev fake cannot model a standing auto-connect link`) and no link is created |
| `mobile-radio-write-reject.json` | the peer refuses an armed write; the Android App reports the platform's ATT status 14 and the value is unchanged |

The dashboard gained one pinned surface, `data-testid="auto-connect"`, on the existing checkbox.
The plan guard (`tools/tests/tauri_mobile/test_scene_plans.py`) now enforces it like any other
`id`.

Two host recipes were added, mirroring the desktop write lane but driving the phone:

```sh
pixi run just tauri::android-write-reject   # fixture: winner=REJECT, after == before
pixi run just tauri::android-write-commit   # fixture: winner=COMMIT, after == the written byte
```

## Evidence

Fake backend, real window (macOS) — all fourteen plans:

```text
scan 0.7s · scan-filter 5.3s · cancel-connect · gatt · io · io-hex · notify · descriptor
link-facts · bonds · adapter · devices-query · devices-kinds · auto-connect
→ 14/14 passed
```

iOS simulator, in-process, in-memory backend — the same fourteen plans:

```text
ios_scene=passed for all 14 (scan … auto-connect)
```

Android, physical device (OnePlus PHB110), rebuilt APK:

```text
tauri::android-write-reject
  android_bootstrap=installed adapter=powered_on scene=passed device=3ac5cc09
  desktop-write-reject=rejected role=read-write handle=0x0027 winner=REJECT
    outcome=INJECTED_REJECT before=00 after=00

tauri::android-write-commit
  android_bootstrap=installed adapter=powered_on scene=passed device=3ac5cc09
  desktop-write-reject=committed role=read-write handle=0x0027 winner=COMMIT
    outcome=COMMITTED before=00 after=78
```

The two receipts are separate on purpose: the scene says what the App reported, the fixture says
what the peer did, and neither side claims the other's fact.

## Defects and differences this exposed

1. **The App's refusal wording differs by platform.** CoreBluetooth reports `att 14`; the Android
   backend reports `status 14`. A single plan asserting `att 14` timed out on Android even though
   the peer had refused (`winner=REJECT`). The mobile plan now asserts its own wording; the macOS
   plan keeps `att 14`. Normalising the backend message would be a product change, not a test fix.
2. **A stale built app is a fake witness.** The iOS scene lane embeds the dashboard at build time;
   running it after a UI change without rebuilding drives the previous UI and can pass on facts
   the new surface no longer has (observed: `auto-connect` "not found" against a stale bundle, while
   the same plan passed on macOS). `tools/tauri_mobile/ios_scene.py` now refuses to run when the
   app is older than `frontends/dashboard/dist/index.html`, with the rebuild command in the error.
3. A fixture left running from an earlier scene makes the fault lane fail by name ("cannot reuse a
   running nRF52840 fixture … stop it explicitly first"); that is the provider refusing to adopt a
   foreign session, not a scene failure.

## Not proven

`ccc-*-reject` descriptor refusals, `passive-disconnect`, `connect-failure`, and iOS
physical-device RF. The first two need a fixture coordination mode the Tauri lane does not use
yet; the last needs a signed phone.

## Follow-up: indication and disconnect (closed)

Two more gaps were closed after the run above.

- **`disconnect`** — a fake-backend plan: connect, Disconnect, then assert the connection view is
gone *and* the App logged `disconnected: <id>`. It runs on macOS and the iOS simulator (15/15).
- **`indication`** — a radio plan against the fixture's **indicate-only** `fff50000`, with the
  fixture's `indication` coordination mode writing the `indications` characteristic. Android real
  device: `subscribed 25 → indication`, value applied, unsubscribe, `scene=passed`. The macOS plan
  exists (`radio-indication`) but is not claimed: the desktop lane has no host-action step to
  write the fixture's coordination marker while the window subscribes.

Findings:

1. **Android refuses strict indication on a dual-property characteristic** — measured:
   `NotSupported: strict Indication is unsupported on a dual-property Android characteristic`.
   The fixture's `fff20000` is read/notify/indicate; the plan therefore targets `fff50000`
   (read/indicate). The dashboard also gained a mode toggle for characteristics that support
   both, but the scene uses the unambiguous one.
2. **A `wait` without `timeout_ms` is an immediate assertion**, and `host-platform` once lost a
   race with the first render on iOS (`count: 0` at 0 ms). Every `host-platform` wait now carries
   a 10 s bound; the 15-scene iOS suite passed afterwards.
3. **A UI change needs both apps rebuilt** — the Android APK was still the previous dashboard and
   `subscribe-mode` was not found; after a rebuild the plan reached the backend. The iOS tool
   refuses a stale app by mtime, and the Android lane relies on the documented rebuild step.

## Follow-up: passive disconnect and refused connect (closed)

Two more gaps closed, and both needed a *peer*, not a host action. `crates/blehub-fake` gained two
advertised-only-when-filtered peers, so the offline lane can now exercise the two ends a real peer
can produce without a radio:

| Peer | service filter | Behaviour |
|---|---|---|
| `99` `FakeFlakyPeer` | `fd9a0000-…` | connects, then drops its own link (`link ended (unrequested)`) |
| `96` `FakeRefusingPeer` | `fd9b0000-…` | the connect command itself fails (`Connection: the peer refused the connection`) |

The unfiltered scan still reports exactly one peer, so every existing `count: 1` assertion holds.

**This closed a real product defect.** The first `passive-disconnect` run failed on a fact that is
not a test artifact: the window logged `link ended (unrequested): 2` **before** `connected: 2`.
A link that dies the instant it is up can reach a window as *ended, then connected* — because the
connect receipt is an invoke response and the end is a Tauri event, two carriers with no order
between them — and the reducer then leaves a dead link on screen forever. Waiting longer did not
help: the view was re-added after the end and stayed.

Fix, at the boundary that owns the contract: the plugin now emits a link's **`connected` fact
itself**, on the same topic as its `ended` fact (`bleng://connection`, payload
`ConnectionEventView`), before it spawns the end watcher. Both facts are one ordered emit stream,
so ordering is structural rather than a race. The connect receipt (`wait`) still names the link but
is no longer how a window learns it is up; `guest-js` exposes `watchConnections`, replacing
`onConnectionEnded`. A plugin unit test (`a_link_that_dies_immediately_still_reports_connected_before_ended`)
pins the order on a mock runtime.

Evidence after the fix — the whole fake lane, derived from the scene files themselves (any plan
whose stem is not `radio-*`/`mobile-radio-*` runs on the fake backend, and a guard test keeps that
invariant):

```text
pixi run just tauri::scenes
  adapter · auto-connect · bonds · cancel-connect · connect-failure · descriptor
  devices-kinds · devices-query · disconnect · gatt · io · io-hex · link-facts · notify
  passive-disconnect · scan · scan-filter
  → 17/17 passed, every receipt `resources at exit: {}`

pixi run just tauri::ios-scenes   (iPhone 17 Pro simulator, rebuilt app)
  → 17/17 ios_scene=passed, same scene list, same backend
```

The three scene lists (`tauri::scenes`, `tauri::ios-scenes`, and the guard test) no longer embed
names: each iterates `scenes/*.json` and skips the `radio-*`/`mobile-radio-*` prefixes, so a new
fake plan is picked up by existing.

## Follow-up: the catalog derives its own differences (closed)

`tools/scenes/catalog.py` no longer keeps hand-written `MUST_ALIGN` / `INTENTIONAL_LANE_SPECIFIC` /
`PLANNED_GAPS` lists. A row's own `reason` (intentional one-lane) or `gap` (what closes it) is the
disposition; `shared` is "both lanes listed", and a one-lane row with neither is `unclassified` and
fails `tools/tests/test_scene_catalog.py`. `MUST_ALIGN` is the derived set of shared rows. Today:
**16 shared, 10 intentional, 2 gaps** (`ccc-enable-reject`, `ccc-disable-reject`).

## Still not proven

- **`ccc-enable-reject` / `ccc-disable-reject`** — the fixture modes that hold and refuse a CCC
  write (`ccc_disable_reject.py`) are self-driving BTP Central transcripts, not a hold an external
  Central can interrupt; running either against the webview App needs a new host actor that plays
  that transcript. Both stay listed as gaps, with the condition that closes them on the row itself.
- **`radio-indication` on macOS** — the plan exists; the fixture's `indication` mode writes the
  `indications` role on request, and the desktop lane still needs the mid-scene host step to write
  that marker while the window subscribes. Android's `mobile-radio-indication` passes.
- iOS physical-device RF (needs a signed phone).

## API surface and lane shape (same day)

The guest package was renamed `@blengine/tauri-bleng` (it had only ever been a path alias called
`@bleng/plugin`, and the scope now matches `@blengine/react-native-bleng`), its 28 commands are
the JS function names in snake_case and the same word order (`begin_scan` ↔ `beginScan`,
`stop_scan` ↔ `scan.stop`), and the two streams became **pull cursors**
(`begin_scan`/`scan_next`/`stop_scan`, `begin_subscription`/`subscription_next`/
`disable_subscription`). That is the RN adapter's shape: the host lane already owns a bounded,
fail-closed backlog, so the plugin no longer spawns a pump and a second buffer. A second
outstanding pull is `busy`; a quiet lane is `timeout`; overflow ends the lane as `overflow`.
Only `bleng://adapter` and `bleng://connection` remain events, because they are snapshots.

Renaming the commands exposed a real ACL gap: `permissions/default.toml` still listed the old
`allow-*` names, so every renamed command was refused at invoke time with a plain string (which
the sample surfaces as `error [adapter/closed]`). It is generated from `commands.txt` but the
`default` set is hand-written; it now lists the 28 current names.

Evidence: `tauri::plugin-test` 17, `desktop::web-gate` 67 (including two new transport tests:
one asserts `connected` comes from the event stream, one pumps a scan lane to its terminal),
`tauri::scenes` 17/17, `tauri::ios-scenes` 17/17 on the rebuilt simulator app.

## The desktop lane gets its consumer

The Playwright browser suite lived in `frontends/dashboard/e2e` while spawning the
`bleng-desktop` binary — a UI package depending on `examples/`, which the layering rules forbid —
and its binary lookup still named `blehub`. It now lives in `tests/consumers/desktop`
(`desktop::desktop-e2e`, 7/7 against the real daemon), runs from its own pnpm project, and the
dashboard keeps only its unit/component tests. See the ownership audit in
`docs/research/cross-cutting/testing-layer-responsibilities.md`: every `tests/` tree still has a
live entry point, and nothing was deleted for symmetry.

## Shared scene plans (second pass)

The plans moved out of the Tauri consumer into `tests/scenes/` — lane-neutral data with a
`README.md` describing the store and the two naming rules (`radio-*` / `mobile-radio-*` need
hardware; everything else is fake-lane). Three drivers now execute the same files:

| driver | lane | receipt |
|---|---|---|
| `tests/consumers/tauri-bleng/src/scene.rs` | Tauri webview, and the mobile in-process lanes | a JSON file per scene |
| `tests/consumers/desktop/e2e/plan.ts` | real Chrome against `bleng-desktop serve` | a Playwright attachment |
| `tools/tests/tauri_mobile/test_scene_plans.py` | structure, ids and the fake-lane rule | test output |

Two plan assertions were carrier-specific and became facts instead: `cancel-connect` waits on
`BLeng operation was cancelled` and `connect-failure` on `the peer refused the connection` (both
carried verbatim by either carrier), rather than on `error [adapter/connect]`, a label only the
plugin carrier composes.

Evidence: `desktop::desktop-e2e` 24/24 (7 carrier specs + the 17 plans, each `scene=passed` in the
browser), `tauri::scenes` 17/17 and `tauri::ios-scenes` 17/17 from the same store.

A reverse-reference guard landed too (`tools/tests/test_layering.py`): every `Cargo.toml` and the
dashboard's path aliases are checked, so `crates`/`platforms`/`integrations`/`frontends` cannot
depend on `examples/` or `tests/consumers/`, `integrations`/`frontends` cannot reach `tests/` at
all, samples cannot depend on tests, and a `crates` dev-dependency on `tests/` is limited to
`tests/support/`.

## API reference, rewritten against the RN shape

`integrations/tauri-plugin-bleng/API.md` (and `API.zh.md`) now follow the React Native
reference's structure: contents, quick start (six steps, notifications included), beyond the quick
start, five rules, the three-shape model with a diagram, capabilities at a glance, session/App
wiring with a React pump, **common tasks**, then one section per capability, failures, bounds,
platform notes and "not in this API". The common tasks are the flows a caller cannot infer from a
command table: keep listening to notifications, notice a link that ended by itself, reconnect
after a passive loss, show a refused connect, and run a bounded scan that cannot hang.

The React Native reference gained the matching `## Common tasks` section (its quick start now has
the notification step it was missing), so both surfaces answer "how do I keep listening" the same
way: the loop is the listener, `timeout` is idle, `ended` is terminal.

Both guards grew: the Tauri docs test now requires the common-task sections, the cursor wording,
the renamed stream commands and the failure shape in both languages; the RN test still pins every
capability and the await-layer claims.

## Reattach, the retained end, and the write receipt (third pass)

**The documented "reload loses the end" was wrong, and the real gap was narrower.** The earlier
paragraph said an existing link's end is not pushed to a reloaded window. The fact is the
opposite: the end watcher is spawned at connect time and the topic is app-wide, so a listener that
subscribes *after* the link exists still receives the live end
(`a_late_subscriber_still_gets_the_end`). What can be lost is a narrower slice: an end that happens
while **no** listener exists (between a reload and the new subscription). That is now closed by a
retained answer.

- New command `connection_end` / `connectionEnd(connection, timeoutMs?)`: the retained end of one
  link, bounded to the last 32, re-readable, and the same shape RN exposes as
  `connection.awaitEnd`.
- The watcher now records the end **before** forgetting the connection, so a concurrent pull can
  never observe "not live and no end" (that ordering was a real race, caught by
  `the_end_is_retained_for_a_window_that_missed_it`).
- The dashboard reads it once per restored link on `hello` with a zero budget, so a reload recovers
  an end it missed (`transport.test.ts` covers the call and the frame).
- `28 → 29` commands; `permissions/default.toml` and the docs table updated.

**`with_response` is the ATT write type, not our invention.** `with_response` is a Write Request
whose ATT layer answers `ATT_WRITE_RESPONSE`; `without_response` is a Write Command with no answer.
Either receipt means the write reached the peer's GATT server, so the docs now say the read-back is
an *application-level* check (`requested`/`reported`, not a BLE guarantee) and that reads have no
such choice. The RN reference (EN/zh) gained the same paragraph.

**Common tasks added on both surfaces:** a radio that turns off while a link is up, a permission
denial followed by a grant, a consumer that fell behind (`overflow`), cancelling an in-flight
connect, two links at once, and write-then-verify.

**Why Tauri has `watch*` and RN does not.** RN returns per-capability handles, so a connection's end
is a retained method on that handle (`awaitEnd`) and the adapter is a lane. Tauri returns ids, so
the ordered `connected → ended` stream is a window topic; its per-link pull is now
`connectionEnd`. The adapter stays a topic because it is a window-global snapshot with nothing to
bound — documented under "Not in this API", including how to wrap it in pull semantics if a caller
wants that.

Evidence: `tauri::plugin-test` 21 (4 new: late subscriber, retained pull, waiting pull, unknown
link), `desktop::web-gate` 68, `tauri::scenes` 17/17, `tauri::ios-scenes` 17/17 on the rebuilt
simulator app, `desktop::desktop-e2e` 24/24, `tauri::gate` green, tools 1180.
