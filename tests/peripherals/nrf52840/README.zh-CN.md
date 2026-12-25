# nRF52840 多功能夹具底座（`tests/peripherals/nrf52840/`）

[English](README.md) · [简体中文](README.zh-CN.md) · [外设总览](../README.zh-CN.md)

本包承载 BLEngine 的第二层 nRF52840 外设底座，完全基于 `nrfix` 规范全双工 COBS + CRC-32 协议（`nrfix inspect` 与 `nrfix gatt`）。旧版 BTP、Zephyr 与 `DirectFixture` 代码已全部退役。

## 冻结的 A/B Multifunction Profile

| 字段 | `dk_a`（A 槽位） | `dk_b`（B 槽位） |
|---|---|---|
| Profile JSON | [`multifunction-rf-v2-a.json`](firmware/profiles/multifunction-rf-v2-a.json) | [`multifunction-rf-v2-b.json`](firmware/profiles/multifunction-rf-v2-b.json) |
| `profile_id` | `nrf52840-multifunction-v2-a` | `nrf52840-multifunction-v2-b` |
| 广播名称 | `RF-Test-A` | `RF-Test-B` |
| 主服务 UUID | `fd600000-0000-4000-8000-000000000000` | `fd700000-0000-4000-8000-000000000000` |

两个槽位提供完全一致的 GATT 角色集合（`read-write`、`updates` 含 `0x2901` 用户描述符、`indications`、`read-only`、`write-only`），真实 ATT 句柄由板端在 `Hello.handles` 中实时广播并由 `nrfix` 按角色名动态解析。

这些 Profile 文件是受审快照。改动其中一份属于受审变更：须在同一改动中更新引用它的静态选择器与覆盖声明，并且不得改写 `docs/testing/reports/` 下的既有证据。实机会话在板端与 Profile 摘要不一致时失败即闭环。

## 核心模块

- [`nrfix_controller.py`](nrfix_controller.py)：共用全双工 `nrfix gatt` NDJSON 控制器（支持 `arm-fault`、`resolve-fault`、`publish`、`end-link`、`renew-lease`、`update-advertising`、`mutate-gatt`、`finish` 与 `require_clean_close`）。
- [`fixture_profile.py`](fixture_profile.py)：优先对接纯 Rust PyO3 `nrfix.load_profile` 的 Profile 加载器。
- [`slot_config.py`](slot_config.py) 与 [`device_config.py`](device_config.py)：从 Git 忽略的 `blengine.local.toml` 解析 `dk_a` / `dk_b` 本地配置（支持 `BLENG_NRF52840_<SLOT>_*` 环境变量覆盖）。
- [`inventory.py`](inventory.py)：经由 `nrfix._native.dk_inventory()` 执行只读 J-Link USB 盘点（`pixi run just peripheral::nrf52840-inventory`）。
- [`native_readiness.py`](native_readiness.py)：双板 `nrfix inspect` 空闲态与句柄就绪检查（`pixi run just peripheral::nrf52840-multi-readiness ...`）。
- [`tests/`](tests/)：零硬件回归单测（`pixi run just peripheral::nrf52840-test`）。
