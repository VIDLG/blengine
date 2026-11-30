# `tests/conformance` — Peripheral fixture profiles, not UI scenes

This directory describes the **peer** (the nRF52840 fixture and its Android/QEMU twins): which
services and characteristics it exposes, their properties, and their initial values. It says
nothing about what the App or a window does.

| Directory | Owns | Read by |
|---|---|---|
| `*.json` (root) | GATT fixture profiles (`profile_id`, services, characteristics, `initial_value_hex`) | `tests/peripherals/**`, `just/apple` RF recipes, the Android Peripheral APK's Gradle asset root, `blehub.local.example.toml` |
| [`fixture-contracts/`](fixture-contracts/) | What a built firmware image must be able to answer (build receipts) | `tests/peripherals/nrf52840/test_fixture_contract*.py` |
| [`archive/`](archive/) | Historical profiles kept for old receipts (Android Peripheral, BLESS) | archived harnesses only |

**Not to be confused with [`../scenes/`](../scenes/README.md).** That store holds lane-neutral
*Central-side* plans — `wait`/`tap`/`type`/`read`/`handoff` steps over `data-testid` controls —
executed by the Tauri scene executor, the desktop Playwright runner and the mobile in-process
drivers. A scene plan never mentions a service UUID; a fixture profile never mentions a UI control.

Keeping them apart is what makes the two questions separable:

- *"Does the App do the right thing?"* → `tests/scenes/`.
- *"Does the peer expose the right GATT database, and did this firmware build actually get
  flashed?"* → here.

Merging them would put the peer's GATT database and the App's click path in one directory, and
would break the Android APK's asset root (`tests/conformance`), so they stay separate.

The profiles sit at the root of this directory rather than one level down: the directory *is* the
peer-side data store, and `fixture-contracts/` and `archive/` are the two kinds of file that are not
a profile. (Before 2026-11-29 they lived under a `scenarios/` child; that level only repeated the
concept and made `scenarios` look like `../scenes/`. Historical reports keep the old spelling.)

The map of all six `tests/` roots is [`../README.md`](../README.md).
