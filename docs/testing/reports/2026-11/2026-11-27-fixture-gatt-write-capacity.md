# nRF52840 tester: attribute values grow to the ATT maximum (2026-11-27)

Follow-up to [`2026-11-27-desktop-cli-client.md`](2026-11-27-desktop-cli-client.md), which
recorded the write failure as open. Candidate evidence for `PLAN.md` §5.7. **Real RF**: Mac
controller, production Swift backend, two physical nRF52840 DKs. No BleHub ABI change.

## The symptom

Every characteristic write **with response** failed against the fixture, whatever the transport:

```text
$ bleng-desktop write --name BleHubMultiRfV2DKA fff10000 "hello cli"
BLeng operation failed: Protocol: CoreBluetooth characteristic write with response failed
$ bleng-desktop read --name BleHubMultiRfV2DKA fff10000
value: 00                                  # unchanged
```

The fake backend and every read path were fine, so the suspect was the Apple write path or the
missing `CBATTError` code in the message.

## Root cause

An independent Central (bleak, real CoreBluetooth, same DK, one connection) produced this matrix:

| length | `response=True` | `response=False` |
|---|---|---|
| 1 | ok | ok |
| 2 | `CBATTErrorDomain Code=13` | ok |
| 3 | Code 13 | ok |
| 8 | Code 13 | ok |

Read-back after the 1-byte write returned `b'\x01'`, so the write path itself committed. ATT
**0x0D (Invalid Attribute Value Length)** is produced by the **peer's ATT server**: in
`tests/bluetooth/tester/src/btp_gatt.c`, `struct gatt_value` used `len` as *both* the current
length and the size of the storage allocated at provisioning time, and `write_value` rejected
`offset + len > value->len`. The fixture's characteristics start from a one-byte value
(`initial_value_hex: "00"`), so any longer write was refused by the firmware. RTT/AutoPTS never
saw this because conformance writes fit the value that was provisioned.

It was never an Apple/Swift/host defect.

## What changed

`contrib/zephyr` (`VIDLG/zephyr` `main`) commit
`cd51f1f728cdb689f71c24924fcf073c9e9c0ff6`:

- `struct gatt_value` gains `capacity`, separate from `len`.
- `value_ensure_capacity()` grows the value buffer geometrically up to
  `BT_ATT_MAX_ATTRIBUTE_LEN` (512) and never shrinks it; storage comes from the same
  `server_buf` as before, so nothing new is preallocated per characteristic.
- `write_value` accepts any `offset + len <= 512`, commits the bytes and sets
  `len = offset + len` (the old code set `len = len`, which was also wrong for prepared long
  writes that land at a non-zero offset).
- `alloc_value` (`BTP_GATT_SET_VALUE`, and the fixture's own provisioning) accepts a length
  change instead of requiring an exact match.
- Errors keep their ATT meaning: `offset > len` → 0x07 (Invalid Offset), `offset + len > 512`
  → 0x0D, tester storage exhausted → **0x11 (Insufficient Resources)**.
- Growth is serialized by a mutex: BTP commands run on the tester command thread while ATT
  callbacks run in the Bluetooth host receive thread, and both append storage from the same
  `net_buf`.
- `notify_observation.inc` is untouched: it snapshots bytes from the BTP command, never from
  the value buffer.

One image family, same declared capabilities. `one-shot` sessions and the advertising policy
are unchanged.

## Files

| Repository | Change |
|---|---|
| `contrib/zephyr` | tester commit `cd51f1f728cdb689f71c24924fcf073c9e9c0ff6` (capacity + growth) |
| `nrftest` | `upstream.lock.toml` pinned to that commit; `tools/blehub_fixture_policy.py` capability list committed with it |
| `blehub` | tracked contracts `tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-{a,b}.json` carry the new `image_sha256` |

## Provisioning (explicitly authorized)

Both DKs were rebuilt, contract-exported, flashed and attested:

| DK | J-Link | HEX SHA-256 | Normalized image | Result |
|---|---|---|---|---|
| A | `1050252028` | `d63b95981bf5bbd44e7da1a58b8455f771947e68a18f5ae39d9109bcb0a6d1a7` | `7eec5c77a5d5a3df5bc21f1ea90d54c34cfef7795e68ec4d818e3b9d43fd475f` | flash + installed-image attestation passed |
| B | `1050251479` | `a18f584189b7ee4c379f21d4caef74f5a27c33c3999ff58e0a430ccf17481d77` | `f3a3ea4c27f5fd24b72f4efd91e31ec483e02d01b1158855e4bbf0e83469c205` | flash + installed-image attestation passed |

The first B attempt passed A's HEX digest as the confirmation and was refused **before flashing**
(`HEX confirmation mismatch: expected a18f5841…`); the second run used B's own manifest. Both
contracts differ from the previous revision only in `image_sha256`.

Attestations: `.work/desktop-radio/attestations/2026-11-27-write-capacity-{a,b}.json`.

## Evidence

### Window scene (production Swift backend, real peer)

`pixi run just desktop::radio-fixture a`, then:

| Scene | Steps | Time | Result |
|---|---|---|---|
| `radio-io` | 16 | 2 223 ms | writes `cli` (**3 bytes, with response**) to `fff10000`, reads back `63 6c 69` |
| `radio-connect` | 12 | 1 433 ms | connect → disconnect |
| `radio-reconnect` | 14 | 2 881 ms | connect → disconnect → connect on the resumed advertisement |
| `radio-gatt` | 15 | 1 929 ms | discover, read `fff30000` = `BleHub` |

`radio-io` is the direct witness: before the firmware change the same plan wrote nothing and the
read returned `00`. Fixture exit: `advertising=True armed=True restarts=12 failures=0
last_error=0`.

### CLI (daemon over UDS, real peer)

`pixi run just desktop::apple-gate`, `bleng-desktop serve --backend apple --socket …`, then:

```text
write fff10000 "hello cli"             → written: true
read  fff10000                         → 68 65 6c 6c 6f 20 63 6c 69  "hello cli"
write fff10000 "0123456789abcdefghij"  → written: true             (20 bytes)
read  fff10000                         → 30 31 … 69 6a              (20 bytes)
```

GATT discovery is unchanged (8 standard + 5 fixture characteristics, `fff10000` advertised as
`read write write-without-response`). The CLI exited with `adapter: powered_on` and both
authorizations `authorized`.

A `--write-type without-response` write followed immediately by the CLI's own disconnect does
**not** land: the command is accepted by the platform (`written: true` is the submission
terminal, not delivery) and the link closes before CoreBluetooth flushes it. On a link that
stays open it does land — see the independent matrix below.

### Independent Central (bleak), one connection

| check | result |
|---|---|
| write with response, lengths 1/2/3/8/20/64 | all committed, read-back length matches |
| write without response (`cmd-without-response`) | committed after 1 s |
| zero-length write | value becomes 0 bytes |

## Not run

- RN lanes on this image revision (their sessions are `one-shot`; the BTP conversation is
  unchanged, but the byte-for-byte claim is unverified).
- `radio-two-peers` on this image.
- AutoPTS GAP/ADV/GATT conformance (PTS is Windows-only, not on this Mac).
- A write-with-response longer than 512 bytes (not expressible as one ATT attribute value).
