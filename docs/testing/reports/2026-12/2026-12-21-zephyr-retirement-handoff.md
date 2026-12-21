# Zephyr retirement handoff — 2026-12-21

## Scope

This is the current handoff for the BLEngine side of the Zephyr retirement effort. It covers
production RF routing, native desktop evidence, mobile legacy boundaries, and the exact remaining
work. It is not a commit or release note. The worktree is intentionally dirty; preserve all
unrelated user changes.

## Current hardware state

- DK-A: Rust/Embassy candidate, idle, observation disabled.
- DK-B: Rust/Embassy candidate, idle, observation disabled after the Rust ↔ Zephyr rollback loop.
- PCA10059: untouched. It remains the official nRF Sniffer/passive-capture auxiliary device, not a
  managed fixture. Do not flash, reset, open SWD, or add it to the RF retirement gate.
- No unknown device/session was adopted.

## Fresh physical evidence

### Native desktop peer-loss: passed

Recipe:

```sh
pixi run --locked --no-install just tauri::apple-native-peer-loss \
  --native-cli <pinned nrfix CLI> \
  --native-cli-sha256 c080ceaca43e5aede4dea744d809c0ec31937ab675df80fbd170c78182cea683 \
  --manifest-a <DK-A RustBuild manifest> \
  --manifest-a-sha256 26eca49e8324af141ba9d9479a42642913951afd1c6e4c7a00d7abec81ac96a9 \
  --manifest-b <DK-B RustBuild manifest> \
  --manifest-b-sha256 96e6cee902693f11662c4047f3d33fdd92080fd399330f33eabcc1775538c34c \
  --profile-a <A profile.bin> --profile-b <B profile.bin> \
  --snapshot-a <fresh A snapshot> --snapshot-b <fresh B snapshot> \
  --soak-seconds 5
```

Result:

- `verdict=passed`;
- A executed exact-bound `GAP_DISCONNECT`;
- CoreBluetooth observed `link ended (unrequested): 2`;
- B survived as `connection 3` and read back `READ_1`;
- five-second dwell passed;
- final resources were `callbacks=0`, `connections=0`, `pending_io=0`, `peripherals=0`;
- both native owners closed idle with observation disabled.

Evidence:

```text
receipt.json SHA256:
b2cd9471b29165201bfda012d50ddb8667d0edd55e129942668d6615a7a15f5e

native-peer-loss.json SHA256:
d6aa4093f2061f7f7feb9dc5ff245efd1f2542c81cfbf16cdd939d4ccafd920c

Apple workbench SHA256:
1850616903a58fd73a049c487c93b89fd13a9610e866ef7b6c832e642f60a7bf
```

Report:

- `docs/testing/reports/2026-12/2026-12-21-native-desktop-peer-loss.md`
- `docs/testing/reports/2026-12/2026-12-21-native-desktop-peer-loss.zh-CN.md`

### Native desktop indication, custom ATT reject (`0x03`), and 30s peer-loss soak: passed

Fresh physical runs on the same pinned Rust CLI (`c080...a683`), DK-A/DK-B RustBuilds, and Apple
workbench (`1850...a7bf`):

- `radio-indication` (`native-indication-d5c3c01d-c33c-4c5f-adfe-48e465b2f508`):
  `receipt.json` `9582660027c4c2c0daecc19532e449c6bf06f5f6983374d4d61af3230cc1ec24`,
  `native-indication.json` `65d5547fb1c4771453b248e437c4e2d01a4a56a88d34fed69dd6dbaa568a4c6d`.
- `radio-write-reject --write-error 0x03` (`native-faults-634e9ffd-9160-4f61-a717-7e954fcdc9b8/desktop-write-reject`):
  `receipt.json` `6e7edc4a00e51add34b89530650457391358c521f281234605d34d909efaebf0`,
  `nrfix-native-terminal.json` `63cfab39b56e31944f0767654fc35993c021eb1574b92bf7411200977046dd13`
  (`att_code=3`, `outcome=rejected`, `after=00`).
