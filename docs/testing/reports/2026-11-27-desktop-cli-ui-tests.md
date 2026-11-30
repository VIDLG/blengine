# Desktop lane: clap CLI, split tests, React dashboard (2026-11-27)

Extends [`2026-11-27-desktop-daemon-surface.md`](2026-11-27-desktop-daemon-surface.md).
Candidate evidence for `PLAN.md` §5.7 / §5.7.1 and Phase 7. Fake backend only: **no RF
evidence**, no mobile ABI change.

## What changed

### 1. The CLI is a front end built on `clap`

Hand-written argv parsing (three parser structs, `need()`, index loops, a `HELP`
constant) is gone. `clap 4.6.6` derive now owns parsing, `--help`, and usage errors
(exit 2). Carrier conflicts are declared, not checked by hand:
`--stdio` conflicts with `--socket/--no-socket/--http/--once`, `--once` conflicts with
`--http/--no-socket/--stdio`, `--token-file` requires `--http`.

Subcommands and their roles:

| Command | Shape |
|---|---|
| `scan`, `doctor` | one-shot: assemble the backend **in-process**, then exit |
| `status` | pure front end: `hello`/`quit` against a running daemon |
| `serve` | the daemon (UDS / stdio / loopback HTTP + WebSocket) |

No new crates: `clap`/`clap_derive` were already in the lock (via `uniffi_bindgen`).

### 2. Tests are split by owner

- Unit tests moved out of `serve.rs` / `http.rs` / `protocol.rs` / `client.rs` /
  `host/lib.rs` into adjacent `*_tests.rs` files, included with
  `#[cfg(test)] #[path = "..."] mod tests;`. The daemon's library files are now
  implementation only.
- Cross-process tests live in `examples/desktop/cli/tests/cli_status.rs` and spawn the
  real binary: `status` against a live `serve`, a clap usage conflict, and `--help`
  contents. This is the first test that covers CLI ↔ daemon across a process boundary.

### 3. The dashboard is React + TypeScript

`examples/desktop/ui` is a Vite project (React 19, TypeScript 5.9, Vite 7). Node is a
**build-time** tool only:

- `npm run build` → `ui/dist` (hashed `assets/index-*.js|css` + `index.html`);
- `examples/desktop/cli/build.rs` walks `ui/dist` and generates an embedded table
  (`include_bytes!` + MIME), so the daemon is still one Rust binary with no Node;
- when `ui/dist` is absent, a placeholder page is embedded instead, so plain
  `cargo build`/`cargo test` need no Node at all; `/ws` works either way;
- `ui/dist` and `node_modules` stay git-ignored; `package-lock.json` is committed.

Serving rules kept from the static page:

- no SPA routing — unknown paths are 404s; `index.html` is only the root document;
- `modulePreload.polyfill = false` keeps Vite from inlining a script, so
  `script-src 'self'` / `style-src 'self'` hold with no `unsafe-inline`;
- the same `Host` check on every asset route, the same token/Origin checks on `/ws`.

The UI mirrors the protocol in `src/protocol.ts` (typed `ClientRequest` / `ServerFrame`)
and folds frames into state in `useDaemon.ts::apply`. It covers the whole surface:
scan, connect, GATT read/write/subscribe, descriptor read/write, RSSI, MTU
query/request, priority, GATT-cache refresh, bond/unbond, `connected`/`bonded`
inventories, radio on/off, plus reattach (client id in `sessionStorage`, bounded
handshake retries).

## Tests (all pass)

| Suite | Result |
|---|---|
| `cargo test -p bleng-session` | **28 passed** (`serve` 11, `http` 11, `protocol` 4, `client` 2) |
| `cargo test -p bleng-session --test cli_status` | **3 passed** (spawns the binary) |
| `cargo test -p bleng-host` | 1 passed |
| `cd examples/desktop/ui && npm test` | **8 passed** (vitest, reducer only: hello/adapter, advertisement dedupe, subscription lifecycle, cache-refresh clearing, passive end, fatal vs recoverable errors, absent MTU is `unknown`) |
| `cd examples/desktop/ui && npm run build` | `tsc --noEmit` (strict, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`) + Vite build |

## Binary smoke (fake backend, no radio)

```text
$ bleng-desktop serve --backend fake --no-socket --http 127.0.0.1:17672
serve: http on http://127.0.0.1:17672
$ curl -s http://127.0.0.1:17672/
<!doctype html> … <script type="module" crossorigin src="/assets/index-GiOVLm3J.js">
                <link rel="stylesheet" crossorigin href="/assets/index-l3JF1LFX.css">
$ curl -sI http://127.0.0.1:17672/assets/index-GiOVLm3J.js   # 200, text/javascript
$ curl -sI http://127.0.0.1:17672/assets/index-l3JF1LFX.css  # 200, text/css
$ curl -s  http://127.0.0.1:17672/nope                        # 404
$ bleng-desktop status --socket /tmp/blehub-smoke.sock               # platform/ adapter/ contract/ scan
```

Before the `dist` path was fixed (`../ui/dist`, not `../../ui/dist`) the daemon served
the placeholder — the fallback works, and the smoke now proves the real bundle.

## Commands run

`cargo fmt --all` (check clean), `cargo clippy -p bleng-host
-p bleng-session --all-targets --no-deps -- -D warnings` (clean), the test
commands above, `just --fmt --check`, `pixi run just docs-check-mermaid`,
`npm install`/`npm test`/`npm run build` in `examples/desktop/ui`.

## Not proven here

- A human (or an automated browser) actually clicking through the dashboard. The
  reducer is unit-tested and the bundle is served, but no DOM/browser run is recorded —
  and the mobile-lane policy (no Appium/WDA) still applies.
- Visual layout/accessibility review.
- The Apple link, TCC and any RF run remain human/device gates.
