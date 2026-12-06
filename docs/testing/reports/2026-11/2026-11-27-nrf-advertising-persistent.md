# nRF52840 tester: declared advertising policy (`persistent`), provisioned on both DKs (2026-11-27)

Follow-up to [`2026-11-27-desktop-radio-peer.md`](2026-11-27-desktop-radio-peer.md).
Candidate evidence for `PLAN.md` §5.7 and Phase 7. **Real RF**: Mac controller, production
Swift backend, two physical nRF52840 DKs. No mobile ABI change.

## The problem, restated

That report measured the image advertising once per fixture process: after a Central
disconnects, the peer is not discoverable again until the fixture restarts. Reading
`contrib/zephyr/tests/bluetooth/tester/src/btp_gap.c` showed this is **BTP semantics, not a
defect**: `le_connected()` clears `BTP_GAP_SETTINGS_ADVERTISING`, `le_disconnected()` only
emits an event, and `start_advertising()` returns `-EALREADY` while advertising.

A conformance DUT should keep that behaviour. A peripheral under a Central-side test should
not: a real beacon advertises again, and a scene that wants a second connection must not race
a host-side re-advertisement.

## What changed (one image, two policies)

Vendor service `0xff`, new opcode **`0x20`**:

| Direction | Bytes |
|---|---|
| request | `policy` (0 = `one-shot`, 1 = `persistent`) |
| response | `version`, `policy`, `armed`, `advertising`, `restarts` (u16), `restart_failures` (u16), `last_resume_error` (i8) |

- `armed` is the host's declaration (`start advertising` sets it, `stop advertising` clears
  it); a connection never changes it. `advertising` stays the controller's actual state.
- `start advertising` now **re-declares** (stops the current set and applies the new request)
  instead of failing with `-EALREADY`.
- Under `persistent`, a disconnect resumes the **retained** advertisement — parameters and
  payload are copied out of the BTP command buffer, which is reused.
- `one-shot` stays the firmware default. A `one-shot` session sends no policy command at
  all, so every existing lane's BTP conversation is unchanged.

### The one real obstacle

The first honest attempt failed: `restarts=0 failures=3`, and the added
`last_resume_error` field reported **`-12` (`-ENOMEM`)**. With `CONFIG_BT_MAX_CONN=1`, the
connection object is still held while the `disconnected` callback runs, so a connectable
start cannot get a slot. The resume now runs on the system workqueue 10 ms later; that is
also why the disconnect event reaches the host first.

## Files

| Repository | Change |
|---|---|
| `contrib/zephyr` (`VIDLG/zephyr` `main`) | tester commit `cc7f86a9bbcdfec5cf313ceb25b09bd1355ddb99`: policy state, retained advertisement, deferred resume, vendor opcode 0x20, `last_resume_error` |
| `nrftest` | `upstream.lock.toml` pinned to that commit; `tools/blehub_fixture_policy.py` expects the twelve ordered capabilities |
| `blehub` | image declarations and tracked contracts gained `advertising-persistent-v1`; `fixture_contract.MULTIFUNCTION_CAPABILITIES`; `fixture_session` session schema 2 with `advertising_policy`; `btp_commands` policy codec/read-back; `direct_fixture` declares it after provisioning and reports `NRF52840_DIRECT_STATE`; new `desktop_session.py` + `test_desktop_session.py`; desktop scenes `radio-reconnect`, `radio-two-peers`; recipes `peripheral::nrf52840-desktop-session`, `desktop::radio-fixture`, `desktop::scenes-radio-peer` |

Session policy is fail-closed: `prepare_session(advertising_policy="persistent")` refuses a
contract without the capability, so an old image fails at session creation instead of 25 s
into a scan.

## Provisioning (explicitly authorized)

Built, contract-exported, flashed and attested on both DKs:

> Superseded the same day by the write-capacity image (same capabilities, new digests): see
> [`2026-11-27-fixture-gatt-write-capacity.md`](2026-11-27-fixture-gatt-write-capacity.md).
> The hashes below describe the advertising-policy revision only.

| DK | J-Link | Normalized image | Result |
|---|---|---|---|
| A | `1050252028` | `92281da29997586d8cb39f3622d885bc5bb916ad7a23b8e85bda2376df2b84f8` | flash + installed-image attestation passed |
| B | `1050251479` | `b05dbd6d1595eff511158b70f28c3a0d691b18f4ffde01bf79a39b64500a6888` | flash + installed-image attestation passed |