- `radio-peer-loss --soak-seconds 30` (`native-peer-loss-949da6b9-7a22-4df0-832e-9687b8a7a0dd`):
  `receipt.json` `f870d5ae61c0113b8d4b89ad4810e1d22de4cf3509db3ba1f70b19dc742832d1`,
  `native-peer-loss.json` `fb0fdd44310c336f0bc698ce179752de54c73013881385f80d1795542edfe06a`;
  independent post-run `nrfix inspect` matched both closing idle snapshots:
  - DK-A: `b0be83817f2913e6d61880c4afd69b0633f0d5544673f3c0c0a7061f556bde4a` (`generation=17`, `idle=true`, `observation_enabled=false`)
  - DK-B: `a069e22382a2a91d3a164c7bd7b0451c61de5eee31e683e956d0a59dfb081bc6` (`generation=3`, `idle=true`, `observation_enabled=false`)

Report:

- `docs/testing/reports/2026-12/2026-12-21-native-desktop-indication-fault-soak.md`
- `docs/testing/reports/2026-12/2026-12-21-native-desktop-indication-fault-soak.zh-CN.md`

## Native wheel admission readiness

`tools/fixture_runtime.py` now admits both the transitional `py3-none-any` wheel and per-platform
pinned `cp312-abi3` native wheels (`[target.<pixi_target>.pypi-dependencies]` or
`[pypi-dependencies]`), verifying host OS/architecture tags, rejecting free-threaded CPython, and
checking the macOS Mach-O CPU header before loading. It verified the newly built macOS arm64 PyO3
candidate wheel (`e475fc08fa9c6e86de423714a3c2f56c428f297f73ad6cfb0789794cca5863bb`).

## Production routing changes

`tools/rf/cli.py` now requires:

- production: `--fixture-backend native`;
- Zephyr reference/history replay: `--fixture-backend zephyr-v2 --reference-only`;
- `native + --reference-only`: rejected;
- `zephyr-v2` without `--reference-only`: rejected.

The direct legacy Android/iOS runner parsers also require `--reference-only`, so an old
`DirectFixture` runner cannot be accidentally invoked as a production managed lane.

Production mobile documentation examples in both:

- `docs/testing/mobile-scene-lanes.md`
- `docs/testing/mobile-scene-lanes.zh-CN.md`

now use `native`. The Zephyr path is described only as reference/history replay.

Relevant guards/tests:

- `tools/tests/test_fixture_retirement.py`
- `tools/tests/rf/test_rf_cli.py`
- `tools/tests/rf/test_managed_native.py`

## Validated commands

BLEngine:

```text
pixi run --locked --no-install just lint                         passed
pixi run --locked --no-install just docs-check-mermaid            passed
pixi run --locked --no-install just test::tools \
  'fixture_retirement or rf_cli or managed_native or handoff_vocabulary'
                                                                   passed: 38 tests, 86 subtests
```

## Remaining BLEngine work

1. Decide whether multi-minute continuous desktop soak beyond the single-owner 60-second `nrfix gatt`
   window is required for P7 sign-off, or explicitly bound the desktop soak gate to the verified
   30-second split dwell.
2. Re-run the full native mobile gate on the final candidate when physical phones and the final
   committed Rust DK inputs are ready.
3. After `nrfix` publishes its native host archives and platform PyO3 wheels, switch `pixi.toml` /
   consumer pins to the published native artifacts and verify a clean Zephyr-free consumer install.
4. Do not re-admit `zephyr-v2` to release/ABI closed-loop steps; it is reference-only.
5. Keep `DirectFixture` and Python reference modules only for explicit historical/reference replay
   until the formal P7 review removes them.

## Important failure history

- The first native peer-loss attempt used a stale CLI that lacked `serve-once --events`; it was not
  RF evidence.
- The next failures exposed real bugs: standard BTP GAP disconnect was not handled by the DK UART
  adapter, host restart polling rejected `Starting + restarts=0`, the runner used a nonexistent
  handoff enum member, and cleanup raced the coordinator. These are fixed and covered by the passed
  targeted tests.
- Do not rewrite those failed `.work` attempts; they remain diagnostic history.

## Safety / worktree rules

- Do not commit, push, reset, stash, clean, or discard existing dirty changes.
- Do not print local ports, serials, credentials, or private `.work` logs.
- Do not run a second transport on a leased DK.
- Do not flash PCA10059.
