# nRF52840 Multifunction Fixture Harness (`tests/peripherals/nrf52840/`)

[English](README.md) · [简体中文](README.zh-CN.md) · [Peripherals overview](../README.md)

This package holds BLEngine's Layer 2 nRF52840 fixture harness built exclusively on `nrfix`'s canonical full-duplex COBS + CRC-32 protocol (`nrfix inspect` and `nrfix gatt`). Legacy BTP, Zephyr, and `DirectFixture` code are retired.

## Frozen A/B Multifunction Profiles

| Field | `dk_a` (Slot A) | `dk_b` (Slot B) |
|---|---|---|
| Profile JSON | [`multifunction-rf-v2-a.json`](firmware/profiles/multifunction-rf-v2-a.json) | [`multifunction-rf-v2-b.json`](firmware/profiles/multifunction-rf-v2-b.json) |
| `profile_id` | `nrf52840-multifunction-v2-a` | `nrf52840-multifunction-v2-b` |
| Advertised name | `RF-Test-A` | `RF-Test-B` |
| Primary service UUID | `fd600000-0000-4000-8000-000000000000` | `fd700000-0000-4000-8000-000000000000` |

Both slots expose identical GATT characteristic roles (`read-write`, `updates` + User Description `0x2901`, `indications`, `read-only`, `write-only`) whose live ATT handles are advertised dynamically by the board in `Hello.handles`.

These profile files are reviewed snapshots. Changing one is a reviewed change: update the static selectors and coverage that name it in the same change, and never rewrite past evidence under `docs/testing/reports/`. Live sessions fail closed when the installed board does not match the profile digest.

## Modules

- [`nrfix_controller.py`](nrfix_controller.py): Shared full-duplex NDJSON controller over `nrfix gatt` (`arm-fault`, `resolve-fault`, `publish`, `end-link`, `renew-lease`, `update-advertising`, `mutate-gatt`, `finish`, and `require_clean_close`).
- [`fixture_profile.py`](fixture_profile.py): Canonical profile metadata loader preferring pure-Rust PyO3 `nrfix.load_profile`.
- [`slot_config.py`](slot_config.py) & [`device_config.py`](device_config.py): Pure local config resolver for `dk_a` / `dk_b` from git-ignored `blengine.local.toml` (with `BLENG_NRF52840_<SLOT>_*` env overrides).
- [`inventory.py`](inventory.py): Read-only J-Link USB inventory via `nrfix._native.dk_inventory()` (`pixi run just peripheral::nrf52840-inventory`).
- [`native_readiness.py`](native_readiness.py): Dual-board `nrfix inspect` idle & handle check (`pixi run just peripheral::nrf52840-multi-readiness ...`).
- [`tests/`](tests/): Hardware-free unit tests (`pixi run just peripheral::nrf52840-test`).
