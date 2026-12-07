# `tests/conformance` — Peripheral 侧外设 GATT 配置与固件契约

[English](README.md) · [简体中文](README.zh-CN.md)

本目录仅描述**对端测试外设**（独立 nRF52840 Multifunction Fault v2 开发板）应当暴露的蓝牙属性数据库，不涉及任何客户端 UI 操作：

| 位置 | 核心内容 | 读取与校验方 |
|---|---|---|
| `*.json`（目录根部） | 外设 GATT Profile 定义（`profile_id`、广播厂商数据、服务、特征、读写通知属性与初始十六进制值） | `tests/peripherals/nrf52840/**`、`tools/rf/check_profiles.py` |
| [`fixture-contracts/`](fixture-contracts/) | 已编译固件镜像必须能够应答的能力与构建回执契约 | `tests/peripherals/nrf52840/tests/test_fixture_contract.py` |

请勿与 [`../scenes/`](../scenes/README.zh-CN.md) 混淆：`scenes/` 描述客户端 App 点击与状态断言（不写死底层拓扑布局），而本目录描述对端硬件的 GATT 数据库与烧录镜像契约（不提及任何前端控件）。全目录导航见 [`../README.zh-CN.md`](../README.zh-CN.md)。
