# 2026-12-14 nRF52840 DK firmware upgrade and recovery

Both designated DKs now run the two-pass images built against Zephyr `d3e0d6716ef82087d4d710e44fd13849d415b00b`. This report continues the [fixture ownership review](2026-12-14-fixture-ownership.md). The failures below remain part of the record.

## Source and image identity

The two local Zephyr commits `0a6fb7a5d06a550353eefecdeb8fd1c0d4dc0865` and `d3e0d6716ef82087d4d710e44fd13849d415b00b` separate QUERY from advertising policy and start the ATT test owner before GAP registration. Both use Git sign-off with the local default identity. The AutoPTS client is at `7cd3bbfa61b8f22fbf639e187cffc1a87fc655f9`. Both forks were clean, with the commits still local. Other machines need those commits to resolve the pins in `nrftest/upstream.lock.toml`. The BLEngine and nrftest working trees contain local changes.

`just setup-upstream-sources` synchronized West. `just verify-upstream` verified 69 active projects, the two pinned checkouts and Zephyr SDK 1.0.1. For each slot, `just firmware-build-dk-image`, `just firmware-export-contract` and `just firmware-check-contract` ran against the matching declaration and profile. The full HEX map and embedded normalized digest were checked before programming. The build logs retain Kconfig dependency warnings and an unused-function warning on B.

| Slot | Runtime name | Capabilities | FLASH | RAM |
|---|---|---|---|---|
| [A](../../../../tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-a.json) | `RF-Test-A` | 12 | 380,288 B | 100,648 B |
| [B](../../../../tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-b.json) | `RF-Test-B` | 13 | 384,980 B | 103,272 B |

| Slot | SHA-256 of HEX confirmed for programming | Normalized SHA-256 returned over BTP |
|---|---|---|
| A | `4b007b77899a463aeb355a1f91badb5fb253f17d24e82e0533dc7abd3ec8f40b` | `6a17c66f650b4e849b7f383774e4ffe11136723f3dcd30c472cbee083f3b5956` |
| B | `64e3c42d3895360e4ae67a67ffb009984ece345f67fd6f6631abaa2fd5145632` | `7179e0314366b2e47317435b86d104a7a656422c1200986385a4ea1837b5ef87` |

Each `just firmware-provision-dk` run used the selected board's full USB serial, corresponding debugger serial and mapped VCOM. The programmer and the subsequent BTP session held exclusive access in sequence under the same device lease. Both final reports recorded `complete`, `passed` and no cleanup error. No debugger recovery or erase-all command was requested.

Private build and device evidence is under `nrftest/.work/release-dk-d3e0d671-20261214/`. The `reports-a/firmware-provision-dk/` report ends in `fe22aa0047f14360a8c764b8b72b1b43.json`. The B report ends in `e8b7c8165f0e4458a70171806eb55309.json`. The [runtime ZIP](../../../../tests/peripherals/nrftest-fixture.zip) has SHA-256 `76388ca7cfaa84440d0218340ae450bf64c77d3aa14031b50bc5aa8da084a0d4`. Both previous identities in `.work/desktop-radio/pre-upgrade-0a6fb7a5-20261214/` matched their archived contracts. Preparing a new RF session with either old contract was rejected.

## Cold-start regression on B

The pre-upgrade B image advertised observation support but rejected `0x23`. The first replacement from `0a6fb7a5` passed installed-image verification. Two independent cold AutoPTS sessions then returned `GET_LIMITS` result 7. Direct BTP reproduced `02 07` for `GET_LIMITS` and `01 03` for QUERY. Registering GAP alone changed the responses to successful 61-byte and 156-byte payloads. See `nrftest/.work/release-dk-0a6fb7a5-20261214/verified/b-{cold,gap}-control.json` and the failed probe reports in that directory.

The fault mailbox submitted work to a queue started by `bt_enable()` during GAP registration. The final revision starts the same cooperative queue at `POST_KERNEL` for ATT fault builds. CONFIGURE and READ still require a ready host. The cold attestation test was compiled for the DK. The native observer harness passed 3,366 checks normally and with ASan/UBSan. Both QUERY samples matched the AutoPTS data. `checkpatch.pl` reported zero errors and warnings on both patches.

