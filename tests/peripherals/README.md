# BLEngine test peripherals

[English](README.md) · [简体中文](README.zh-CN.md) · [Fixture ownership](../../docs/research/peripheral/peripheral-provider-ownership.md)

The [nRF52840 Multifunction Fault v2 fixture](nrf52840/README.md) is the active RF peripheral. A Mac coordinates physical DKs with Android and iPhone Centrals running React Native, Flutter or Tauri, and with macOS CoreBluetooth Centrals. The fixture is test-only. BLEngine ships no Peripheral API.

## What lives here

- BLEngine installs the packaged `nrftest` Python wheel (`nrftest.btp.*`, `nrftest.fixture.*`, `nrftest.resources`, `nrftest.testing`, `nrftest.resource_lease`, `nrftest.profile`) via `pixi.toml` / `pixi.lock`. No external `nrftest` checkout is added to `sys.path`.
- [Profiles](nrf52840/firmware/profiles/) and [contracts](nrf52840/firmware/contracts/) are frozen A/B inputs. Each live session needs fresh proof of the installed image.
- BLEngine's [DirectFixture subclass](nrf52840/direct_fixture.py) handles scene file handoffs. BLEngine coordinates test hosts and verifies [RF evidence](../../tools/rf/evidence.py). [Tests](nrf52840/tests/) run without hardware. Generic BTP/fault emulators and synthetic fixture resources live in `nrftest.testing`; local [support files](nrf52840/support/) keep only BLEngine-specific scene helpers.

`nrftest` (`src/nrftest/`, `firmware/`, `profiles/`) is the sole source for the pure-Python direct BTP driver, protocol codecs, native physical lock, A/B declarations and installed-image bindings (AutoPTS and `socat` have been retired). Never open a second transport on a leased DK.

## Updating the `nrftest` package

In `nrftest`, verify and build the wheel:

```text
pixi run --frozen just verify dist-check
```

Then update the pinned `nrftest` wheel reference in `pixi.toml`, run `pixi install`, and run `pixi run just peripheral::profiles-check` in BLEngine to compare the frozen profiles and contracts byte for byte with the installed package and check slot isolation and GATT semantics. These checks never flash or reset a board.

The [v1 declarations](nrf52840/firmware/images/README.md) and [reports](../../docs/testing/reports/README.md) for retired Android Peripheral, BLESS and QEMU setups are historical only.
