# Desktop radio lane: the real controller, measured by scenes (2026-11-27)

The scene driver from [`2026-11-27-desktop-scene-driver.md`](2026-11-27-desktop-scene-driver.md)
run against the **production Swift `AppleBleBackend`** and the Mac's own controller, i.e. the
first time the desktop window touched a real radio. Candidate evidence for `PLAN.md` §5.7 /
Phase 7. No ABI change, no snapshot change. **No peripheral was connected** in this slice.

## What ran

`just desktop::scenes-radio` builds `--features apple-backend` against the bindings-only
staging and runs two plans in the real window:

| Scene | Steps | Time | Observations (verbatim from the receipt) |
|---|---|---|---|
| `radio-ready` | 7 | 183 ms | `adapter_state: powered_on`, `scan_authorization: authorized`, `connection_authorization: authorized`, `adapter_name: null` |
| `radio-scan` | 8 | 5 217 ms | 2 advertisements (`-75 dBm`, `-94 dBm`), `scan finished`, `phase: connected` |

Both receipts: `"verdict": "passed"`, `"resources": {"callbacks": 0}`.

What that proves, in order: the plugin's in-process session assembled a **real** Apple
backend (not the fake); `initialization` reported a powered-on adapter with both
authorizations granted; `scan_start` produced advertisements through CoreBluetooth and the
typed protocol; the UI rendered them; the app exited with native resources at zero.

## Two platform facts the receipts record

1. **`adapter_name` is `null`.** CoreBluetooth does not expose a controller name, so the
   plan reads it as `optional` and records `null` instead of inventing one. The scene still
   asserts the facts a platform *does* report (state, authorizations).
2. **The scan found two unnamed advertisers and no peer.** That is correct for this run: the
   nRF52840 multifunction peripheral was not powered/leased, so this slice proves the radio
   path, not the peer. Connect → GATT → notify against the physical device is the next round,
   and the scene plans for it (`scan` → `Connect` → `Discover GATT`) already exist for the
   fake; the real ones need the peer and a fresh lease.

## Authorization: what "permanent" means here

Measured today: **no prompt appeared**, and the grant survived many rebuilds of the binary.

- The app is **not bundled** (`bundle.active = false`) and is launched from a terminal, so
  macOS treats the **terminal** as the responsible process for Bluetooth (TCC). The grant
  therefore belongs to the terminal and is permanent for every rebuilt binary — that is why
  dozens of `cargo build` + scene runs produced no prompt.
- For the shipped artifact the grant must belong to the app: `examples/desktop/tauri/Info.plist`
  now carries `NSBluetoothAlwaysUsageDescription` (and the legacy
  `NSBluetoothPeripheralUsageDescription`), which Tauri merges into the bundle's Info.plist.
  Without it macOS terminates a backgrounded/bundled app on first CoreBluetooth use instead of
  asking. TCC then keys on the **bundle id + code signature**:
  - an ad-hoc/unsigned rebuild changes the code hash and **re-prompts**;
  - a stable signing identity (Apple Development / Developer ID) keeps the grant across
    rebuilds — that is the "permanent" half, and it is a human-only signing step.
- Resetting a grant is also human-only: `tccutil reset Bluetooth <bundle-id-or-process>`.
  No recipe does it, and none whitelists a helper.

## Evidence table

| Command | Result |
|---|---|
| `pixi run just desktop::scenes-radio` | `radio-ready` passed (7 steps, 183 ms); `radio-scan` passed (8 steps, 5 217 ms); `radio-connect`/`radio-gatt` fail closed at the peer lookup (see above) |

> **Continued the same day:** starting the DK-A fixture made the peer lane pass. See
> [`2026-11-27-desktop-radio-peer.md`](2026-11-27-desktop-radio-peer.md). The recipe changed
> as a result: `desktop::scenes-radio` now covers `radio-ready`/`radio-scan`, and one
> connecting scene runs as `desktop::scene-radio <name>` against an already-started fixture.
| `BLENG_DESKTOP_BACKEND=apple … --scene radio-ready` receipt | `powered_on` / `authorized` / `authorized`, `adapter_name=null` |
| `BLENG_DESKTOP_BACKEND=apple … --scene radio-scan` receipt | 2 advertisements, `scan finished`, `callbacks: 0` |
| `pixi run just desktop::scenes` | unchanged: 8/8 fake scenes pass |

## Peer lane: connect and GATT are written, and the peer is not advertising

`radio-connect` and `radio-gatt` drive the physical peripheral by its declared identity:
the advertisement whose text contains `BleHubMultiRfV2DK` (A: `BleHubMultiRfV2DKA`,
service `fd600000-…`; B: `BleHubMultiRfV2DKB`, service `fd700000-…`, per the canonical
profiles), then Connect → Discover GATT → read the read-only characteristic
`fff30000-…` (its initial value is `BleHub` = `42 6c 65 48 75 62`).

Today they **fail closed at the peer lookup**, and that is the measured state, not a code
defect:

| Measurement | Result |
|---|---|
| `radio-scan` receipt | 2 advertisements, both unnamed, neither carrying a v2 service UUID |
| `radio-connect` receipt | 38 advertisements, 0 matching `BleHubMultiRfV2DK` |
| `pixi run python -m tools.scan_ble --timeout 8 --json` (independent CoreBluetooth scan, not our daemon) | 45 devices, 16 named (`MX 8.3 - BT3`, `CMF Buds`, phones, …), **none** `BleHubMultiRfV2DK*`, no `fd600000`/`fd700000` advertised |

Two independent scanners agreeing rules out "our daemon filtered it": the DK is not
advertising. A peripheral stops advertising while it is connected to another central, and a
firmware that has not started (or is held in a BTP-controlled state) does not advertise
either. Deciding which is a physical/host-side check; this repository does not flash, reset,
flash-attest or take over an unleased BTP session to find out.

What is needed: the DK powered and **advertising** (LED/`BTP status` confirming it), and which
board (A or B). Then `just desktop::scenes-radio` runs all four scenes and the peer lane adds
`radio-connect`/`radio-gatt` receipts without any code change.

## A failed step now records what it saw

`radio-connect`'s failure surfaced a driver gap worth fixing: a failed `wait` used to put the
whole observed surface into the message and record `observed: null`. The receipt now carries
`observed` (the machine-readable last read, e.g. `count: 38` plus the node texts) and the
message is truncated with `…`, so a receipt is evidence and not a log line.

## Notes for the next slice

- The real-peer round needs the nRF52840 DK **advertising** with the managed multifunction
  firmware and a fresh lease; the scene should then assert the peer's name/service rather
  than `min_count: 1`. The plans for it already exist (`radio-connect`, `radio-gatt`).
- `radio-scan` waits for `scan finished`, so it is 5 s of wall clock by construction (the UI's
  Scan button asks for 5 000 ms). A shorter control would need a new button or a plan-visible
  duration; not worth it until a scene needs it.
- The `read … optional` step exists because of fact (1): a platform that does not report a
  value is not a scene failure, and recording `null` keeps that visible in the receipt.
