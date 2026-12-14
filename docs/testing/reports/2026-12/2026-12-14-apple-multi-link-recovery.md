# 2026-12-14 Apple multi-link and recovery RF candidate

No BLE regression observed on the dirty `6946b350` checkout. Physical runs used `pixi run --frozen --no-install just` and fresh leases for nRF52840 v2 A (`jlink:<dk_a-serial>`) and B (`jlink:<dk_b-serial>`). Inventory and multi-readiness passed.

## macOS Rust CoreBluetooth via Tauri

Five rounds of `tauri::apple-two-peers` followed by `tauri::radio-recovery` passed 15/15 scenes and 340/340 steps. Receipts totalled 76.345 seconds across five minutes. Binary SHA-256 `eb095278410fada04dec7f95b4e003112d20c3524af67be6729090d7ba30f348`.

- Each round read `fff30000` on A with both links up. After A's requested disconnect, B retained connection 3. Both returned `426c65487562` (`BleHub`). Sequential A → B switching passed.
- Separately, A delivered `ef`, ended connection 2 unrequested and reconnected explicitly as 5 or 6. All 15 exits reported zero callbacks, connections, pending I/O and peripherals.

`.work/desktop-radio/multi-recovery-20261214/01` through `05` retain receipts, fault markers and logs pointing to 15 distinct sessions verified with `verify_receipt`. All fixture processes stopped.

## iPhone Tauri workbench

`tauri::ios-managed-scene --scene recovery-ten` initially refused takeover before RF. Captured inventories reproduced the refusal. Archived only that attempt's quarantined observation lock. `react-native::formal-host-ios-release-app` matched and released the managed `dev.blengine.workbench` installation.

`verify_scan_bundle` verified both attempts under `.work/tauri-ios-managed/recovery-ten-20261214-{a,b}/`.

- `78ef855b-cf4a-41da-8cfb-7cc65264cc53` retained `scenario_status=not_run`.
- `d46275a5-c40d-4925-8cf4-4a5690197e2b` passed 428/428 steps in 38.507 seconds. One owner read `fff10000` = `00` ten times across ten unrequested drops and nine reconnects. Shutdown counters reached zero. Advertising stopped, resources closed and leases released.

Android stopped at preflight because its sequence uses root for installation. Host gate pending.

## Unexpected A disconnect while B remains active

`pixi run --frozen --no-install just tauri::apple-peer-loss 300` derives a macOS plan from `radio-two-links.json`. The optional dwell is 0–300 seconds, split evenly before and after A's drop. The workbench samples link counts every five seconds. Evidence lives in `.work/desktop-radio/peer-loss-<run ID>/`.

| Run ID | Dwell | Workbench receipt |
|---|---:|---|
| `58e519e9-6577-4bb9-b85e-d2056e206b1c` | 10 s | 42/42 steps, 17.446 s |
| `0ddb658d-bee2-41c3-a549-7c328f7c4310` | 300 s | 158/158 steps, 308.377 s |

Both used the Mac binary above and four distinct attested sessions. Only A received the BTP disconnect handoff. Connection 2 ended `unrequested`. B retained ID 3 through its first `fff30000` read, from no displayed value to `426c65487562`. Both exits reached resource zero. The final verifier replayed both receipts. This covers idle dwell and fresh readback. Sustained traffic and system loss remain unverified.

**Failures retained.** Pilot `85d32163` checked subscription immediately. Explicit deadlines fixed the plan. The long run's DK-A exit diagnostic reported `advertising=False armed=True restarts=523 failures=1 last_error=-12`. Fresh attempts `5dcdd6ba` (300 s), `7671ab33` (0 s) and `9401076e` (300 s) all failed at DK-A `GAP start advertising` with BTP `0x01` before workbench launch. Both boards passed read-only image attestation. That round ended with recovery blocked. No reset or flash was attempted then. Provider stopped and both serial ports were free.

`test::tools-fixture` passed 1,530 tests. `lint` passed.

## DK-A advertising recovery and peer-loss fix

**Confirmed double restart.** The provisioning receipt for DK-A image `7eec5c77…` identifies Zephyr `cd51f1f728cdb689f71c24924fcf073c9e9c0ff6`. In `tests/bluetooth/tester/src/btp_gap.c:245`, persistent mode schedules a restart 10 ms after disconnect. `direct_fixture.py:1452` also issued GAP start upon receiving the event. Its `recovery-ready` marker proved host command acceptance even when firmware reported a failed resume. In this revision `subsys/bluetooth/host/adv.c:279,868` can return `-ENOMEM` for advertiser or connection allocation. The overlap is a plausible trigger. The precise exhausted resource remains unknown. Later BTP `0x01` reports generic failure.

**Recovery.** Before recovery DK-A reported idle, no peer and no advertising. Under a fresh serial-bound lease, `nrftest`'s `PyLinkTargetResetDriver` reset and resumed only DK-A. No unsecure request, erase, flash, bond operation or host radio change. The boot nonce changed, image digest matched and isolated advertising start and passive close passed. Evidence under `.work/desktop-radio/dk-a-recovery-8eea4ad1-73fd-4e55-859d-8780a83d7935/`.

**Recheck.** The multi-DK worker now leaves restart to firmware, requires one fresh restart without new failures and records `resume.json` and `close.json`. The same Apple workbench hash above passed three fresh `tauri::apple-peer-loss` runs in one DK-A boot.

| Run ID | Dwell | Steps | Restarts |
|---|---:|---:|---:|
| `212cec2c-718f-49d2-ba61-2fb0665ce28f` | 10 s | 42/42 | 0 → 1 |
| `b38cdd9f-67e1-4588-8797-1205b07a72a5` | 300 s | 158/158 | 1 → 2 |
| `5eb97061-9224-46cf-b454-7764385a9a28` | 0 s | 38/38 | 2 → 3 |

Each receipt confirmed B's fresh read on connection 3, zero shutdown counters and zero resume failures. DK-A closed with advertising inactive. Both ports were free. `test::tools-fixture` passed 1,534 tests and `lint` passed. Other single-peer coordination paths were unchanged.

## Final read-guard candidate

After the native identity guard and the bounded teardown changes, `pixi run --frozen --no-install just tauri::apple-peer-loss 10` passed 42/42 steps. Run `21ab312a-976f-4c06-8719-1433e63192b2` used workbench SHA-256 `d7bac7389a74f4e865dcc75584279068300f24437e708eb0361ced3af4fbd6a8`. B kept connection 3 and completed the post-loss read. Firmware restart count advanced from 15 to 16 with zero failures. Both fixtures stopped and the four native resource counts reached zero. The 300-second results above belong to the earlier build.

The Android installation preflight issue above was subsequently resolved and verified in the [Android shell installation and recovery report](2026-12-14-android-tauri-shell-recovery-overlap.md).
