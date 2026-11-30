# Desktop peer-side write refusal (`desktop-write-reject`), real RF (2026-11-27)

Follow-up to [`2026-11-27-fixture-gatt-write-capacity.md`](2026-11-27-fixture-gatt-write-capacity.md).
Candidate evidence for `PLAN.md` §5.7. **Real RF**: Mac controller, production Swift backend,
DK-A running the write-capacity image. No firmware or ABI change in this slice.

## Why the executor lives in the fixture

On the desktop lane the **daemon is the Central** and the **fixture process owns the BTP
session**. No third process can ARM between the link coming up and the App's first write, so
the fixture has to execute the fault itself:

- the scene declares the exact request it will send (a control document, written before the
  fixture starts);
- the fixture waits for a live peer, binds the firmware ticket to that exact request, waits for
  the firmware's `HELD` statement, and resolves it `REJECT`;
- the fixture publishes the **peer's own receipt** (`before`/`after`, `winner`, `outcome`).

The App's evidence stays separate: the scene asserts that the App's error line names the ATT
status. Neither side claims the other's fact — the fixture never says what the App received,
and the App never says what the peer stored.

## What was added

| Where | Change |
|---|---|
| `tests/peripherals/nrf52840/desktop_fault.py` | control document + executor + receipt verification + `python -m ...desktop_fault {control,verify}` |
| `direct_fixture.py` / `provider.py` | coordination mode `desktop-write-reject` (requires `--fixture-request` and `--coordination-path`; validated before the detached fixture is spawned) |
| `examples/desktop/tauri/scenes/radio-write-reject.json` | connect → discover → write `fff10000` → the App's error must name `att 14` |
| `just/desktop/mod.just` | `desktop::radio-write-reject <a\|b>` — writes the control, mints the session, starts the fixture, runs the scene, verifies both receipts, stops the fixture (`trap` on exit) |
| `tests/peripherals/nrf52840/test_desktop_fault.py` | 7 offline tests: control validation, ARM/HELD/REJECT against `support/hold_fixture`, receipt checks that refuse one hiding a commit |

Control document (`desktop-write-reject-control.json`):

```json
{"schema_version": 1, "scenario": "desktop-write-reject", "operation": "write",
 "role": "read-write", "request_hex": "78", "decision": "reject"}
```

Receipt (`desktop-write-reject-receipt.json`) carries the session/contract/profile identities,
the bound `requested_hex`/`before_hex`, the retired `winner`/`outcome`/`phase`, `after_hex`, the
raw `firmware` status document, and `refused`/`committed`. `verify` fails closed unless the
captured request is the declared one, the decision ran, and a refusal stored nothing.

## Engine constraint found (why the payload is one byte)

The fault engine caps a captured write at the pre-state value length: the host codec
(`fault_control.ArmRequest.encode`) requires `len(requested) <= len(before)`, and the firmware
enforces the same (`subsys/bluetooth/host/att_fault.inc` rejects `expected_len > before_len` and
sizes `fault.after_len = before_len`). A **longer** write therefore cannot be held by this
engine; refusing one would need the after-buffer bounded by the request, which is a firmware
change on its own. The scene writes the single byte `x` (`78`) against the `00` pre-state, which
is a real refusal on a real attribute. The *longer-write* path itself is already covered by
`radio-io` (3 bytes), the CLI (9 and 20 bytes) and the bleak matrix (up to 64 bytes).

## Evidence

`pixi run just desktop::radio-write-reject a`:

```text
scene radio-write-reject: passed (18 step(s), 2907 ms)
desktop-write-reject=rejected role=read-write handle=0x0027 winner=REJECT
    outcome=INJECTED_REJECT before=00 after=00
nrf52840_fixture=stopped
```

The App-side line the scene recorded:

```text
error [host]: BLeng: BLeng operation failed: Gatt: CoreBluetooth characteristic write with
response failed [Apple CBATTErrorDomain/14, att 14]
```

The fixture receipt for the same run: `requested_hex=78`, `observed_hex=78`,
`before_hex=00`, `after_hex=00`, `refused=true`, `committed=false`, `phase=RETIRED`,
`outcome=INJECTED_REJECT` (`att_fault` status wire retained under `firmware.status_wire`).

This is the first desktop run that exercises the ATT-fault engine end to end, and it is also
the end-to-end proof of the `BleEventError` display change: the platform's ATT status reaches
the window's log line with its domain and code.

Offline: `tests/peripherals/nrf52840` 378 tests OK (7 new); `ruff check`/`format` clean on the
new files; `just --fmt --check` clean.

## Not proven

- A `commit` decision on hardware (the mode supports it; only the refusal was run).
- Read or CCC holds on the desktop lane (the executor is write-only by its declared
  `operation`; adding one is a new declared value, not a code path change).
- Anything about the mobile lanes: this is a desktop executor, and it does not replace the
  managed RN scenes.
