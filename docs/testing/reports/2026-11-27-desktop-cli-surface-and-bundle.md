# Desktop: fault decisions, a complete CLI surface, hex writes and the bundle chain (2026-11-27)

Follow-up to [`2026-11-27-desktop-write-reject.md`](2026-11-27-desktop-write-reject.md).
Candidate evidence for `PLAN.md` §5.7. Real RF where stated (Mac controller, production Swift
backend, DK-A on the write-capacity image); everything else is fake-backend or offline.

## 1. Both fault decisions on hardware

`desktop::radio-write-commit a` — the peer holds the exact write, then commits it:

```text
scene radio-write-commit: passed (18 step(s), 7166 ms)
desktop-write-reject=committed role=read-write handle=0x0027 winner=COMMIT
    outcome=COMMITTED before=00 after=78
```

The window logged a successful write and read `"x" (78)` back; the fixture receipt says the
peer stored exactly the armed request. `desktop::radio-write-reject a` still passes
(`winner=REJECT outcome=INJECTED_REJECT before=00 after=00`).

### A shared predicate was wrong, and only real hardware could show it

The first commit run **failed the fixture receipt while the App succeeded**:

```text
error: held response_write retired without a normal completion:
       winner=COMMIT outcome=COMMITTED flags=0x39f before=00 after=78
```

`mutation_committed` (`tests/peripherals/nrf52840/fault_control.py`) required
`callback_result == 0`, but the firmware records the write callback's **return**, which is the
accepted length: `att_fault.inc` sets `commit` only when
`callback_result == observed_len`. The offline emulator modelled a committed write as
`callback_result = 0`, so the predicate and its emulator agreed with each other and disagreed
with the peer. Fixed at the root: the predicate now requires
`callback_result == len(observed)`, and the emulator reports the accepted length for a commit.
`tests/peripherals/nrf52840` → 379 passed.

The fixture now also keeps the peer's receipt when the strict resolver refuses the outcome
(`status: unverified` plus flags/winner/outcome/before/after), so the next such failure names
the field instead of only the verdict.

## 2. The CLI is now a complete daemon client

The daemon already spoke these; the CLI did not:

