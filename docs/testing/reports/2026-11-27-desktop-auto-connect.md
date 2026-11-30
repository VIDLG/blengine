# Desktop: `auto_connect` reaches the backend instead of being dropped (2026-11-27)

Candidate evidence for `PLAN.md` §5.7. Offline only (protocol + fake backend); no radio, no
signing, no TCC. A front-end/plumbing slice: it adds no new BLE behaviour and does not touch
`crates/`.

## The gap

The public contract already has `ConnectCommand.auto_connect` — "ask the platform to establish
the link whenever the peer becomes available, instead of a one-shot attempt". The desktop lane
threw it away: `DesktopHost::begin_connect` called `begin_connect_view`, which hard-codes
`auto_connect = false`, so a desktop caller could never ask for a standing link even though the
capability existed one layer below.

## What changed

- `crates/bleng-ipc`: `ClientRequest::Connect` gains `#[serde(default)] auto_connect: bool`.
  One-shot stays the default, so a client that omits the field decodes as `false`; the change is
  wire-compatible and `PROTOCOL_VERSION` stays `2`.
- `crates/bleng-host`: `DesktopHost::begin_connect(peripheral_id, auto_connect)` forwards to
  `SessionSupervisor::begin_connect_view_with_options`, which already supported the flag.
- `examples/desktop/cli` (daemon): the `Connect` handler passes `auto_connect` through.
- `crates/bleng-session/src/client.rs`: `connect_peer(session, peripheral, auto_connect, timeout)`.
- `examples/desktop/cli/src/main.rs`: `PeerArgs` gains `--auto-connect`, so every peer command
  (`gatt`/`read`/`write`/`subscribe`/`descriptor`/`rssi`/`mtu`/`priority`/`refresh-cache`/
  `bond`/`unbond`) can ask for a standing link.
- `examples/desktop/ui`: the Scan section gains an **Auto-connect** `CheckboxInput`; the Connect
  button sends `connect{peripheral, auto_connect}`.
- `crates/bleng-host/src/dev_fake.rs`: the dev fake now refuses `auto_connect` with a typed
  `NotSupported`, mirroring the macOS backend, so the refusal path is exercised offline.

## Semantics: refuse, never a silent one-shot

A standing link is not something every platform can express. `CoreBluetooth` cannot (its
`connect` is a one-shot attempt that times out), and neither can the dev fake. Both answer with
`CommandDispatchError::NotSupported { detail }`, which reaches the client as an error frame
(`backend does not support this operation: …`). That is the same rule adapter-control follows:
where a platform cannot honour a request it refuses at a boundary, rather than pretending and
returning a wrong success. A future Windows/BlueZ backend that *can* express a standing link
inherits the plumbing unchanged.

## Evidence (offline)

- `bleng-ipc` → 5 tests, including `connect_carries_the_auto_connect_flag`:
  `{"type":"connect","peripheral":"7"}` decodes to `auto_connect: false`, and `auto_connect: true`
  survives a full encode/decode round trip.
- `bleng-session` → 30 tests, including
  `auto_connect_is_refused_by_the_fake_but_one_shot_connects`: in one session,
  `Connect{auto_connect: true}` returns a typed error frame, then `Connect{auto_connect: false}`
  returns `Connected` on the same fake backend — proving the flag reaches the backend instead of
  being dropped.
- `desktop::web-gate` (tsc + vitest + `vite build`) passes with the new `CheckboxInput`; the
  daemon still embeds the built dashboard.
- GUI paths re-run after the change, both green: `desktop::scenes` (9 fake scenes in the real
  Tauri window, `scan`/`gatt`/`io`/`io-hex`/`notify`/`descriptor`/`link-facts`/`bonds`/`adapter`,
  every receipt `passed`, `resources at exit: {}`) and `desktop::web-e2e` (4 Playwright tests
  against a real `bleng-desktop serve`). The Auto-connect checkbox renders and the Connect button still
  drives the default one-shot path — no scene regression.

## Not proven

- A **successful** standing link on any platform. macOS CoreBluetooth refuses it by design and
  the dev fake mirrors that; the success path needs a backend that can express it (future
  Windows/Bluetooth LE or BlueZ), plus a real device run.
- Any real-RF behaviour: this slice changes no link establishment, only whether the request can
  reach the backend at all.
- A Playwright/window assertion that ticks the Auto-connect checkbox and asserts the refusal from
  the UI. The scenes and e2e were re-run with the change present (checkbox renders, Connect still
  defaults to one-shot), but they do not tick the box; the wire-level refusal is covered by the
  serve test, and the type-check covers the field's usage.
