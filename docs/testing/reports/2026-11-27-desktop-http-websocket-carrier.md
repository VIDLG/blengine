# Desktop daemon: loopback HTTP + WebSocket carrier (2026-11-27)

Extends [`2026-11-27-desktop-serve-uds.md`](2026-11-27-desktop-serve-uds.md) with the second
carrier: a browser client. Candidate evidence for `PLAN.md` §5.7 / §5.7.1 and Phase 7. It is
**not** RF evidence and does not touch the mobile ABI.

## What changed

1. **One typed protocol, two framings.** The wire vocabulary (`ClientRequest`, `ServerFrame`,
   base64 helpers, `PROTOCOL_VERSION`) moved out of the socket loop into
   `examples/desktop/cli/src/protocol.rs`. The daemon now enqueues typed frames
   (`mpsc::Sender<ServerFrame>`); each carrier serializes them its own way:
   - Unix domain socket: `u32` big-endian length + one JSON object (unchanged on the wire;
     the length framing is `tokio-util`'s `LengthDelimitedCodec`, see below);
   - WebSocket: one JSON object per text message.
   The session loop, leases, grace/reattach, scan ownership, subscriptions and overflow policy
   are shared; only framing differs. Both carriers drain their per-client queue from a writer
   task, so a slow dispatch never competes with delivery (`serve::Daemon::handle_ws`).
2. **Loopback HTTP + WebSocket carrier** (`examples/desktop/cli/src/http.rs`, axum):
   - `GET /`, `/app.js`, `/app.css` — the dashboard, `include_str!`-embedded, same origin, no
     Node and no build step;
   - `GET /ws` — the protocol socket.
3. **Dashboard** (`examples/desktop/cli/web/`) drives scan → connect → discover GATT → read /
   write / subscribe over the socket, keeps the client id in `sessionStorage`, and reattaches
   with the same identity after a dropped socket.
4. **CLI**: `serve --http <addr>` (and `--no-socket`, `--token-file <path>`); start-up prints
   the URL to open.
5. **Protocol v2**: `event` now carries `peripheral` and `services` in addition to
   `rssi`/`name`. Without the peripheral id a browser could not connect to what it discovered.
   Bumped from 1 to 2 because that is an incompatible frame change.

## Security model (all fail-closed)

| Boundary | Rule |
|---|---|
| Bind | Non-loopback addresses are refused outright |
| `Host` (every route) | Must be the loopback authority `addr` or `localhost:port` — DNS-rebinding defence |
| `Origin` (`/ws`) | Must be this daemon's own page; another web page cannot drive the radio. A missing `Origin` is refused |
| Token | Per-install, 32 bytes from OS randomness, base64url; sent as `Sec-WebSocket-Protocol: blehub-token.<t>` (never in a URL). The page receives it in the URL fragment (`#token=…`), which browsers never send to the server, then clears it from the address bar |
| Token file | Written `0600` at `<socket>.token` (or `--token-file`), so CLI and editor plugins can read it |
| CORS | None emitted — same-origin only |
| Assets | `no-store`, strict CSP (`default-src 'none'; script-src 'self'; …; frame-ancestors 'none'`), `nosniff`, `no-referrer` |

HTTP status codes describe the carrier only. A request is dispatch acceptance; every BLE result
is a frame (two-phase semantics unchanged).

## Dependencies and framework choice

The carrier layer is framework code, not hand-written protocol code:

- `axum = 0.8.9` (`default-features = false`, `http1` + `tokio` + `ws`) — tokio-org's
  HTTP framework. The WebSocket handshake, upgrade, framing, masking and ping/pong are
  hyper/tungstenite's; this crate only supplies the router, the origin/token checks and the
  JSON layer.
- `tokio-util 0.7` (`codec` feature) — `LengthDelimitedCodec` owns the `u32` big-endian
  length prefix, buffering, partial frames and the maximum size. `protocol::JsonCodec` only
  adds serde, replacing the previously hand-written `encode`/`read_frame` pair.
- `base64 = 0.22.1` (`STANDARD` engine, canonical padding) — replaces the hand-written
  base64 codec that predated this slice (64 bytes of table plus encoder and decoder).
- `getrandom = 0.4.3` — the per-install token.
- `futures-util`, dev-only `tokio-tungstenite 0.29` — splitting the socket into read/write
  halves, and a real WebSocket client for the tests (the same version axum's `ws` feature
  uses, so no extra tungstenite copy).

**Topcoat (`tokio-rs/topcoat`) was evaluated and is not adopted.** It is tokio's new
full-stack, server-rendered framework (`view!`, components, module routing, Tailwind, asset
bundling, a client runtime, l10n, sessions) at `0.12.1` with its own "Early-stage and
experimental. Expect breaking changes." warning — 25 releases in seven months. This daemon needs
exactly one WebSocket JSON endpoint, three static files and token/Origin checks; SSR, components
and an asset pipeline would be unused weight, and adopting it would tie the carrier to a 0.x
macro DSL. A future self-hosted *server-rendered* page (e.g. a config UI) is a separate app's
decision and does not belong in the daemon's carrier layer.

## Tests (all pass)

`cargo test -p bleng-session` → **20 passed** (`serve` 10, `http` 6, `protocol` 4), plus
`-p bleng-host` (1) and `cargo test -p blehub --lib assembly` (22) unchanged.

New carrier tests (`http::tests`):

- `page_is_served_same_origin_with_a_locked_down_policy` — 200, `text/html`, CSP, `no-store`,
  script reference;
- `host_origin_and_token_are_each_enforced` — wrong token, foreign `Origin`, missing `Origin`
  all fail the handshake; a rebinding-style `Host` gets 403 on `/`;
- `non_loopback_bind_is_refused`;
- `websocket_runs_a_scan` — `scan_started` → `event{peripheral,services}` → `scan_done` → `bye`;
- `websocket_connects_reads_writes_and_subscribes` — connect → GATT → read `hello` → write
  `world` → read back → subscribe → notification → unsubscribe (`unsubscribed` +
  `notification_ended`);
- `a_dropped_client_reattaches_to_its_lease` — abrupt socket loss, reconnect with the same
  client id inside grace, `hello.scan` still active for the same session;
- `a_second_client_cannot_take_the_scan` — `busy{owner}` then `watching`.

## Binary smoke (fake backend, no radio)

```text
serve: token file /tmp/blehub-smoke.token (0600)
serve: http on http://127.0.0.1:17655
serve: open http://127.0.0.1:17655/#token=<redacted>
GET /            → 200, text/html; charset=utf-8, CSP …, cache-control: no-store
GET /app.js      → 200, GET /app.css → 200
GET / (Host: evil.example) → 403
WS upgrade with a wrong token → 401 (before the upgrade)
ls -l token file → -rw------- (0600)
```

Commands run: `cargo fmt --all`, `cargo clippy -p bleng-host -p bleng-session
--all-targets --no-deps -- -D warnings` (clean), the test commands above, and the smoke above.

## Not proven here

- A human driving the dashboard in a real browser (the carrier is covered by a real WS client in
  tests, but no browser session is recorded).
- The Swift Apple link, TCC attribution and any RF scan — unchanged human/device gates.
- `--once`-style single-client HTTP serving (tests call `bind`/`serve` directly); Windows/Linux.
