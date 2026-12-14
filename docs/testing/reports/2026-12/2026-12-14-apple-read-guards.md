# 2026-12-14 macOS notification turnover and read guards

**A legitimate read remained blocked after same-link rediscovery.** `Connection::validate_read` reported `bleng.dispatch_rejected.invalid_state` with the notification-source reuse diagnostic. The receipts expose logical IDs only. Native pointer identity and the arrival of a late callback are unverified.

## Candidate and method

Dirty `6946b350`, Rust Apple backend, Tauri workbench SHA-256 `d273fade2bb60ae46b0f77d91230ac2e24d2331cf56327df4ba865f75f2d7b2e`. Ran `pixi run --frozen --no-install just tauri::apple-window-gate`, `desktop::web-stale` and `tauri::apple-peer-loss 10` with the same prefix. Apple source fingerprints stayed stable. The Dashboard covered 40 fresh inputs.

The three DK-A runs below used temporary Dashboard plans, `prepare_peers` and `start_peer` with fresh leases. Sequenced `publish` handoffs set and read back distinct bytes on the fixture's `fff20000` value handle 41 before acknowledgement. Evidence lives under `.work/desktop-radio/apple-read-guard-20261214/<run ID>/`. Step completion includes observing errors. The read outcomes were checked separately against the event logs and characteristic rows.

| Run ID | Physical observations |
|---|---|
| `30dba6da-bcaa-42fe-add3-63e6fbccc6ec` | Connection 2, GATT session 3, characteristic 13 read `00`. Three enables delivered `a1`, `b2`, `c3` once each in order. Disable and re-enable taps were adjacent. Re-enable steps took 109 and 56 ms including UI polling. After final disable, DK-A stored `d4`. The display retained `c3` during the 400 ms quiet check. Reads were refused in sessions 3, 7 and 8. Neither rediscovery displayed a value for this row. `fff30000` still read `426c65487562`. |
| `07b0a455-f04b-4484-8e84-b5d988c22d98` | One `a5` notification, acknowledged disable, then DK-A stored `f6`. Rediscovery 3 → 5 on connection 2 blocked the first retry. Explicit reconnect as connection 6, session 7, characteristic 53 returned `f6`. |
| `2a806677-a981-441d-a013-eed563192866` | Without a subscription, same-link rediscovery 3 → 4 read `e7` after an initial `00`. |

Dual-peer run `54166987-f1d8-4d9e-bf67-b8b4018eaa7e` passed 42 steps. A ended unrequested on connection 2. B retained connection 3 and freshly read `426c65487562`. DK-A resumed advertising once with zero failures.

All four shutdown receipts reported zero callbacks, connections, pending I/O and peripherals. DK-A close receipts confirmed inactive advertising and released resources. Fixture processes stopped and both serial ports were free. No resets, radio changes or firmware changes occurred in this round.
