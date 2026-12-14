# Scene-plan architecture: what RN and Tauri share, and what they cannot

> Historical design from November 2026. RN, Flutter and Tauri now run the standard scenes inside the app. See the [current mobile runner and receipt contract](../../testing/mobile-scene-lanes.md) for supported commands and file names.

Date: 2026-11-29. Status: decision record. It answers three questions: is the Tauri React UI
tested like RN's, does RN also use a scene JSON, and can the two lanes share one plan format.

## The shared contract (already true)

Both consumers run a **host-owned declarative plan over the App's pinned machine surface**:

- the plan is data, written on the host, and the App embeds none;
- a step is a bounded wait, a tap, a read, or a host hand-off — never a coordinate, a scroll or a
  scenario decision;
- the driver returns a receipt; the host owns the lease, the fixture, cleanup and the verdict;
- a pass means "this plan observed these facts", not RF, resource-zero or a release gate.

That contract is what makes the two lanes recognisable as one idea. It is documented separately
for each because the surfaces are different.

## RN

- **Plans are Python builders that serialize to JSON** (`tools/rf/plans.py`). The
  host writes the plan (`BLEHUB_SCENE_PLAN`) and the App's own test target runs it in-process:
  `XCUIElement` on iOS (`BlengSceneDriverUITests.swift`), `UiDevice` on Android
  (`BlengSceneDriverInstrumentedTest`). No WDA, Appium, Maestro or helper APK.
- **The surface is the native accessibility tree** plus a pinned status projection
  (`run-status`) and an action ledger.
- **Vocabulary**: `wait`, `waitAny`, `still`, `tap`, `tapWhen`, `tapUntil`, `read`, `setText`,
  `activate`, `answerAlert`, `handoff`; conditions are conjunctions on one element
  (`exists`, `label`, `labelContains`, `enabled`, `status`, `value`).
- **Environment steps exist because native automation has an environment**: `answerAlert` answers
  only a plan-declared system prompt; `handoff` pauses the in-process driver so the host can act
  (fixture emission, peer fault, drop) while the App process is alive.
- **Receipt**: an `XCTAttachment` on iOS (read with `xcresulttool`) or an instrumented record;
  `tools/rf/receipt.py` is the shared reader.

## Tauri

- **Plans are checked-in JSON** (`tests/scenes/*.json`). The driver is the
  App's own in-page JavaScript executor (`src/scene.rs`), so the surface is the DOM's
  `data-testid` vocabulary, not an accessibility tree.
- **Vocabulary**: `wait`, `tap`, `type`, `read`, `sleep`; conditions are `equals`, `contains`,
  `count`, `min_count`; `within` / `within_text` scope a repeated control (one characteristic
  row, one advertisement).
- **One environment step**: `handoff`, which writes a fixture coordination marker so a radio plan
  can act mid-scene (subscribe, withdraw the peer, let it return) instead of racing a host timer.
  Its action vocabulary is closed and has one source, `tests/scenes/spec/handoffs.json`: the validator
  reads it and the driver embeds it at compile time (`include_str!`). Python producers name a marker
  through `handoffs.Marker.<NAME>`, and a gate (`tools/tests/scenes/test_handoff_vocabulary.py`) refuses a
  literal, so adding or renaming one is a single spec diff. (The generated Swift renderer for the
  Apple probe apps went with the HIL probe on 2026-12-04.) The desktop lane writes into
  `BLENG_SCENE_COORDINATION` (the recipe set it when it started the fixture); a phone cannot write a
  host directory, so the plan hands off into its own sandbox beside the receipt and
  `tools/platform/android/app_ipc.py` carries the request out and the acknowledgement
  back.
- **No system-prompt step**: a webview has no permission dialogs to answer, so `answerAlert` stays
  RN-only. Host actions *around* a scene (start/stop the fixture, background the app) still stay
  outside the plan and in the recipe.

## Can they share one format?

**Share the format and the validator; do not share plan bodies, drivers or a consumer package.**

Shared today, in host tooling (`tools/scenes/plan_schema.py`):

- the **envelope** (`scene`, optional `step_timeout_ms`, non-empty `steps`);
- the **step registry per lane** (`TAURI_OPS`, `REACT_NATIVE_OPS`) and one `validate_plan`
  called by both guards — every Tauri JSON plan and every plan the RN composer emits;
- **canonical capability names** (`type`/`setText` → `set_text`) and the read-label rule
  (unique `as` within one plan);
- the **`handoff` action vocabulary** (`tests/scenes/spec/handoffs.json`, with each entry's
  `acked` flag) — data with exactly one spec, so no lane can hold a private copy;
- the **guard idea** it enforces: the host's needs are a subset of the App's declared surface.

Not shared, and not worth forcing:

- **plan bodies.** RN steps target the native accessibility tree and `run-status`
  (`formal-host-title`, `start-session`, `workbench-*`); Tauri steps target the dashboard's
  `data-testid` surface (`phase`, `advertisement`, `characteristic`, …). The Apps are different
  products, so the same JSON cannot be a scene for both. If a future App published both surfaces,
  the schema already allows one file to drive both.
- **drivers.** `XCUIElement` / `UiDevice` versus in-page JavaScript. The steps one platform can
  perform (`answerAlert`, `handoff`, `activate`, `still`) are facts about native automation, not
  about the plan language; the validator rejects them for the other lane by name.
- **receipts.** RN attaches an XCTest receipt (`scope`, `status`, `steps`, `values`); Tauri writes
  `{scene, verdict, steps, observations, failure}` in the app container. Both mean the same thing;
  the readers stay with their lanes.
