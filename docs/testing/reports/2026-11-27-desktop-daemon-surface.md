# Desktop daemon: full BLE surface, stdio carrier, one-shot client (2026-11-27)

Extends [`2026-11-27-desktop-http-websocket-carrier.md`](2026-11-27-desktop-http-websocket-carrier.md).
Candidate evidence for `PLAN.md` §5.7 / §5.7.1 and Phase 7. Fake backend only: **no RF
evidence**, and no mobile ABI change.

## What changed

1. **Frameworks instead of hand-rolled framing** — the Unix-socket length prefix is now
   `tokio-util`'s `LengthDelimitedCodec` behind `protocol::JsonCodec`, and base64 is the
   `base64` crate (`STANDARD`, canonical padding). `encode`/`read_frame`/the byte-level
   writer and the ~90-line base64 codec are gone.
2. **Link facts**: `query_mtu`, `request_mtu`, `set_connection_priority`,
   `refresh_gatt_cache` → `mtu`, `priority_set`, `gatt_cache_refreshed`.
3. **Descriptor I/O and link RSSI**: `read_descriptor`, `write_descriptor`, `read_rssi`
   → `descriptor_read`, `descriptor_written`, `rssi`.
4. **Bonding and inventories**: `create_bond`, `remove_bond`, `query_devices` →
   `bond_state`, `devices`.
5. **Live adapter state**: the daemon opens one owner-scoped adapter observation and
   fans snapshots out to every connected lease (`adapter`), keeps the latest for
   `hello` (which now also carries `scan_authorization`, `connection_authorization`,
   `adapter_name`), and `set_adapter_enabled` returns `adapter_set` as acceptance only.
6. **stdio carrier**: `serve --stdio` serves one client on stdin/stdout through the same
   session loop as the socket carrier (`serve_stream`); stdout carries frames only,
   diagnostics go to stderr.
7. **One-shot client** (`client.rs`): `bleng-desktop status [--socket <path>]` connects to a
   running daemon, sends `hello`/`quit`, and prints platform, adapter, contract version
   and scan state. This is the editor-plugin path; it never assembles a second host.
8. **UDS hardening**: the socket file is forced to `0600` (fail closed if that cannot be
   applied), a missing parent directory is created `0700`, and the Linux default moved to
   `$XDG_RUNTIME_DIR/blehub/desktop.sock` (macOS keeps `$TMPDIR`).
9. **Dashboard**: descriptor rows with read/write, `Read RSSI`, `Query MTU`,
   `Request MTU 185`, `High priority`, `Refresh GATT`, bond controls, the
   `connected`/`bonded` inventories and radio on/off — all over the same socket.

## Fake backend additions

One CCCD (`2902`) on the fixed characteristic; `read/write_descriptor`; `read_rssi`
(-50 dBm); `mtu` answering a request with the peer's own ceiling (517, write payload
514); `set_connection_priority` and `refresh_gatt_cache` accept; `create_bond` reports
`Bonding` → `Bonded` and `remove_bond` reports `None`; `query_devices` answers
`connected`/`bonded` from its own link/bond flags and **refuses** `companion`; a radio
that toggles and reports the resulting snapshot; `supports_read_rssi = true`.

Descriptor reads reflect state: enabling a subscription flips the CCCD to `01 00`
(indication `02 00`), disabling returns `00 00`.

## Semantics kept

- A request is dispatch acceptance; the result is always a later frame. `adapter_set`
  is acceptance, `adapter` is state.
- `MtuInfo` fields stay `null` when the platform does not report them (`null` is not `0`).
- A descriptor write receipt is not a read-back; the tests read the descriptor back.
- `query_devices(companion)` is a typed refusal on a platform without that model, not an
  empty list.
- Adapter frames are **unsolicited**. Tests skip them when asserting a driven exchange
  (`Ws::recv`/`Conn::recv` skip `adapter`; the radio test uses `recv_any`), so a client
  that treats them as command answers is wrong by construction.
- Bond state is the platform's report, not proof of encryption.

## Tests (all pass, stable over 3 consecutive runs)

`cargo test -p bleng-session` → **28 passed** (`serve` 11, `http` 11, `protocol` 4,
`client` 2) and `-p bleng-host` → 1 passed. `cargo test -p blehub --lib assembly`
(22) unchanged.

New coverage:

| Test | What it proves |
|---|---|
| `websocket_reports_link_facts` | query MTU 517/514, request MTU 100 answered as 100, priority `high`, cache refresh |
| `websocket_reads_link_rssi_and_the_peers_cccd` | RSSI -50; CCCD `[0,0]` → enable → `[1,0]` → write `[2,0]` → read-back |
| `websocket_bonds_and_lists_inventories` | empty inventory → connect → connected list → bond → bonded list → unbond → empty → companion refused |
| `websocket_sees_radio_state_changes` | `adapter_set` + `adapter{powered_off}`/`{powered_on}` in either order; `status` reports the live state |
| `stdio_carrier_speaks_the_same_protocol` | duplex pipe as stdin/stdout: hello → scan → events → done → bye |
| `status_reports_a_running_daemon` | one-shot client against a live `serve_with` daemon (platform `test`, adapter `powered_on`, contract 7, scan idle) |
| `a_missing_socket_is_a_typed_io_error` | no daemon → `ClientError::Io`, not a panic |
| `the_uds_is_owner_only` | socket mode `0600` |
| `the_byte_stream_codec_prefixes_one_json_object_with_its_length` / `an_empty_byte_stream_frame_is_rejected` | framing + a zero-length frame rejected |

## Binary smoke (fake backend, no radio)

```text
$ bleng-desktop serve --socket /tmp/blehub-smoke.sock --grace-ms 500 &
serve: uds on /tmp/blehub-smoke.sock
$ bleng-desktop status --socket /tmp/blehub-smoke.sock
client id: c1
platform: test
adapter: powered_on
contract version: 7
scan: idle
$ ls -l /tmp/blehub-smoke.sock
srw-------   1 vision  wheel   0 Nov 27 12:36 /tmp/blehub-smoke.sock
$ bleng-desktop serve --stdio < /dev/null ; echo $?
0
$ bleng-desktop doctor --backend fake        # read rssi: true, adapter state: PoweredOn
$ bleng-desktop scan --backend fake --timeout 1   # -50 dBm FakePeripheral … peripheral=1
```

## Commands run

`cargo fmt --all` (check clean), `cargo clippy -p bleng-host
-p bleng-session --all-targets --no-deps -- -D warnings` (clean; the
`bleng-supervisor` dead-code warning is pre-existing), `cargo test` for both crates three
times, `just --fmt --check`, `pixi run just docs-check-mermaid` (29/309), `node --check
examples/desktop/cli/web/app.js`, the binary smoke above.

## Not proven here

- The Swift Apple link, the single-`uniffi_blehub_*`-symbol owner on a real binary, TCC
  attribution, and any RF run (scan, descriptor, RSSI, MTU, bond, radio toggle against a
  real peer) remain human/device gates.
- A human driving the dashboard in a browser.
- Windows: no named-pipe carrier yet (UDS and `serve` are Unix-only).
