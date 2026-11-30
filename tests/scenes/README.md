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
plan can act mid-scene instead of the host guessing with a timer. The action vocabulary is closed
(`subscription-enabled`, `subscription-disabled`, `connected`) and the directory comes from
`BLENG_SCENE_COORDINATION`, which the recipe sets when it starts the fixture. It appears only in
`radio-indication.json` and `radio-recovery.json`; a fake-lane plan may not use it, and the browser
driver refuses it by name.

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

Nothing embeds a copy: the Tauri workbench, the quickstart and the desktop consumer all read
this directory.