One mistake is recorded rather than hidden: the first `firmware-provision-dk` run for B
targeted the **configured** debugger serial (`1050252028`), i.e. DK-A, and flashed B's image
there. DK-A was immediately re-flashed with its own image and re-attested; B was then
provisioned with `NRFTEST_DEVICE_SERIAL` / `NRFTEST_DEVICE_PORT` / `NRFTEST_DEBUGGER_SERIAL`
overrides. Both attestations above come from the corrected runs.

The machine-local `autopts_root` also had to point at a checkout that contains the pinned
AutoPTS commit (`contrib/auto-pts`, clean at `83ac7d28`): the attested workspace was on an
older revision and `verify_upstream` refuses a mismatch. That is an environment fix, not a
firmware change.

## Evidence

One fixture process, one session, `advertising=persistent` reported by the firmware:

| Scene | Steps | Time | Result |
|---|---|---|---|
| `radio-connect` | 12 | 1 228 ms | connect → disconnect |
| `radio-reconnect` | 14 | 1 752 ms | connect → disconnect → **connect again on the resumed advertisement** (no second scan: a stale row would be a fake witness, so the proof is that the second connect succeeds) |
| `radio-gatt` | 15 | 1 745 ms | discover GATT, read `fff30000` = `"BleHub"` |

At `nrf52840-stop`, the image itself reported
`NRF52840_DIRECT_STATE advertising=True armed=True restarts=6 failures=0 last_error=0` —
six resumes across the run (connect/reconnect/gatt and the scan lane's teardown), zero
failures. `radio-ready` and `radio-scan` also passed in the same fixture lifetime.

## Two peers at once

The pair needed a lifecycle of its own, because the single-fixture provider keeps one pid
file. `multi_fixture` gained a **detached pair mode**:

- `start` mints nothing itself; it takes one frozen session per device
  (`--fixture-request dk_a=PATH --fixture-request dk_b=PATH`), validates that each session
  names that device's port and the same profile bytes, starts both children in their own
  sessions, waits for each `NRF52840_DIRECT_READY`, and writes a state file
  (`.work/desktop-radio/pair/fixture-pair.json`, mode `0600`) with `pid`/`pgid`/`log`;
- `stop` signals only recorded groups whose `pgid` still matches the live process; a pid
  that was reused is reported and the state file is **kept**, so a live peer is never
  silently forgotten;
- `status` reports the pair without signalling it and exits non-zero if a peer is gone;
- `serve` accepts `--fixture-request`, so each child runs the same attested session the
  single-peer path uses (installed-image proof + declared advertising policy).

Recipes: `desktop::radio-fixtures`, `desktop::radio-fixtures-status`,
`desktop::radio-fixtures-stop`.

Evidence: both DKs ready with `advertising=persistent`, then `radio-two-peers` passed in
**16 steps / 1 620 ms** — scan finds both `BleHubMultiRfV2DKA` and `BleHubMultiRfV2DKB`,
connect to A (`connection 2`), disconnect, connect to B (`connection 3`), disconnect. At
stop, A reported `restarts=7` and B `restarts=1`, both `failures=0 last_error=0`.

Offline: `python -m unittest discover -s tests/peripherals/nrf52840 -t .` → OK (371
tests), including the new `test_desktop_session`, the pair state-file tests, and the
emulator receipts that now carry the policy.

## Not proven here

- **Conformance (auto-pts GAP/ADV)** was not run: PTS is a Windows installation and is not
  available on this Mac. The mitigation is structural, not a claim: the default is still
  `one-shot`, the one-shot path keeps its old observable behaviour, and the fault/attestation
  surfaces are untouched. Running the GAP/ADV suite against this image is the gate that
  should precede treating the firmware change as reviewed.
- **The other firmware consumers** (RN Android/iPhone lanes) were not re-run. Their sessions
  are `one-shot`, so their BTP traffic is byte-identical, but that is reasoning, not a run.
- **`radio-two-peers`** is now executed and passing (see above); what is still untested is
  a *fault* interaction across the pair (only one peer is ever connected at a time, because
  the host owns one connection).
- Linux/BabbleSim, Windows, and any new contract freeze are out of scope.
