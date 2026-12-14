# `tests/conformance` — Peripheral 侧外设 GATT 配置与固件契约

[English](README.md) · [简体中文](README.zh-CN.md)

此目录保留早期 nRF52840 外设配置与构建契约，用于离线检查及历史取证。当前 Multifunction Fault v2 的 profile、固件镜像声明和契约位于 [firmware](../peripherals/nrf52840/firmware/)。在 `blengine.local.toml` 中为每块开发板指定对应的 profile。

外设 profile 描述 GATT 数据库。[场景计划](../scenes/README.zh-CN.md) 描述 Central 测试宿主的操作与断言。职责划分见[测试目录导航](../README.zh-CN.md)。
