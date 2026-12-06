# Desktop `serve`: multi-client leases over a Unix domain socket

- Date: 2026-11-27
- Scope: extend the `serve` slice from one sequential client to concurrent
  clients with a lease/grace/reattach model over one shared `DesktopHost`
  (`SessionSupervisor`/BLeng/backend).
- Status: landed and tested against the fake backend. No radio. Text protocol.

## Shape

One `bleng-desktop serve` process owns exactly one `DesktopHost`. Concurrent connections
do not get their own host: the physical scan is a backend-level singleton owned by
one client lease; other leases may observe it.

## Lease / grace / reattach

- `HELLO <id>` establishes a stable client identity (or adopts one). The server
  also assigns an id and reports it in the connection banner.
- Abrupt disconnect → the lease enters a **grace** window (`--grace-ms`, default
  15000) instead of being torn down. Reconnecting with `HELLO <id>` inside the
  window **reattaches**: the lease's scan ownership and observation state are
  preserved, and its event queue is rebound to the new connection.
- Grace expiry: the lease is released; if it owned the active scan, that scan is
  stopped.
- Explicit `QUIT` releases the lease immediately (no grace) and stops its scan.

## Protocol (length-prefixed JSON frames, protocol version 1)

Each frame is a `u32` big-endian length followed by one UTF-8 JSON object with a
`type` tag. `u64` ids travel as decimal strings; bytes (future connection/GATT
frames) will be base64. The connection begins with a `Hello` handshake.

Client → server:

- `{"type":"hello","protocol_version":1,"client_id":null}` — handshake / reattach
- `{"type":"status"}`
- `{"type":"scan_start","millis":500}`
- `{"type":"scan_watch"}`, `{"type":"scan_stop"}`, `{"type":"quit"}`
- `{"type":"connect","peripheral":"1"}`
- `{"type":"disconnect","connection":"1"}`
- `{"type":"discover_gatt","connection":"1"}`
- `{"type":"read_characteristic","connection":"1","session":"1","characteristic":"2"}`
- `{"type":"write_characteristic",...,"value":"<base64>","write_type":"with_response"}`
- `{"type":"subscribe","connection":"1","session":"1","characteristic":"2","mode":"notification"}`
- `{"type":"unsubscribe","connection":"1","session":"1","subscription":"3"}`

Server → client:

- `{"type":"hello", protocol_version, contract_version, platform, adapter, client_id, scan}`
- `scan_started{session}`, `watching{session}`, `busy{owner}`
- `event{rssi,name}`, `scan_done{session}`, `stop_requested{session}`
- `connected{connection}`, `disconnected{connection}`
- `connection_ended{connection, by, message}` (passive end: `by` is `unrequested`/`owner`)
- `gatt{connection, session, services[{id, uuid, primary, characteristics[{id, uuid, properties, descriptors}]}]}`
- `read{connection, session, characteristic, value(base64)}`, `written{connection, session, characteristic}`
- `subscribed{connection, session, characteristic, subscription, actual_mode}`, `unsubscribed{subscription}`
- `notification{connection, session, characteristic, value(base64)}`, `notification_ended{subscription, reason}`
- `error{category,message}`, `bye`

A client must send `hello` first; a mismatched `protocol_version` is a protocol
`error` and the connection closes. `scan_started` / `watching` are dispatch
acceptance, never BLE success.

## Connection end and teardown

- On `connect`, the daemon spawns a watcher on that connection's retained end
  lane (`ConnectionLane::next_end`). A **passive** end is pushed to the owning
  lease as `connection_ended`; a disconnect the daemon itself submitted is not
  re-pushed (the connection is removed from bookkeeping before submission).
- A lease tracks the connections it opened and the subscriptions it enabled.
  Grace expiry, eviction, or an explicit `quit` releases those natively
  (best-effort): disable subscriptions first (they need the link), then disconnect
  connections. This is fire-and-forget and not directly observable through the
  fake backend.
