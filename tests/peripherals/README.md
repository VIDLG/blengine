# BLEngine test peripherals

[English](README.md) · [简体中文](README.zh-CN.md)

This directory contains project-managed BLE Peripheral fixtures used to validate BLEngine Central
backends. They are test infrastructure, not a BLEngine Peripheral product API.

The active nRF provider consumes the caller-selected declarations, profiles and expected contracts
under [`nrf52840/firmware/`](nrf52840/firmware/), followed by live installed-image proof. Shared
conformance profiles retain their own evidence scope; they are not interchangeable live defaults.

- [`nrf52840/`](nrf52840/) is the active standalone hardware reference provider. Its host provider,
  BTP/AutoPTS adapter, profile provisioning, firmware identity, and recovery logic belong here.
  AutoPTS is nRF-provider-only and is not a public BLEngine or shared Peripheral dependency.

The retired Android peripheral fixture, Linux/BlueZ BLESS provider, and QEMU VM archive have been
removed; historical reports under `docs/testing/reports/` preserve their prior evidence.

The active RF priority is standalone nRF52840 Peripheral + isolated provider-owned BTP control,
with real Android/iPhone React Native, Flutter, and Tauri Centrals controlled by the Mac, plus
macOS CoreBluetooth desktop lanes.

Within `nrf52840/`, ordinary modules are live fixture infrastructure, `tests/test_*.py` files are
hardware-free regressions, and `support/` contains only synthetic emulators and samples.
`DirectFixture` owns the shared connection/resource lifecycle.
