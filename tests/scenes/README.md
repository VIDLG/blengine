# `tests/scenes` — the shared scene-plan store

One JSON plan per capability. A plan is **lane-neutral data**: it names `data-testid` controls
and the facts to wait for, never a platform API. Three independent drivers execute the same
files, so a plan change is judged by all of them:

| Driver | Where | Runs |
|---|---|---|
| `tauri::scenes`, `tauri::scene`, `tauri::ios-scenes`, `tauri::android-scene` | `tests/consumers/tauri-bleng/src/scene.rs` (in-process webview / mobile) | the fake lane, and the hardware lanes named `radio-*` / `mobile-radio-*` |
| `desktop::desktop-e2e` | `tests/consumers/desktop/e2e/plans.e2e.ts` (Playwright, real Chrome) | the fake lane |
| scene guards | `tools/tests/tauri_mobile/test_scene_plans.py` | structure, ids and the fake-lane rule |

## The naming rules

1. **`radio-*` needs a real controller and the DK fixture; `mobile-radio-*` needs the phone.**
   Everything else runs on the in-memory backend (`testkits/blehub-testkit`'s `environment` half),
   and `tools/scenes/plan_schema.py`'s `is_fake_lane()` is the single implementation of that rule.
   A fake-lane plan must not pin `host-platform` to anything but `test`; a guard test enforces it.
2. **A `data-testid` must be declared by `frontends/dashboard`.** The guard test scans the UI
   sources, so renaming a control fails by name instead of timing out on a device.
3. **A hardware plan may only assert what the radio reports.** The in-memory backend's names
   (`FakeAdapter`, `FakePeripheral`, `FakeFlakyPeer`) never appear on a real device, so a
   `radio-*` / `mobile-radio-*` plan that waits for one would hang on real RF or pass against a
   stale fake run. `test_scene_plans.py` refuses `Fake` in a hardware plan.

## The step vocabulary

`wait`, `tap`, `type`, `read`, `sleep`, `handoff` (`TAURI_OPS` in `tools/scenes/plan_schema.py`).
The desktop driver ports the webview executor's injected scripts verbatim, so the two agree on
semantics: an absent `timeout_ms` is an immediate assertion, `tap` prefers an exact label then a
substring and refuses a disabled control, and `type` writes through the native value setter so
React sees the change.

`handoff` is the one step with no DOM body: it writes a fixture coordination marker, so a device
plan can act mid-scene instead of the host guessing with a timer. The directory comes from
`BLENG_SCENE_COORDINATION`, which the recipe sets when it starts the fixture; a launch that cannot
name one (a phone) hands off into the sandbox beside the receipt instead, and the host tool carries
the request. It appears in the `radio-*` plans that drive the peer mid-scene; a fake-lane plan may
not use it, and the browser driver refuses it by name.

The action vocabulary is closed and has **one source**, `tools/scenes/handoffs.json`, because it has
three consumers that cannot share code:

| Consumer | How it reads the spec |
|---|---|
| `tools/scenes/plan_schema.py` (validator) | `handoffs.NAMES` from `tools/scenes/handoffs.py` |
| `tests/consumers/tauri-bleng/src/scene.rs` (executor) | `include_str!` of the same file, at compile time |
| every macOS/iOS probe app (`tests/hil/apple/support`, `bleng-ios`, `macos`) | `SceneHandoffMarkers.swift`, generated from the spec |

Python producers (`direct_fixture.py`, `android_scene.py`, `run_ios_rf_scan.py`,
`bleng_ios_backend.py`, `desktop_ccc_fault.py`) write `handoffs.Marker.<NAME>` and never a literal;
Swift call sites pass `SceneHandoffMarkers.<name>` instead of a string.
`tools/tests/test_handoff_vocabulary.py` enforces both — it parses the Python AST of every module
that imports the door, scans the Swift marker-writing calls, checks that every declared marker has a
handler, pins the Rust `include_str!` path and re-renders the Swift file. So **adding or renaming a
marker is one spec diff**, and a second copy cannot come back.

A name says which of two things it is, and the entries' `acked` flag says the same thing
mechanically:

- **a gate names the state the App has reached**, which the peer waits for before acting:
  `subscription-enabled` (the App's CCC is `01 00`, so write the value), `subscription-disabled`
  (the handshake is over), `connected` (the App holds the link, so the peer may drop it). No ack —
  nothing happened yet on the peer's side. `connected` is not `link-up` for a reason: the fixture's
  `passive-disconnect` coordination is also driven by the Apple probe lanes
  (`tools/apple/bleng_ios_backend.py`), so one fact keeps one name across lanes even where a plan's
  own `phase` surface uses the same word.
- **an acked action is an imperative to the peer**: `peer-withdraw`, `peer-return`. Its ack is
  `<action>-applied` and reads as "the withdrawal was applied"; that is why these are imperatives
  and not `peer-withdrawn`, and why the plan may only continue once the ack exists.

A `read` writes its observation into the receipt under the `as` label; each driver keeps that
receipt (a JSON file on disk for the Rust executor, a Playwright attachment for the browser).

## Cycles are written out, not looped

There is no `repeat` step. A plan that states the same cycle N times spells it out
(`recovery.json` three times, `recovery-ten.json` ten times), which keeps the vocabulary
five ops and makes every iteration's own assertion visible in the receipt.

That only works if each iteration waits on something that cannot be satisfied by the previous
one. `connection` cannot: the row appears and disappears faster than a poll, and the previous
cycle's end is still on screen. `link-ends` (the Host section) is the monotonic counter —
run i waits for `equals: "i"` — and `recovery(-ten)` uses it exactly that way. The same rule
applies to any future repeated plan: pick a counter that only grows, not a value that recurs.

## Adding a scene

1. Write `tests/scenes/<capability>.json` with `scene` equal to the file stem and at least one
   step.
2. Add the row to `tools/scenes/catalog.py` for the lanes that implement it (`react_native`,
   `tauri`), plus a `reason`/`gap` note if it stays one-lane.
3. Run `pixi run just tauri::scenes` and `pixi run just desktop::desktop-e2e` — both pick the
   plan up by existing, because both derive their list from the file names.

A plan that needs a **new** coordination marker is a different, larger change: add the entry to
`tools/scenes/handoffs.json` (name, `acked`), have the fixture handle it, then reference it through
`handoffs.Marker` (Python) or `SceneHandoffMarkers` (Swift, after regenerating), and add the generated
file to any new Swift target. `just tauri::gate` fails until all consumers agree.

Nothing embeds a copy: the Tauri workbench, the quickstart and the desktop consumer all read
this directory.
