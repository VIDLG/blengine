# `tests/conformance` — Peripheral fixture profiles, not UI scenes

[English](README.md) · [简体中文](README.zh-CN.md)

This directory preserves earlier nRF52840 profiles and build contracts for offline checks and historical evidence. The active Multifunction Fault v2 profiles, image declarations and contracts live under [firmware](../peripherals/nrf52840/firmware/). Configure each board with its matching profile in `blengine.local.toml`.

The peer profile describes the GATT database. [Scene plans](../scenes/README.md) describe actions and assertions in the Central test host. See the [test directory map](../README.md) for ownership.
