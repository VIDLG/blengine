# Historical v1 image declarations

[English](README.md) · [简体中文](README.zh-CN.md) · [Fixture guide](../../README.md)

Keep the v1 JSON files here unchanged at their original paths so historical reports remain verifiable. Live sessions reject v1 contracts. There is no v1 fallback.

Maintain the unified 15-capability A/B v2 declarations only in `nrftest/firmware/images/`. BLEngine consumes them through the [pinned `nrftest` wheel](../../../README.md) (`nrftest.resources.image_path`) and keeps frozen [profiles](../profiles/) and [contracts](../contracts/) locally.

Every RF session must verify the installed image over BTP under the physical lease. Neither a declaration nor a build proves installation. Ordinary runs never flash or reset a DK.
