# Desktop scene driver: no clicks required (2026-11-27)

The desktop window now runs host-owned scenes in-process, so the Tauri front end no longer
needs a person to click it. Candidate evidence for `PLAN.md` §5.7 / Phase 7. No radio, no ABI
change, no snapshot change.

## Why a driver at all (and why not WDA/Playwright)

| Route | Verdict |
|---|---|
| Playwright | Drives the daemon's **browser** carrier only. A `WKWebView` has no CDP/WebDriver endpoint, so it cannot attach to the window. |
| WDA / `appium-mac2` | WDA is iOS; the macOS driver is Appium's, and Appium was deleted from this repository on 2026-11-23. |
| `tauri-driver` | Linux and Windows only; macOS is not supported. |
| **In-process `webview.eval`** | The only route that exists on macOS, and it is the same shape the iOS/Android lanes use: a host-owned plan over the App's pinned machine surface, one receipt per run. |

## What runs

`bleng-desktop-window --scene <plan.json> --scene-out <receipt.json>` (or `just desktop::scene scan`):

1. the window opens as usual — a real `Wry`/`WKWebView` window with the real plugin;
2. the driver polls the page with one small, fixed DOM query per step and reads the answer
   through `eval_with_callback`;
3. plan data never becomes JavaScript: only `data-testid` values, button labels and expected
   text reach the query, and they are JSON-escaped (a testid containing `"]; alert(1); //`
   cannot escape the string literal — covered by a unit test);
4. the receipt is written, the owner is released through the same `shutdown` the app uses,
   and the process exits `0` (passed), `1` (failed) or `2` (the plan never ran).

Step vocabulary is the mobile plans' — `wait`, `tap`, `read`, `type`, `sleep`
(`{"op": "wait", "id": "phase", "equals": "connected"}`). Only the executor differs
(XCTest / UiAutomator / DOM). A `wait` without `timeout_ms` is an immediate assertion;
validation rejects a `wait` without `id` or a `tap` with neither `id` nor `text`, so a plan
cannot accidentally match everything.

Three step details exist because the desktop surface needs them:

- `tap.within_text` scopes to the first `data-testid` node whose *text* contains a marker
  (`"within": "characteristic", "within_text": "fff1"`), because several characteristics or
  descriptors can share one testid;
- `type` sets an input the way a person would — native value setter plus an `input` event —
  so React's `onChange` fires; it accepts the same `within` / `within_text` scoping as `tap`
  (2026-11-27, after `radio-io` needed to name *which* characteristic it types into: every
  write input shares `characteristic-write`, and scoping is the role-based fix that avoids
  putting a UUID into a `data-testid`);
- `read.contains` records the first matching node's text instead of the joined text.

The App's entire obligation is the `data-testid` surface — `phase`, `host-platform`,
`adapter-state`, `adapter-name`, `advertisement`, `connection`, `characteristic`,
`characteristic-controls`, `characteristic-write`, `descriptor`, `descriptor-write`,
`device`, `log-line` — which the Playwright lane asserts against too. Two drivers, one
vocabulary.

## Feature matrix: all eight, no clicks

`just desktop::scenes` runs every plan in sequence against the fake backend. Each run is a
real window, driven end to end, exiting by itself.

| Scene | Feature | Steps | Time | Observation (verbatim) |
|---|---|---|---|---|
| `scan` | adapter snapshot, scan, advertisement | 8 | 236 ms | `-50 dBm FakePeripheral [0000fff0-…] peripheral=1 ×1` |
| `gatt` | connect, GATT discovery | 9 | 365 ms | `char 0000fff1-… read write write-no-response notify` |
| `io` | characteristic read / write / read-back | 16 | 524 ms | `"hello" (68 65 6c 6c 6f)` → `"world" (77 6f 72 6c 64)` |
| `notify` | subscribe, notification delivery, unsubscribe | 13 | 470 ms | `"notify" (6e 6f 74 69 66 79)`, button flips to `Unsubscribe` |
| `descriptor` | CCCD read across a subscription, descriptor write | 21 | 616 ms | `00 00` → `01 00` after subscribe → `"x" (78)` after write |
| `link-facts` | RSSI, MTU query/request, priority, cache refresh | 16 | 584 ms | `connection 2 rssi -50 dBm mtu 185 (write 182/182)` |
| `bonds` | bond / inventory / remove bond | 14 | 473 ms | `connection 2 bond bonded`; `FakePeripheral key=1 connected bonded` |
| `adapter` | radio off → on | 7 | 307 ms | `powered_off` → `powered_on` |

Total scene time 3.6 s. Every receipt carries `"verdict": "passed"` and
`"resources": {"callbacks": 0}`, so the lane proves resource-zero as well as the UI.

## Evidence

```text
$ pixi run just desktop::scenes
=== scene scan
scene scan: passed (8 step(s), 236 ms) — .work/desktop-scenes/scan.json
=== scene gatt
scene gatt: passed (9 step(s), 365 ms) — .work/desktop-scenes/gatt.json
… (eight scenes, one receipt each)
```

`scan` receipt (`observations`, verbatim):

```json
{
  "adapter": "Fake Desktop Adapter",
  "advertisement": "-50 dBm FakePeripheral [0000fff0-0000-1000-8000-00805f9b34fb] peripheral=1 ×1Connect",
  "phase": "connected"
}
```

`io` receipt (`observations`, verbatim) — the same run's read → write → read-back:

```json
{
  "initial": "char 0000fff1-… notify \"hello\" (68 65 6c 6c 6f)…",
  "written": "char 0000fff1-… notify \"world\" (77 6f 72 6c 64)…"
}
```

```json
{
  "connection": "connection 2 bond bonded",
  "bonded_inventory": "FakePeripheral key=1 connected bonded"
}
```

Both receipts carry `"verdict": "passed"` and `"resources": {"callbacks": 0}` — the scene
also proves resource-zero, not just the UI.

| Command | Result |
|---|---|
| `cargo test --manifest-path examples/desktop/tauri/Cargo.toml` | 13 passed (plan validation, surface matching, script escaping, result unwrapping, scoped tap, `type` setter) |
| `pixi run just desktop::scenes` | 8/8 passed, 3.6 s total |
| `pixi run just desktop::tauri-gate` | unchanged, green |

## The bug it caught immediately

The first live run failed in 46 ms with `the webview dropped the callback`: the scene starts
from `setup`, which can run **before** the page has loaded, and `wry` drops the callback when
the script never runs. The driver now treats "no answer" as *not ready yet* and retries inside
the step's budget (50 ms poll, 5 s ceiling) instead of failing the scene. The failure and the
retry are both visible in the receipt's step timings.

## Limits (deliberate)

- **A GUI session is required** (a window is created). This Mac has one; a headless CI runner
  would need a window server, which is a separate platform decision.
- **Fake backend by default** (`desktop::scene` passes `BLENG_DESKTOP_BACKEND=fake`): no radio, no
  TCC prompt, fully automatic. An Apple-backend scene would still need the one-time
  Bluetooth authorization that only a person can grant.
- **Not part of `tauri-gate`**: the gate stays headless. Run the scene lane explicitly.
- Scenes are `examples/desktop/tauri/scenes/*.json`; adding one is a plan file, no Rust change
  (plus a `data-testid` if the step reads a surface that has none). A future slice can feed
  these receipts into the same Python bundle verifier the mobile lanes use, instead of this
  report's prose.