| Command | Real Apple result (DK-A) |
|---|---|
| `descriptor read <char> <desc>` | `hex="00 00"` (the peer's own CCCD) |
| `descriptor write <char> <desc> <value> [--hex]` | covered by the fake end-to-end test |
| `rssi` | `-38 dBm` |
| `mtu [--request N]` | `mtu: unknown (write 512/20)` — Apple reports payload limits, not the negotiated MTU |
| `priority low\|balanced\|high` | typed refusal: `CoreBluetooth does not expose connection priority` |
| `refresh-cache` | typed refusal: `CoreBluetooth has no GATT cache refresh` |
| `bond` / `unbond` | typed refusals: no bonding initiation / no bond removal |

Three real defects were found while proving this, all fixed:

1. **The client waited exactly as long as the daemon.** `operation_timeout()` was the same
   10 s as the daemon's own `OPERATION_TIMEOUT_MS`, so any terminal produced at the daemon's
   deadline was reported as `timed out waiting for the daemon` — hiding the actual answer.
   `priority` looked like a hang; it is a 1.5 s typed refusal. The client budget is now the
   daemon's plus five seconds.
2. **A failed command never released the link.** Every command called `release()` on its
   success path only, so any `?` after `connect_for` left the connection up until the
   daemon's grace expired (15 s by default). The peer therefore stayed connected and the
   *next* scan missed its resumed advertisement. All peer commands now run through
   `with_peer!`, which disconnects and closes the lease whether the operation succeeded or
   not. Measured before/after: a refused `priority` followed by `rssi` used to fail with a
   10 s empty scan; now the next command finds the peer in 1-2 s.
3. **A silent scan window was reported as a daemon timeout.** `resolve_peer` now says
   `no advertisement matched "…" within 10s` when its own window expires, which is the
   truthful statement.

Tests: `examples/desktop/cli/tests/cli_client.rs` gained
`descriptors_rssi_mtu_priority_cache_and_bonds` (descriptor read/write, RSSI, MTU query and
request, priority, cache, bond/unbond across a real process boundary), and the unit suite has
`descriptors_resolve_by_short_or_full_uuid_and_never_guess`. Server tests: 29 lib + 4
process + 3 status.

## 3. Hex writes in the dashboard

The write input could only send UTF-8 text; a BLE workbench has to send arbitrary bytes. Each
writable characteristic now has a **Hex** toggle (the `+`-row `characteristic-write-mode`
testid) that switches the input to hex; `parseHexBytes` accepts spaces/colons/dashes and
returns `null` for empty, odd-length or non-hex input, which disables **Write** instead of
sending something the person did not type.

Scene `io-hex` (fake backend) writes `68 65 6c 6c 6f` and reads back `"hello" (68 65 6c 6c 6f)`:

```text
scene io-hex: passed (14 step(s), 490 ms)
readback: read 2: "hello" (68 65 6c 6c 6f)
```

`desktop::scenes` now runs nine scenes; the dashboard has 15 unit tests (3 new for the hex
parser).

## 4. Packaging and release chain

The bundle was not produced at all (`bundle.active = false`). It is now configured, and the
parts a machine can verify without a toolchain are gated:

- `tauri.conf.json`: `bundle.active`, `targets: ["app"]`, `identifier dev.blehub.desktop`,
  category/short/long description, `macOS.minimumSystemVersion 13.0`,
  `macOS.entitlements`, `icons/icon.icns`.
- `Entitlements.plist`: `com.apple.security.device.bluetooth` (inert until the app is
  sandboxed, declared now so a sandboxed build does not fail at runtime).
- `icons/icon.icns` + `icons/icon.icns.sha256`: generated by
  `tools/make_desktop_icon.py --icns` (`sips` + `iconutil`); the marker makes a stale
  conversion fail `desktop::icon-check`.
- `tools/desktop_bundle.py`: 13 offline invariants (bundling enabled/targets, identifier,
  product, version agreement across `tauri.conf.json`/`package.json`/`Cargo.toml`,
  `frontendDist` non-empty, icon listed + present + fresh, minimum system version,
  entitlement, Bluetooth usage strings, CSP without `unsafe-inline`). Seven unit tests break
  one invariant at a time.
- `desktop::app-bundle`: builds the unsigned `.app` with the human-installed Tauri CLI and
  **fails closed** with the install command when it is absent (it is absent on this Mac
  today, so that is the recorded result).

`desktop::tauri-gate` now includes `bundle-check`; `desktop::tool-test` runs 23 tests.

## 5. Daemon diagnostics (`serve --verbose`)

Diagnosing "the CLI's command did nothing" needed the daemon's own view of the session,
not a packet capture. `bleng-desktop serve --verbose` now writes one compact line per lifecycle
fact to stderr (`daemon.start`, `client.hello|grace|expired|release`,
`scan.start|stop|busy|stop.rejected`, `connect[.failed]`, `disconnect[.failed]`). The
lines carry ids, session numbers, counts and the typed error a caller already received —
never a characteristic/descriptor value, a peer address or advertisement bytes. They stay
on stderr so the `--stdio` carrier can keep stdout for length-prefixed frames.

A process-boundary test (`verbose_serve_logs_lifecycle_facts_on_stderr`) runs the real
binary with `--verbose` and asserts the lifecycle lines appear while stdout stays empty;
it passes. On a real RF run the pairing was clean for eight successive calls (1-2 s each):
every `client.hello` had its `connect`, and every command its `client.release`, i.e. the
earlier ~10 s gap between a refused command and the next scan is **not** reproducible with
the release fix in place — the fixture reports `restarts` with `failures=0`, and the honest
scan message now names any real miss. This is a diagnostic surface only; it changes no
protocol, host or BLE behaviour.

## Not proven

- A built, signed or notarized `.app` — the Tauri CLI is not installed and signing is a human
  step. `desktop::app-bundle` fails closed until both exist.
- A `.dmg` (targets is `["app"]`); the same recipe can add `--bundles dmg` once a `.app`
  builds.
- `priority`/`bond` **success** paths on Apple, which the platform refuses by design; only the
  typed refusals are proven there. The success paths are covered against the fake backend.
- The occasional ~10 s gap between a refused command and the next scan finding the peer is
  still observable once per daemon in these runs even after the release fix; the fixture
  reports `restarts` with `failures=0`, so the peer resumes, and the honest scan message now
  names the miss.
