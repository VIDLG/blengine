# 2026-12-14 Fixture ownership and neutral profiles

## Tested scope

The macOS Tauri workbench exercised two designated nRF52840 DKs using the existing installed images, the new host profiles and the direct BTP runner. `RF-Test-A` and `RF-Test-B` are the configured advertisement selectors. The read-only payload is `READ_1` (`52 45 41 44 5f 31`). The initial user description is `Events`. The dual-link test reads the characteristic. The `0x2901` user description was checked offline. Separate physical tests exercised both directions of the `0x2902` client configuration descriptor.

`pixi run --frozen --no-install just tauri::apple-peer-loss 0` completed 38/38 steps on each of three runs. The workbench SHA-256 was `ab7e6e216e849581093e85cd59af07751269284faa234cc3255de19fe5aab783`.

| Run | Scope |
|---|---|
| `85819ae4-cd8a-43eb-80dc-3623b99bfaa4` | Initial neutral profiles and Dashboard selectors |
| `f989f5dc-05a0-4029-ad8b-7b83d517b3c1` | Service-scoped mapping, ordered capabilities and schema-2 session receipts |
| `fb8279f2-789a-47c3-bcad-e46db617109c` | Strict slot and descriptor checks, shared coordination modes, final dual-link execution in 5,485 ms |

All three runs read A, observed its unrequested end, retained B on connection 3 and obtained a fresh read from B. Four native counters reached zero and both fixtures stopped. The local bundles are under `.work/desktop-radio/peer-loss-<run id>/`. The final two device receipts preserve the original capability order. The old image identity fields remain unchanged. No board programming, firmware reset, or OS radio changes were performed.

## Desktop CCC handoffs

Two fresh `dk_a` sessions used `desktop_session.mint`, `MultiFixtureController` in single-device mode and the same Apple workbench. Each run verified its live fixture identity before and after the scene. Separate attempt directories under `.work/desktop-radio/ccc-review-d33e537a-5ba3-4d80-874c-e009384082de/` preserved the earlier coordination logs.

| Scene | App steps | Before | Observed request | After | Fixture exit |
|---|---|---|---|---|---|
| `radio-ccc-enable-reject` | 13/13 | `0000` | `0100` | `0000` | 0 |
| `radio-ccc-disable-reject` | 19/19 | `0100` | `0000` | `0100` | 0 |

Both firmware receipts reported an injected refusal, no commit and complete owner cleanup. All four App counters reached zero. Offline tests on temporary copies exposed an acceptance bug when the summary contradicted the mode, commit or cleanup facts. After the verifier began decoding the retained STATUS, both originals replayed successfully and seven modified copies per case were rejected. The original bundles were left untouched.

## Source-only checks

The Zephyr checkout started at `59455455dbfc9211259b0763a04ebc1c637d04bd`. The native observation harness reproduced a collision between advertising policy and QUERY on vendor opcode `0x20`. With QUERY moved to `0x23`, normal and sanitized host runs each passed 3,357 checks. The 13 wire samples were checked separately. This says nothing about QUERY support on the previously installed DKs.

The AutoPTS checkout started at `83ac7d28e480c0cb6a36eeb6f5bc00ea28daae47`. Its decoder test reproduced acceptance of a 1,020-byte payload. The corrected upper bound is 1,019 bytes for a 1,024-byte frame. The six focused cases cover the limit, controller index, length and identity decoding.

Both upstream revisions remain pinned to the original commits. `verify_attestation_prerequisites()` rejected the locally modified AutoPTS checkout before transport access. The provisioning path checks those prerequisites under its lease before any flash or debugger recovery and checks them again at attestation. Source changes require review and updated pins before a clean release build. No new DK firmware was built or installed. The RN and Flutter probe plan now carries the target on the opening step. Their host tests used local mocks. No extended or additional mobile RF matrix was run.

## Final verification

The commands below used `pixi run --frozen --no-install` in the owning checkout unless otherwise noted.

| Checkout | Checks | Observed result |
|---|---|---|
| BLEngine | `just fmt`, `just lint`, `just peripheral::profiles-check`, `just test::tools-fixture` | Both slot profiles passed. All 1,612 tests passed, including the separate-process `nrftest` profile and USB comparisons. |
| BLEngine | `just verify` | Workspace 950 passed, 10 ignored. Tauri plugin 80 passed, 3 ignored. Dashboard 148, desktop tools 227, RN 126, Tauri 78 and Flutter 71 passed. Six reviewed snapshots matched. All six local packages verified. |
| `nrftest` | `just fixture-check` for A and B, `just lint`, `just test` | Both declarations matched. 917 tests and four subtests passed. The Windows-only portable DTC test was skipped on macOS. |
| Zephyr | `python3 tests/bluetooth/tester/notification_observation/run.py --build-dir build-notify-host` with `--wire-fixture` and separately `--sanitize` | Both runs passed. Three compiler shadowing warnings remained per run. `scripts/checkpatch.pl` reported zero errors and zero warnings. |
| AutoPTS | `.venv/bin/python -m pytest -q test/test_blehub_attestation.py` and `.venv/bin/ruff check` on both changed files | Six tests passed and Ruff passed. |

