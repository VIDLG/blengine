# Historical v1 image declarations

[English](README.md) · [简体中文](README.zh-CN.md) · [Fixture guide](../../README.md)

Keep the v1 JSON files here unchanged at their original paths so historical reports remain verifiable. Live sessions reject v1 contracts. There is no v1 fallback.

Live RF runs use the pure-Rust Embassy DK firmware built in `nrfix` (`embedded/nrfix-dk`) together with the frozen [profiles](../profiles/) and pinned build manifests, verified over `nrfix inspect` (COBS + CRC-32) under the physical lease. Neither a declaration nor a build proves installation. Ordinary runs never flash or reset a DK.