After reprogramming B, `just host-notification-observation` passed with matching boot identities, profile 2, batch flags 3, flush 1 ms and capture disabled. The GAP and GATT probes both returned `UNKNOWN_CMD` before and after the query. A returned valid cold limits and the expected `unsupported` capability skip (exit 2). Neither probe fell back to `0x20`. After RF, the same B boot identity was observed with capture still disabled. Both leases could be reacquired. See `cold-a.json`, `cold-b.json`, `reports-{a,b}/` and `post-rf-{a,b}/` under the final build root.

## Recovery and fault evidence

The following directories are relative to BLEngine `.work/desktop-radio/`. Each attempt retained its own session and output. The physical runs used the Mac CoreBluetooth backend.

- `faults-49a002d4-7d11-4a96-9817-d3cb8335b9cb` failed CCC disable verification despite 19 passing App steps. The first failure recorded `RETIRED`, `REJECT`, `INJECTED_REJECT`, flags `0x299` and unchanged `0100`. These flags include `REARMABLE`. The original report omitted the counters. A later read of that exact ticket on the same boot showed all six counters zero in `postmortem-49a002d4-retained-ccc.json`. Transient UART evidence is a plausible explanation. The initial counter values remain unknown. The failed run stays failed.
- `release_hold()` now permits bounded read-only STATUS polling when only the shared UART evidence counter is pending. The ticket and outcome must remain fixed, the operation is resolved once, and success still requires all six counters at zero. Synthetic tests covered stalled evidence, another active owner and a changed result. Both refusal paths now retain diagnostic STATUS on failure when available.
- `faults-41171c67-7307-4b2c-8668-36d98f1e8998` failed when a reconnect reached the fixture while it was checking advertising. The host now observes the first link's end and zero connections, sends the existing `resume` handoff and awaits `resume-applied` before scanning again. Receipt verification requires acknowledgement.
- `just tauri::radio-recovery` passed 38 steps in 4,497 ms under `faults-8c5c53e1-1808-475b-995f-3d87d33fe93e/`. Three more runs through the same window runner under `recovery-check-ef943919-33c7-462a-90a4-11cc2ca4adb3/` passed in 3,784, 3,833 and 3,208 ms. Each received `ef`, observed connection 2 end unexpectedly, rediscovered GATT on connection 5, recorded an empty read-only row before reading `READ_1` and confirmed two ends. All four native counters reached zero. The updated acknowledgement validator accepted all four retained receipts.
- `just tauri::radio-indication` passed 16 steps under `faults-723655d0-13ed-4f31-9f24-f92ee59eb189/`. The `fff50000` row contained `ef`, and the unsubscribe handoff completed.
- `just tauri::apple-radio-faults` and `just desktop::apple-faults` each passed all 18 write, 13 CCC enable and 19 CCC disable steps. The refused writes preserved `00`, `0000` and `0100`. See `faults-c349a63c-54a1-4f39-aca6-478b15c28a4e/` and `faults-058bde75-363a-4461-bec7-1418215953e9/`. The browser suite also passed after handoff alignment in `faults-e537b07e-d3a0-4ee7-80f0-965fd285341a/`.
- `just peripheral::nrf52840-multi-readiness` passed for both boards. `just tauri::apple-peer-loss 0` passed 38 steps in 3,440 ms under `peer-loss-d786bd65-85ca-48fa-9a55-036e51c01b24/`. The read on B used the original connection 3 after A ended. Both fixtures stopped and all four native counters were zero.

## Offline gates

The checks used `pixi run --frozen --no-install` in each owning repository. Counts overlap across suites.

- nrftest `just lint`, `just test` (1,317 tests and 761 subtests passed, one Windows-only skip), `just fixture-runtime-check` and both contract checks passed. AutoPTS passed 67 tests in its local environment.
- BLEngine `just fmt`, `just lint`, `just test::tools-fixture` (1,554 passed), `just desktop::desktop-e2e` (27 passed) and `just verify` passed. The Rust workspace passed 950 tests with 10 ignored. Six API snapshots matched and all six packages verified.

These runs cover a short macOS RF matrix and cold/warm control probes. The additional mobile and extended-duration matrices remain deferred.