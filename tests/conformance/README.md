# `tests/conformance` — Peripheral fixture profiles, not UI scenes

[English](README.md) · [简体中文](README.zh-CN.md)

This directory describes the **peer** (the standalone nRF52840 Multifunction Fault v2 fixture):
which services and characteristics it exposes, their properties, and their initial values. It says
nothing about what the App or a window does.

| Directory | Owns | Read by |
|---|---|---|
| `*.json` (root) | GATT fixture profiles (`profile_id`, services, characteristics, `initial_value_hex`) | `tests/peripherals/nrf52840/**`, `tools/rf/check_profiles.py`, `blehub.local.example.toml` |
| [`fixture-contracts/`](fixture-contracts/) | What a built firmware image must be able to answer (build receipts) | `tests/peripherals/nrf52840/tests/test_fixture_contract.py` |

**Not to be confused with [`../scenes/`](../scenes/README.md).** That store holds lane-neutral
*Central-side* plans — `wait`/`tap`/`type`/`read`/`sleep`/`handoff` steps over `data-testid`
controls — executed by the Tauri scene executor and desktop Playwright runner. A scene plan never
mentions a service UUID; a fixture profile never mentions a UI control.

Keeping them apart is what makes the two questions separable:

- *"Does the App do the right thing?"* → `tests/scenes/`.
- *"Does the peer expose the right GATT database, and did this firmware build actually get
  flashed?"* → here.

Merging them would put the peer's GATT database and the App's click path in one directory, so they
stay separate.

The profiles sit at the root of this directory rather than one level down: the directory *is* the
peer-side data store, and `fixture-contracts/` for build receipts is its only child. (Before
2026-11-29 they lived under a `scenarios/` child; historical reports keep the old spelling.)

The map of all four `tests/` roots is [`../README.md`](../README.md).
