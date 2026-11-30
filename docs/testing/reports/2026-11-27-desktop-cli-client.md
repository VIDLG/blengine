# Desktop CLI as a complete daemon client (2026-11-27)

Candidate evidence for `PLAN.md` §5.7. No protocol change, no ABI change, no new host
surface: this slice is a **front end** over the typed protocol the daemon and the
dashboard already speak.

## Why

The CLI could only `scan`, `doctor`, `status` and `serve`. Every GATT operation existed in
the protocol, the dashboard and the scenes, but a script or an editor plugin had no way to
read a characteristic, write one, subscribe, or ask for an inventory. That is the gap this
closes.

## What was added

`crates/bleng-session/src/client.rs` grew a real session (the old `status` exchange stays):

- `Session` with `open`/`send`/`next`/`expect`/`close`, and a `Timeout` error variant so a
  quiet subscription is distinguishable from a failure. `expect` skips unsolicited traffic
  (adapter snapshots, notifications, a subscription's end) because those are never the
  answer to a request.
- Flows: `resolve_peer` (id, or scan-by-name with a drained scan terminal), `connect_peer`,
  `discover_gatt`, `find_characteristic`, `read_characteristic`,
  `write_characteristic`, `subscribe`, `next_subscription_event`, `unsubscribe`,
  `disconnect_peer`, `query_devices`, `set_adapter_enabled`.

`examples/desktop/cli/src/main.rs` exposes them (clap): `gatt`, `read`, `write`,
`subscribe`, `devices [connected|bonded|companion] --service <uuid>…`, `adapter
[status|on|off]`. Each takes `--socket`, `--json`, and `--peripheral <id>` or
`--name <substring>`; `--name` scans, resolves and connects inside the same lease. Values
are text or `--hex`, and print as `"text" (68 65 6c 6c 6f)` so both representations are
visible.

## Two defects the real DK found

**1. Short UUIDs (fixed).** The first matcher expanded a short form only through the
Bluetooth base UUID, so `read fff30000` failed against blehub's own fixture
(`fff30000-0000-4000-8000-000000000000`):
`blehub: no characteristic fff30000 in the discovered database`. Fixed by accepting either
spelling — base alias (`fff1` → `0000fff1-…`) or the leading 32 bits of a custom UUID —
and keeping a genuine ambiguity an error that names the candidate services.

**2. Apple characteristic writes fail (open at the time; root-caused and fixed the same day).** On the real DK:

```text
$ bleng-desktop write --name BleHubMultiRfV2DKA fff10000 "hello cli"
blehub: the daemon refused the request: host: BLeng: BLeng operation failed: Protocol:
CoreBluetooth characteristic write with response failed
$ bleng-desktop read --name BleHubMultiRfV2DKA fff10000
value: 00        # unchanged
```

The dashboard path reproduces it, so this is not a CLI bug. A new scene, `radio-io`, does
connect → discover → type into `fff10000` → Write → Read and fails the read-back
(`{ "scene": "radio-io", "failure": "… expected text contains \"63 6c 69\"" }` under
`.work/desktop-scenes/radio-io.json`). Reads on the same build work (`fff30000` →
`"BleHub"`), writes on the fake backend work, and the RN lane's writes go through the same
Swift backend — so the suspicion is the desktop host's Apple write path or the CBError it
swallows (the message carries no `CBATTError` code). **Not fixed in this slice**; the scene
is kept as the witness, and it is deliberately absent from every passing recipe.

Two smaller follow-ups are recorded rather than guessed at: every characteristic's write
input shares one `data-testid` (`characteristic-write`), so a scene can only address the
first one (a per-id testid is the fix), and the Apple backend's `writeWithResponse` error
text needs the `CBATTError` code to be diagnosable.

**Resolution (same day):** the failure was never in the Apple path. The fixture's ATT server
stored each value in a buffer sized to its provisioned length and answered any longer
write-with-response with ATT **0x0D**; the tester now grows the buffer to the ATT maximum, and
`radio-io` passes. Root cause, firmware change, provisioning and the independent matrix are in
[`2026-11-27-fixture-gatt-write-capacity.md`](2026-11-27-fixture-gatt-write-capacity.md). The two
smaller follow-ups are closed too:

- `type` gained the same `within` / `within_text` scoping as `tap`. Scenes now name the row they
type into (`{"op":"type","id":"characteristic-write","within":"characteristic","within_text":"fff10000"}`)
instead of relying on the first input in the document; the shared `data-testid` stays role-based
rather than embedding a UUID.
- `BleEventError`'s `Display` appends the platform identity when the backend reported one, so the
message above now ends `[Apple CBATTErrorDomain/13, att 13]` instead of dropping the only
assertable word. `PlatformErrorDetails` was already filled by the Apple mapper; nothing new
crosses the ABI (the record is unchanged and `Display` is not part of the snapshot).

One behaviour found while looking for a live ATT error: the host pre-validates a write against
the discovered properties, so `bleng-desktop write fff30000 x` (read-only) fails at dispatch with
`characteristic does not advertise the Write property` and never reaches the peer. A peer-side
ATT error is therefore only reachable through the fixture's fault injection
(`att-write-fault-v2`), which the desktop lane does not drive yet; the new suffix is covered by
unit tests and by any backend detail the platform reports.

## Real-hardware evidence (DK-A, `BleHubMultiRfV2DKA`, persistent advertising)

```text
$ bleng-desktop gatt --name BleHubMultiRfV2DKA
peer: 20
connection: 2
gatt session: 3
service 0000180a-0000-1000-8000-00805f9b34fb (primary, id 1)   # Device Information
  … 10 read-only characteristics …
service fd600000-0000-4000-8000-000000000000 (primary, id 2)
  characteristic fff10000-… [read write write-without-response]
  characteristic fff20000-… [read notify indicate]  + CCCD
  characteristic fff50000-… [read indicate]          + CCCD
  characteristic fff30000-… [read]
  characteristic fff40000-… [write write-without-response]

$ bleng-desktop read --name BleHubMultiRfV2DKA fff30000
characteristic: fff30000
value: "BleHub" (42 6c 65 48 75 62)

$ bleng-desktop devices connected --service fd600000-0000-4000-8000-000000000000
no connected devices        # correct: nothing is connected at that moment

$ bleng-desktop adapter
adapter: powered_on
platform: apple
scan authorization: authorized
connection authorization: authorized
```

`devices` initially failed with `a connected-device query on Apple requires at least one
service UUID`; the typed refusal was correct and the CLI now takes `--service` (the protocol
already carried the field).

## Tests

| Check | Result |
|---|---|
| `cargo test -p bleng-session` | 34 passed, including a library-level flow (scan by name → connect → discover → 16-bit UUID resolve → write/read round-trip → subscribe → notification → unsubscribe → inventory → adapter → disconnect) over a real Unix socket with the fake daemon |
| `examples/desktop/cli/tests/cli_client.rs` | 3 process-boundary tests: `gatt`+`read` (text and `--json`), `subscribe --count 1`, `devices`+`adapter` |
| UUID matcher unit test | base alias, custom 32-bit prefix, case-insensitivity, miss, ambiguity, and `--service` disambiguation |
| `cargo clippy … -D warnings` | clean (only the known `bleng-supervisor` dead-code warning) |

## Not proven here

- The Apple write defect below was fixed in the firmware the same day; the desktop lane can
  read and write on an unbonded peer through CoreBluetooth.
- Multi-link through the CLI: the CLI opens one connection per lease, and the host owns one
  connection, so `devices connected` cannot see its own link.
- Notifications from the nRF fixture need host-side coordination (the fixture only notifies
  when told to), so `subscribe` was exercised against the fake backend and on the CLI
  contract, not against the DK.