- The fake's peripheral `99` is a "flaky peer": it confirms the link, then drops it
  without any disconnect command, so passive end is testable without a radio.

## Queues and backpressure

- Each client has a bounded outbound queue (`queue_capacity`, default 256).
- Command replies use `send().await` (backpressure).
- Asynchronous `EVENT`/`SCAN DONE` fan-out uses `try_send`. When a client's queue
  is full, that lease is **evicted fail-closed**: its connection is signalled to
  close, and if it owned the active scan the daemon stops that scan. Events are
  never buffered without bound.
- A socket write that stalls for 5 s closes that connection.

## Changes

- `examples/desktop/cli/src/serve.rs` — daemon with `DaemonState` (leases, active
  scan, next client), per-connection writer task, `Hello`/grace/reattach, scan
  pump and fan-out, typed length-prefixed JSON frames, base64, GATT projection,
  `ServeOptions { grace, queue_capacity }`, `serve`/`serve_with`/`serve_once`, tests.
- `crates/bleng-host/src/lib.rs` — `begin_connect`, `disconnect`, `discover_gatt`,
  `read_characteristic`, `write_characteristic`, `begin_notifications`,
  `disable_notifications` (all via `SessionSupervisor`); re-exports the
  notification and connection-end lane types.
- `crates/bleng-host/src/dev_fake.rs` — one fixed peripheral, connect/disconnect,
  one GATT service/characteristic, echoed writes, one notification value on
  enable, and a flaky peer (peripheral `99`) that drops the link passively.
- `examples/desktop/cli/src/serve.rs` — per-lease connection/subscription tracking,
  connection-end watcher, and grace/eviction teardown.
- `examples/desktop/cli/src/main.rs` — `serve` gains `--socket`, `--grace-ms`,
  `--once`; `CliError::Serve`; help text.
- `examples/desktop/cli/Cargo.toml` — tokio `net`, `io-util`, `sync`; `serde` and
  `serde_json` (both already present in `Cargo.lock`).
- `examples/desktop/README.md`, `.plan/PLAN.md`, this report.

## Verified (exact)

- `cargo test -p bleng-session` — 6 passed:
  - `one_scan_is_shared_and_a_second_start_is_busy` (singleton + Busy + fan-out of the terminal to a watcher)
  - `reattached_owner_keeps_its_lease_within_grace` (Hello reattach keeps ownership; stop works)
  - `grace_expiry_stops_the_owned_scan` (grace expiry frees the scan)
  - `overflowed_observer_is_evicted_fail_closed` (full queue evicts the lease and signals its connection to close)
  - `handshake_requires_hello_and_rejects_version` (missing Hello and a bad protocol version are protocol errors)
  - `connect_discover_read_write_over_uds` (connect → discover → read → write → read-back → disconnect)
  - `passive_disconnect_is_pushed` (a peer drop reaches the client as `connection_ended`)
  - `subscribe_receives_notification_then_unsubscribe` (enable → notification value → disable → ended)
  - `base64_round_trips`
  - `uds_reports_capabilities_and_runs_one_scan` (Hello handshake + one bounded scan)
- `cargo clippy -p bleng-session --all-targets --no-deps -- -D warnings` — clean.
- `cargo fmt -p bleng-session -- --check` — clean.
- Binary smoke test (`serve --once --socket /tmp/... --backend fake`, external UDS
  client speaking framed JSON): `hello {protocol_version:1, contract_version:7,
  platform:test, adapter:powered_on, client_id:c1, scan:idle}`, `scan_started
  session:1`, one `event`, `scan_done`, `bye`, exit 0.

## Not verified / next

- Grace-expiry/eviction teardown is best-effort and fire-and-forget; it is not
  directly observable through the fake (the scan-stop path is covered).
- Loopback HTTP/WS carrier for browsers (UDS only).
- Real radio: the only wired backend here is the development fake.
