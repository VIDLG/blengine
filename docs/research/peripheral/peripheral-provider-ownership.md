# Peripheral fixture ownership

[中文](peripheral-provider-ownership.zh-CN.md) · [Fixture guide](../../../tests/peripherals/nrf52840/README.md) · [Architecture plan](../../../.plan/PLAN.md)

## Where to make a change

| Source | Responsibility |
|---|---|
| `nrfix/crates/nrfix-protocol` (`#![no_std]`, `#![forbid(unsafe_code)]`) | Canonical full-duplex COBS + IEEE CRC-32 wire framing, `Request` / `Response` / `Event` schema, `BoardCaps`, `ImageAttestation`, and dynamic `ProfileHandles`. |
| `nrfix/embedded/nrfix-board` & `nrfix/embedded/nrfix-dk` | Pure-Rust `#![no_std]` board state machine (`FixtureController`) and Embassy + TrouBLE + `nrf-sdc` nRF52840 DK firmware (multi-connection isolation, ATT read/write/CCC fault rules, dynamic GATT changes, burst streams, advertising updates, LE 1M/2M PHY & link-parameter control). |
| `nrfix/crates/nrfix` & `nrfix/crates/nrfix-probe` | Canonical Rust native SDK (`FixtureClient`, `Session`), top-level CLI (`nrfix {ping, inspect, gatt, flash, verify-image, project-profile, dk inventory}`), cross-process physical lock (`~/.cache/nrfix/resource-locks/`), and `probe-rs` SWD worker. |
| `nrfix/bindings/python` | Sole `nrfix` Python distribution (`cp312-abi3` PyO3 wheel, zero third-party Python dependencies): `project_profile`, `load_profile`, `canonical_identity`, `dk_inventory`, `ping`, `inspect`, `VerifiedImage`, and `DeviceLease`. |
| BLEngine [Layer 1 Rust RF harness](../../../tests/rf-rust/), [test peripherals](../../../tests/peripherals/), [RF tools](../../../tools/rf/), [scenes](../../../tests/scenes/), and [test hosts](../../../tests/consumers/) | Pin the reviewed PyO3 `nrfix` wheel by SHA-256 in `tests/peripherals/wheels/<sha256>/` (`pixi.toml` / `pixi.lock`), freeze A/B profile inputs, orchestrate Central actions, and seal/verify RF evidence. |

Legacy Zephyr toolchains, BTP, AutoPTS, `socat`, pure-Python `nrfix/src/nrfix/`, `nrfix-fault`, `nrfix-update`, and PCA10059 managed-fixture paths are retired.

## One lock and one transport per board

Every native Rust CLI (`nrfix`) and PyO3 (`DeviceLease`) caller shares the same physical lock root (`~/.cache/nrfix/resource-locks/`) keyed by the canonical J-Link / nRF USB serial. A busy board or identity mismatch fails closed before opening the serial port. Never open a second transport on a leased DK or adopt an unknown peer.

- **Layer 1 (direct Rust RF, `tests/rf-rust`):** drives `bleng::Bleng` in-process against `FakeBackend` (18 offline contract scenes) and real macOS CoreBluetooth + DK-A/DK-B (21 live hardware scenes via `just rf::rust-apple`) over `nrfix gatt`, resolving all 10 characteristic/CCCD/descriptor handles dynamically from `ProfileHandles`.
- **Layer 2 (Python cross-platform integration, `tools/rf/` + `tools/desktop/`):** uses the shared single-protocol `NrfixGattController` (`tests/peripherals/nrf52840/nrfix_controller.py`) and `fixture_profile.py` over `nrfix gatt` + `nrfix inspect` to drive mobile test hosts (RN, Flutter, Tauri on iOS/Android) and thin desktop UI smoke tests, sealing v2 `bundle.json` / `session.json` evidence verified offline by `python -m tools.rf.evidence`.

## Refresh and verify the test dependency

Edit `nrfix`, verify it from the `nrfix` root, and build the reviewed PyO3 wheel:

```sh
pixi run just verify
pixi run just python-native-check <MATURIN_PATH> <DK_ARTIFACT_DIR> <MANIFEST_PIN>
```

Follow [the dependency update procedure](../../../tests/peripherals/README.md). BLEngine pins the reviewed wheel by SHA-256 under `tests/peripherals/wheels/<sha256>/`. Verify the wheel bytes before installation with `python -m tools.fixture_runtime`, then run `pixi run just peripheral::profiles-check` to verify the installed PyO3 package and frozen A/B profiles (`tools/rf/check_profiles.py`). Production packages have no fixture dependency.

Run `pixi run just test::tools-fixture` (or `pixi run just peripheral::nrf52840-test`) to exercise the [peripheral controller, inventory, readiness, and slot-config tests](../../../tests/peripherals/nrf52840/tests/) directly against the pinned wheel — no sibling checkout path or `sys.path` hook is required.

## Firmware and live evidence

`embedded/nrfix-dk` builds reproducibly offline via `pixi run just firmware-build-dk` in `nrfix` and emits verified manifest-pinned images (`image_sha256`, `profile_sha256`) for `dk_a` (`RF-Test-A`, `fd600000-0000-4000-8000-000000000000`) and `dk_b` (`RF-Test-B`, `fd700000-0000-4000-8000-000000000000`).

Future builds require clean, pinned sources. Programming requires explicit authorization for the selected DK and a fresh lease (`nrfix flash`). Ordinary checks and RF runs never flash or reset a board; every live RF run performs preflight and postflight `nrfix inspect` idle proofs (`mode == 0`, `active_connections == 0`, `active_fault_rules == 0`).

[Earlier provider proposal](nrf52840-provider-independence.md) · [RF evidence](../../testing/reports/README.md)
