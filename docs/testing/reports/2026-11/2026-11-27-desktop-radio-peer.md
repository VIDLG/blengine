# Desktop radio peer lane: connect and GATT against the nRF52840 fixture (2026-11-27)

Follow-up to [`2026-11-27-desktop-radio-scenes.md`](2026-11-27-desktop-radio-scenes.md).
Candidate evidence for `PLAN.md` §5.7 and Phase 7. **Real RF**: the Mac's own controller,
the production Swift `AppleBleBackend`, and a physical nRF52840 DK. Fake backend not involved.
No mobile ABI change.

## What the user authorized

Operating the DK by starting the canonical fixture — not by flashing or resetting it. The
installed image was resolved from the device, never assumed from a local build.

## Fixture bring-up (canonical, no new authority)

1. `peripheral::nrf52840-doctor` (non-destructive) reported the live image as
   `nrf52840_profile=blehub-nrf52840-multifunction-v2-a` with the five role handles
   (`read-write` 39, `updates` 41, `indications` 44, `read-only` 47, `write-only` 49) over
   BTP on `/dev/cu.usbmodem0010502520281`.
2. A session was frozen with the canonical `fixture_session.prepare_session` — v2-a
   `contracts/…-a.json` + `profiles/…-a.json`, service `fd600000-0000-4000-8000-000000000000`
   — into `.work/desktop-radio-<x>/session/` (git-ignored). Four separate sessions were
   frozen, one per attempt: `f02170f4`, `15f3635f`, `2d8943a4`, `716fb773`.
3. `peripheral::nrf52840-direct-start <fixture-request.json>` started the provider-owned
   fixture; startup performs the live BTP attestation before it mutates GATT or advertises.
4. An **independent** CoreBluetooth scan (`tools.scan_ble`) then saw
   `BleHubMultiRfV2DKA` at RSSI −45 dBm advertising `fd600000-0000-4000-8000-000000000000`.

## Results

| Scene | Receipt | What it proves |
|---|---|---|
| `radio-connect` | 12 steps, 1 963 ms, `passed`, `resources.callbacks=0` | the window's scan found `BleHubMultiRfV2DKA`, `connect` reached CoreBluetooth, the connection frame rendered, `Disconnect` closed it and the connection row disappeared |
| `radio-gatt` | 15 steps, 2 800 ms, `passed`, `resources.callbacks=0` | `Discover GATT` returned `gatt: 2 service(s)`, five fixture characteristics appeared in the pinned surface, and reading `fff30000` produced `"BleHub"` (`42 6c 65 48 75 62`) |

`radio-gatt`'s receipt carries the exact observations:
`"gatt": "gatt: 2 service(s), session 3"` and
`"read_only": "char fff30000-0000-4000-8000-000000000000 read \"BleHub\" (42 6c 65 48 75 62)"`.
Both runs used `desktop::apple-window-build` (bindings-only staging + `--features apple-backend`)
and the same in-process scene driver as the fake scenes.

## Measured fact that changed the recipe

> **Fixed the same day (firmware).** The image now supports a declared `persistent`
> advertising policy and resumes after a link ends; one fixture carries every connecting
> scene. See [`2026-11-27-nrf-advertising-persistent.md`](2026-11-27-nrf-advertising-persistent.md).
> The measurements below are the pre-fix behaviour and are kept as the reason for that change.

The first `desktop::scenes-radio` run passed `radio-ready` (7 steps), `radio-scan` (8 steps,
5 230 ms) and `radio-connect` (12 steps, 889 ms), then `radio-gatt` failed at its advertisement
wait: 25 s of scanning produced 47 advertisements and **none** named `BleHubMultiRfV2DK`.

Two independent measurements say why: after a Central disconnects, the installed image does
not resume advertising — an 8 s scan immediately after `radio-gatt` disconnected found zero
`BleHub` entries and zero `fd600000` advertisements, while the fixture process was still
alive. So **one fixture process provides one advertisement window**, and every connecting
scene needs a fresh fixture start (and, by the session contract, a fresh immutable session).

The recipe was split accordingly instead of producing a gate that cannot pass:

- `desktop::scenes-radio` — `radio-ready` + `radio-scan` only (no DK needed);
- `desktop::scene-radio <radio-connect|radio-gatt>` — one connecting scene, run against an
  already-started fixture; the recipe never takes physical control.

Both new entries were re-run after the split and passed (`radio-connect` 1 963 ms,
`radio-gatt` 2 800 ms), and the fixture was stopped afterwards with the port returned.

## Not proven here

- Why the image does not re-advertise after a disconnect. That belongs to the firmware/image
  owner; the desktop lane only records the behaviour it measured and refuses to assume it.
- Notification/indication/CCC/fault control over the desktop path. Those stay with the RN and
  native-HIL lanes that own their coordination modes.
- Board B (`fd700000`, `BleHubMultiRfV2DKB`). Only DK-A was exercised.
- None of this is a mobile ABI, iOS, Android or Linux claim.
