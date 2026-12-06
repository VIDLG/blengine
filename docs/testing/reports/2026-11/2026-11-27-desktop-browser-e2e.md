# Desktop browser lane: real-browser end-to-end (2026-11-27)

Answers "can we automate the clicking instead of a person?" for the desktop front ends.
Candidate evidence for `PLAN.md` §5.7 / Phase 7; no radio, no ABI change, no snapshot change.
The user approved Playwright/WDA for this lane on 2026-11-27.

## Verdict per driver

| Driver | Desktop window (Tauri/WKWebView) | Daemon's browser carrier |
|---|---|---|
| **Playwright** | **No.** A Tauri window is a `WKWebView`; there is no CDP or WebDriver endpoint to attach to, and `tauri-driver` (Tauri's own WebDriver) covers Linux (`WebKitWebDriver`) and Windows (`msedgedriver`) only — macOS is not supported. | **Yes.** Real Chrome, real clicks, real WebSocket. |
| **WDA (WebDriverAgent)** | **No.** WDA drives iOS; the macOS equivalent is Appium's `mac2` driver, and Appium was deleted from this repository on 2026-11-23. | Not applicable (browser lane does not need a device driver). |
| **In-process scene driver** (planned, not this slice) | The only viable route: `webview.eval`/`eval_with_callback` over a pinned `data-testid` surface. | Not needed. |

So the answer is "yes for the browser front end, not for the window". This slice lands the
browser half; the window keeps its Rust-side coverage (`tauri::test::MockRuntime`, the
`desktop_apple_link` and `desktop_window` binary gates) plus the human launch step.

## What the lane is

`examples/desktop/ui/e2e/` (Playwright) against a **real** `bleng-desktop serve --http` process:

1. `daemon.ts` spawns `<CARGO_TARGET_DIR>/debug/bleng-desktop serve --no-socket --http
   127.0.0.1:0 --token-file <tmp> --backend fake`, waits for the daemon's own
   `serve: open http://127.0.0.1:PORT/#token=…` line, and returns that URL.
   - Ephemeral port (`:0`), so tests never collide with a running daemon or each other.
   - One daemon per test (`beforeEach`/`afterEach`), because scan ownership is
     backend-level and a shared daemon would make the tests order-dependent.
   - The token is used exactly as a person would: from the URL fragment.
2. `dashboard.e2e.ts` asserts, in the page:
   - `hello` → phase `connected`, `platform = test`, adapter `Fake Desktop Adapter`;
   - click **Scan 5s** → one advertisement row containing `FakePeripheral`;
   - click **Connect** → `connection …`, click **Discover GATT** → the `gatt: 1 service(s)`
     log line (the round trip is a frame, not an `invoke` result);
   - no fragment token → the "No token in the URL" banner and a `cannot connect` phase.

A small pinned machine surface came with it (`data-testid`: `phase`, `host-platform`,
`adapter-name`, `advertisement`, `connection`) — the same surface a future in-process scene
driver would read, so the two lanes cannot drift into different vocabularies.

## Naming split: `*.test.ts` vs `*.e2e.ts`

Vitest's default include (`**/*.{test,spec}.?…`) would claim a Playwright `*.spec.ts` and run
it outside its runner. The suites are therefore separated by filename and by runner:

- `src/**/*.test.ts` — Vitest, no browser (reducer + transport contract): 13 tests;
- `e2e/**/*.e2e.ts` — Playwright, real browser + real daemon: 3 tests.

No extra Vitest config is needed; the Playwright config sets `testMatch: /.*\.e2e\.ts$/`.

## Evidence

| Command | Result |
|---|---|
| `pixi run just desktop::web-e2e` | `3 passed (1.5s)` — builds the dashboard, builds the daemon, runs the lane |
| `pixi run npm test` (ui) | 13 passed, and does **not** pick up `e2e/` |
| `pixi run npm run typecheck` (ui) | clean (the e2e files type-check too) |
| `curl` probe of `--http 127.0.0.1:0` | prints `serve: http on http://127.0.0.1:<ephemeral>` and `serve: open …/#token=…`; `/` and both `assets/*` are `200` |
| `pixi run just --fmt --check`, `pixi run just lint`, `pixi run just docs-check-mermaid` | clean |

Browsers: the lane uses the **system Google Chrome** (`channel: "chrome"`), so it downloads
nothing. `~/Library/Caches/ms-playwright` already had a Chromium build, which is why a
bundled-browser option was also available.

## Limits (what this does not prove)

- The Tauri window: no webview rendering, no `plugin:bleng|bleng_send` crossing, no window
  creation. Those stay with `tauri::test::MockRuntime` (plugin), `desktop::window-verify`
  (binary carries the UI) and the human launch.
- The radio: `--backend fake` only. Real scan/connect/GATT still needs the nRF52840 peer and
  the one-time TCC prompt, which no driver can answer.
- The daemon's native carriers (UDS/stdio) are covered by the Rust tests, not by this lane.

## Next

The remaining "no clicking" step for the window is the in-process scene driver described in
§5.7 — **landed on 2026-11-27**: `desktop::scene <name>`, `webview.eval` steps over the same
`data-testid` surface, one JSON receipt per run
([report](2026-11-27-desktop-scene-driver.md)). It needs a GUI session (this Mac has one) but
no human, and it is the desktop analogue of the iOS/Android scene lanes rather than a second
vocabulary.
