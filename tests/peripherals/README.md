# BLEngine test peripherals

[English](README.md) · [简体中文](README.zh-CN.md) · [Fixture ownership](../../docs/research/peripheral/peripheral-provider-ownership.md)

The [nRF52840 Multifunction Fault v2 fixture](nrf52840/README.md) is the active RF peripheral. A Mac coordinates physical DKs with Android and iPhone Centrals running React Native, Flutter or Tauri, and with macOS CoreBluetooth Centrals. The fixture is test-only. BLEngine ships no Peripheral API.

## What lives here

- [The test loader](__init__.py) rejects symlinks and checks [the ZIP](nrftest-fixture.zip) against [its SHA-256 digest](nrftest-fixture.zip.sha256) before exposing `tests.peripherals.nrftest_fixture`. It leaves the `nrftest` checkout off `sys.path`.
- [Profiles](nrf52840/firmware/profiles/) and [contracts](nrf52840/firmware/contracts/) are frozen A/B inputs. Each live session needs fresh proof of the installed image.
- BLEngine's [DirectFixture subclass](nrf52840/direct_fixture.py) handles scene file handoffs. BLEngine coordinates test hosts and verifies [RF evidence](../../tools/rf/evidence.py). [Tests](nrf52840/tests/) run without hardware. [Support files](nrf52840/support/) contain synthetic fixtures and emulators.

`nrftest/host/nrftest_fixture/` is the sole source for the pure-Python direct BTP driver, protocol codecs, native physical lock, A/B declarations and installed-image bindings (AutoPTS and `socat` have been retired). Never open a second transport on a leased DK.

## Updating the test package

Run these commands in `nrftest`. Both require the path to BLEngine's `tests/peripherals/nrftest-fixture.zip` in place of `<zip>`. Export writes the ZIP and digest together. Run only the second command for a read-only check.

```text
pixi run --frozen --no-install just fixture-runtime-export <zip>
pixi run --frozen --no-install just fixture-runtime-check <zip>
```

In BLEngine, run `pixi run just peripheral::profiles-check` to compare the frozen profiles and contracts byte for byte with the package and check slot isolation and GATT semantics. These checks never flash or reset a board.

The [v1 declarations](nrf52840/firmware/images/README.md) and [reports](../../docs/testing/reports/README.md) for retired Android Peripheral, BLESS and QEMU setups are historical only.