Five saved Android bundles from `sequence-20261213-naming-b` passed the historical inventory check for disconnect, I/O, notification, scan and write rejection. The current verifier rejected all five at the retired `0x2901` value. The historical reader returned `current_policy_verified=False`. Two previously recorded characteristic-write refusals also passed the narrower desktop firmware STATUS check. These offline checks add no mobile RF runs.

See the [ownership guide](../../../research/peripheral/peripheral-provider-ownership.md) for the repository boundaries and the [fixture guide](../../../../tests/peripherals/nrf52840/README.md) for the live proof and historical replay rules.

## Follow-up after moving the runtime to nrftest

The final [test archive](../../../../tests/peripherals/nrftest-fixture.zip) has SHA-256 `f3d3a2ca1378b59f9c3462fde22672c51966c1c20fcf0924f106f3ef3bb46ff3`. The owner checkout was `nrftest` at `38bb2f1da9ca375dbf644c94136bcb9a2abd17ef` with local changes. `just fixture-runtime-check` compared the archive and its digest to that working tree. A separate Python process imported the actual ZIP with `-I -S -B` in an empty directory and checked both profiles, contracts and attestation codecs.

Review reproduced two simultaneous opens using one borrowed lease, a doctor write after replacement of the lock file, interrupted acquisition retaining a kernel lock, a pending command after a serial error and loss of the original startup error when close also failed. Temporary files, simulated USB identities and synthetic serial ports reproduced those failures. The regression tests now require one active transport per lease, permanent retirement of its guard, failure on a changed lock, and preservation of independent cleanup errors. Direct BTP, AutoPTS, VCOM detection, capture and the crash probe all reserve a transport before opening a port. A clean Python process can import either the host or the builder without loading the other.

### Live checks with the original firmware

Each `just tauri::apple-peer-loss 0` attempt created a separate directory under `.work/desktop-radio/peer-loss-<run id>/`. Each passed all 38 steps, observed A end, read B on the original connection 3, reported zero callbacks, connections, pending I/O and peripherals at exit, and stopped both fixtures.

| Run | Host changes | Duration |
|---|---|---|
| `6bd21714-279a-4d14-9040-e2b7c66552f4` | Driver moved into the test archive | 4,348 ms |
| `e1ccebd9-a1bd-4e88-848a-6866a74196ab` | Exclusive transport reservation and guarded doctor | 4,282 ms |
| `c67ea74c-b260-4030-a1c8-db6f20aa1eee` | Final archive including guarded VCOM detection and capture | 3,058 ms |

`just tauri::apple-radio-faults` and `just desktop::apple-faults` ran the same three plans through the Tauri window and browser respectively. Each scene had a fresh `dk_a` process, live image receipt, control file, host log, App receipt and peer receipt. The runner checked the attested process before and after execution, matched the refusal to that session, and required a clean fixture exit. The window receipt also showed all four native counters at zero. Browser receipts record the executed plan and observations.

| Scene | Window steps | Browser steps | Peer value before, requested, after on both hosts |
|---|---|---|---|
| `radio-write-reject` | 18/18 | 18/18 | `00`, `78`, `00` |
| `radio-ccc-enable-reject` | 13/13 | 13/13 | `0000`, `0100`, `0000` |
| `radio-ccc-disable-reject` | 19/19 | 19/19 | `0100`, `0000`, `0100` |

The window evidence is in `.work/desktop-radio/faults-77df4607-b30a-4408-aae1-125649c4a0d1/` and the browser evidence in `.work/desktop-radio/faults-ed0f5204-7d52-4c51-afdc-04099def704e/`. Independent read-only `attestation.capture()` runs verified the frozen image contracts including ordered capabilities for A (12) and B (13). Both leases were released. The private provenance files remain in `.work/desktop-radio/attestation-2751dc11-14b8-4ab4-896f-cc70581dae66/`.

### Fork changes and deployment boundary

The updated Zephyr native harness ran normally and with ASan/UBSan. Each run passed 3,360 checks with three shadow warnings. The producer emitted 13 wire samples. The two QUERY samples with opcode `0x23`, `default-off` and `final-query`, matched the AutoPTS fixtures exactly. `scripts/checkpatch.pl` found no errors or warnings. AutoPTS `.venv/bin/python -m pytest -q test/` passed 67 tests and Ruff passed on the changed sources and tests.

Two diagnostic ARM builds per slot used the actual A/B declarations and profiles. All four completed 433 build steps. The normalized image hashes matched across both passes and 24 artifact digests were rechecked under `nrftest/.work/diagnostic-arm-ab-20261214-033240Z/`. Kconfig dependency warnings and an unused function warning for B remain. The following hashes identify diagnostic builds only.

| Slot | FLASH | RAM | Normalized SHA-256 |
|---|---|---|---|
| A | 380,256 B | 100,648 B | `b577495ee879a5344c9fc39abc36716caba6e9f5f7d8c60fc99b14aa28bd4d64` |
| B | 384,900 B | 103,272 B | `8209b85dbda10a7fad17dad2fe4cb661a0137429742ef241ff5b0f9fa95a9b37` |