- **a package or a shared planner module.** A shared composer would have to live in `tools/` and
  both consumers must stay independent of each other; the RN composer is parameterized
  (fresh-install alerts, CCC bytes, handoffs) and Tauri's plans are static, so a shared builder
  would serve neither.

## How alignment is enforced

The two lanes drift by *capability*, not by file. `tools/scenes/catalog.py` is the single source
of truth: one row per logical scene, listing the artifacts that implement it in each lane.

```sh
pixi run python -m tools.scenes.catalog   # shared / lane-specific / gaps / unclassified
```

`tools/tests/scenes/test_scene_catalog.py` scans both lanes' real artifacts and enforces four rules:

1. no artifact exists outside the catalog (a new Tauri file or RN plan key must be catalogued);
2. no catalog row lists an artifact that no longer exists (a rename cannot leave a stale claim);
3. every `shared` scene has an artifact in both lanes (removing one is a regression, not a plan
   change);
4. every one-lane row states, on its own row, either why it is intentional (`reason`) or what
   closes it (`gap`); a row with neither is `unclassified` and fails the test.

Nothing outside `catalog.py` keeps a list of differences. The disposition lives on the row, and
the sets are derived from it: `shared` = both lanes listed, `lane-specific` = one lane plus a
`reason`, `gap` = one lane plus a `gap` note, `MUST_ALIGN` = every `shared` row. That is why a new
one-lane scene cannot be added without deciding what it means — the derived sets are the report,
not a second hand-edited table that can fall behind.

Today that derives 21 shared scenes and no gaps: scan, io, notify, indication, descriptor,
link-facts, devices-query, devices-kinds, adopt, auto-connect, adapter-control, cancellation,
write-fault, disconnect, passive-disconnect, connect-failure, background, recovery, recovery-ten,
and the two `ccc-*-reject` refusals. The 10 intentional variations are the Tauri reusable plans (`connect`,
`reconnect`, `gatt`, `link-ready`, `write-commit`, `bonds`, `multi-link`, `scan-filter`) and the RN
launch/probe pages; each row states its own reason.

The catalog is about *coverage*, not the plan bodies: the bodies still target different surfaces
(previous section).

## Is the Tauri React UI tested like RN's?

Yes, in layers, with one difference in the driver:

| Layer | RN consumer | Tauri lane |
|---|---|---|
| UI component tests | Jest + RN Testing Library, package boundary mocked | Vitest; `Workbench` renders a canned `DaemonState` with `renderToStaticMarkup` (no socket, no owner) |
| Reducer / projection | Jest + `runStatus` tests | Vitest over `useDaemon`, `protocol`, `transport` (71 tests today) |
| Real UI, real App | in-process native scenes (XCTest / instrumentation) | in-process webview scenes (`--scene`), same plan vocabulary on macOS/Android/iOS |
| Machine surface | `run-status`, `action-ledger`, pinned controls | `phase`, `adapter-state`, `connection`, `log-line`, `link-ends`, `data-testid` controls |

The new `frontends/dashboard/src/workbench.test.tsx` is the component layer RN has and the
dashboard lacked: it injects state and asserts the pinned surface, so a projection that renders
the wrong fact fails without a device.

The remaining difference is the driver's surface (native accessibility vs DOM), and that is a
property of the platform, not of the test design.

## Which lane runs which backend, and why Android has no fake lane

A plan is only as good as the backend behind it. The lanes differ in three independent things —
carrier, browser engine and backend — so "the same plan" never means "the same evidence":

| Lane | Backend | Engine | Plans | Evidence |
|---|---|---|---|---|
| `tauri::scenes` (macOS window) | in-memory (`blehub-testkit`) | WKWebView | fake lane | software |
| `tauri::scenes-radio*` (macOS window) | CoreBluetooth + DK fixture | WKWebView | `radio-*` | real radio |
| `tauri::ios-scenes` (simulator) | in-memory | WKWebView | fake lane | software |
| `tauri::android-scenes` (phone) | in-memory | Android WebView | fake lane | software |
| `tauri::android-scene` (phone) | Android BLE + fixture | Android WebView | `radio-*`, `mobile-radio-*` | real radio |
| `desktop::desktop-e2e` (browser) | in-memory via `bleng-desktop serve` | Chromium | fake lane | software |

All three Tauri targets run the same fake lane, which is the point: one plan, one executor, one
pinned surface — only the WebView engine and the process owner differ. On the phone the lane is
opt-in per launch: the host pushes `bleng-scene-backend` into the app data directory
(`app.path().app_data_dir()`, which both the plugin and the host resolve) and its **content is an
owner name** (`fake`), so the plugin's Rust half asks its own name table at install and assembles
that owner instead of the platform one. Every radio run removes the marker. No Kotlin knows about
it, and no shipped build carries the path unless it was compiled with `dev-fake-backend`.

That does not make the fake lane evidence about the phone's radio: it is the *surface* claim. The
radio lane (`tauri::android-scene`) stays the stronger claim and is the one whose receipt a person
reads for RF.

What *would* be a hole is a hardware plan asserting an in-memory fact. The fake backend's names
(`FakeAdapter`, `FakePeripheral`, …) never appear on a real device, so `radio-*` /
`mobile-radio-*` plans may not name them; `test_scene_plans.py` enforces that, and the fake-lane
rule is the only thing that selects a plan for a fake run.

## What is still not covered

Only iOS physical RF. The signed phone is a human step; every other capability in the catalog has
an artifact in both lanes, including the two CCC refusals (`radio-ccc-enable-reject` /
`radio-ccc-disable-reject`), which hold the App's own descriptor write rather than playing a
separate Central transcript.
