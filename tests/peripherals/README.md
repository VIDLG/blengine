# Physical RF Peripherals (`tests/peripherals/`)

[English](README.md) · [简体中文](README.zh-CN.md) · [Tests overview](../README.md)

`nrfix` is the pure-Rust single-protocol BLE test fixture platform (COBS + CRC-32 + Embassy/TrouBLE DK firmware, physical resource locks, Rust native CLI/SDK, `probe-rs` SWD worker, and PyO3 `abi3` Python wheel). BLEngine owns only the test hosts, scenario handoffs, frozen profile snapshots, and sealed evidence.

## Layout & Ownership

- **[`nrf52840/firmware/profiles/`](nrf52840/firmware/profiles/)**: Frozen A/B Multifunction v2 profiles (`multifunction-rf-v2-{a,b}.json`). Every live session verifies the installed board firmware and profile digest via `nrfix inspect` / `nrfix gatt`.
- **[`nrf52840/nrfix_controller.py`](nrf52840/nrfix_controller.py)**: Shared Layer 2 single-protocol `nrfix gatt` NDJSON controller (`NrfixGattController` / `NativeGattOwner`) used across desktop, Tauri, and mobile RF orchestrators.
- **[`nrf52840/fixture_profile.py`](nrf52840/fixture_profile.py)**: Profile loader preferring pure-Rust PyO3 `nrfix.load_profile` with strict JSON fallback.
- **[`nrf52840/slot_config.py`](nrf52840/slot_config.py)**, **[`nrf52840/device_config.py`](nrf52840/device_config.py)**, **[`nrf52840/inventory.py`](nrf52840/inventory.py)**, **[`nrf52840/native_readiness.py`](nrf52840/native_readiness.py)**: Machine-local `dk_a` / `dk_b` resolution (`blengine.local.toml`), J-Link USB inventory via `nrfix._native.dk_inventory()`, and two-board `nrfix inspect` readiness verification.
- **[`wheels/<sha256>/`](wheels/)**: Reviewed, content-addressed pure-Rust PyO3 `abi3` `nrfix` wheel pinned in `pixi.toml`. Never link to a sibling checkout or modify a wheel in place.

## Runtime Admission & Wheel Updates

Run `python -m tools.rf` and `python -m tools.rf.evidence` in fresh processes. Before importing `nrfix`, [`tools/fixture_runtime.py`](../../tools/fixture_runtime.py) (`rf_runtime()`) rejects preloaded `nrfix` / `nrftest` modules, checks the pinned wheel SHA-256 and native binary header (Mach-O on macOS), verifies every installed file byte-for-byte, and isolates bytecode caches for the lifetime of the command.

Every caller shares one physical lock root (`~/.cache/nrfix/resource-locks/`) keyed by the canonical J-Link / nRF serial. A busy board or identity mismatch fails closed before opening the serial port; never run a second transport on a leased DK or adopt an unknown peer. See [peripheral provider ownership](../../docs/research/peripheral/peripheral-provider-ownership.md).

When updating the pinned `nrfix` wheel:

1. Copy the reviewed wheel into `tests/peripherals/wheels/<lowercase-sha256>/`.
2. Update the target wheel path in `pixi.toml` (even for same-version rebuilds).
3. Run the verification sequence:

```sh
python3 -m tools.fixture_runtime
pixi lock
pixi install --locked
pixi run just peripheral::profiles-check
pixi run just peripheral::nrf52840-test
```

## Managed Scenes with the Rust CLI

- **Layer 1 (direct Rust RF)**: `pixi run just rf::rust` (18 offline `FakeBackend` scenes) and `pixi run just rf::rust-apple` (21 live macOS CoreBluetooth + nRF52840 DK-A/DK-B scenes; auto-discovers `dk_a`/`dk_b` from `blengine.local.toml`).
- **Layer 2 (mobile RF)**: `pixi run just rf::{scene,sequence} <rn|flutter|tauri> <ios|android> ...` (invoking `python -m tools.rf {scene,sequence} --fixture-backend native`, see [`docs/testing/mobile-scene-lanes.md`](../../docs/testing/mobile-scene-lanes.md)).
- **Offline evidence verification**: `pixi run just rf::verify <scene_or_session_dir>` (`python -m tools.rf.evidence`).