Both ELFs dispatch `0x20` to the advertising policy handler. Only B registers `0x21`–`0x23`, with `0x23` dispatching to `notify_query`. `just verify-upstream` rejected the modified Zephyr checkout. Separate `verify_firmware_sources()` and `verify_host_sources()` calls confirmed that both forks still need clean pinned revisions. No release manifest, replacement contract, flash, target reset or live `0x23` verification was performed. The previously installed B image already declares observation support. The capability list alone cannot identify the new dispatch table.

### Checks on the migrated tree

These results use `pixi run --frozen --no-install` in the relevant checkout. The protocol tests moved to `nrftest`. Counts across suites overlap and should be read separately.

| Checkout | Checks | Observed result |
|---|---|---|
| `nrftest` | `just fixture-check` for both slots, `just fixture-runtime-check` with the BLEngine ZIP, `just lint`, `just test` | Both slots and archive matched. 1,162 passed, 722 subtests passed and the Windows-only test was skipped. |
| BLEngine | `just fmt`, `just lint`, `just test::tools-fixture` | Both frozen inputs matched. 1,525 tests passed. |
| BLEngine | `just verify` | Rust workspace 950 passed, 10 ignored. Tauri plugin 80 passed, 3 ignored. Dashboard 148, desktop tools 233, RN 126, Tauri 78, Flutter 71 and packaging 174 passed. Six API snapshots matched and six packages verified. |
| BLEngine | `just desktop::desktop-e2e`, `just tauri::gate` | All 27 browser tests and 24 workbench tests passed. The gate also verified both embedded frontends. |

## Second review of device ownership, protocol handling and provisioning

AutoPTS commit `7cd3bbfa61b8f22fbf639e187cffc1a87fc655f9` contains the eight reviewed files. All eight staged file digests matched the review inventory and `pytest -q test/` passed 67 tests. `nrftest/upstream.lock.toml` now selects this local commit. `verify_host_sources()` accepted the clean checkout. The commit has not been pushed. The ZIP used for the following final BLEngine runs has SHA-256 `fc4694a1d6aad9f07e2933d6d02c5d0132def7e85703b3ccbfad1790dcc81049`.

### Installed image results

The read-only `just host-notification-observation` probe ran separately on each mapped DK. Both returned identities matching their original frozen contracts and both reported clean teardown. Reports are in the configured `nrftest` reports directory under `fixture-notification-observation/`.

| Board | Observation result | CLI exit | Report |
|---|---|---|---|
| `dk_a` | `legacy-installed-image`, capability absent, skipped before QUERY | 2 | `20261214T062649.612333Z-75063c10b0c7416cb2cbecb43e090dff.json` |
| `dk_b` | `query-unsupported`, declared capability but rejected QUERY `0x23` | 1 | `20261214T062651.930206Z-ee2467ebe7c14e07bcd3611f1b262539.json` |

B remains a **failed observation probe** on the installed firmware. No fallback to advertising command `0x20` was attempted. The separate desktop RF results below do not establish support for the revised QUERY.

### RF runs and software checks

- `just peripheral::nrf52840-multi-readiness` verified fresh one-shot requests, both live receipts and clean fixture exits in `.work/peripheral/nrf52840/multi/readiness-4tacyoyj/`.
- `just tauri::apple-peer-loss 0` passed 38 steps in 3,763 ms in `.work/desktop-radio/peer-loss-4548c992-aa4e-4662-945f-4b5427a31c07/`. B stayed on connection 3. All four counters reached zero and both fixtures stopped.
- `just tauri::apple-radio-faults` and `just desktop::apple-faults` each passed all 18 write, 13 CCC enable and 19 CCC disable steps. Both retained the original values `00`, `0000` and `0100` after the refused requests. The evidence directories under `.work/desktop-radio/` are `faults-e40c5bb8-2d82-4110-8441-b78a6cec57f3/` and `faults-9f06b1a1-1ea7-49e9-b28e-4a32d7a991c6/` respectively.
- BLEngine `just fmt`, `just lint`, `just test::tools-fixture` (1,536 passed) and `just verify` passed. The latter checked all six API snapshots and six local packages. `nrftest` passed `just lint`, `just test` (1,301 passed, one Windows-only skip, 761 subtests), both `just fixture-check` calls and `just fixture-runtime-check` with the BLEngine ZIP.

Offline regression coverage includes port reassignment, lock replacement during response and cleanup, duplicate responses, hidden GAP events following a response, bounded event queues, shared deadlines, epoch changes during ATT reads, invalid STATUS frames, ambiguous USB selection and interrupted programming. The new snapshot verifier accepted both two-pass ARM diagnostic pairs and rejected six in-memory variants with extra address data. The programmer and reset tests used simulated hardware.

`just verify-upstream` still rejects the modified Zephyr checkout at `59455455dbfc9211259b0763a04ebc1c637d04bd`. The release build, contract export, programming and confirmation of the new B query remain pending. No board was flashed or reset during this review.
