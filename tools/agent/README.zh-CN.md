# MCP 入口已迁移

[English](README.md) · [简体中文](README.zh-CN.md)

Python 原型已退役。请把 `python -m tools.agent` 换成 **`bleng-desktop mcp`**，并将客户端工具白名单更新为 `ble_*`。同一个桌面程序默认选择 Apple，不使用模拟器。先用 `ble_info` 做无 I/O 检查；被动扫描加 `--allow-scan`，离线演示显式指定 `--backend fake`。见 [DSH 与 Zed 快速入门](../../examples/mcp/README.zh-CN.md)。

标准构建不含实验室参数。开发工具隔离在 `tools/bleng-dev-mcp`，不是另一个服务端。见[启用 `lab` 构建并授权](../../apps/bleng-cli/README.zh-CN.md#实验室工具仅限显式启用的源码构建)。此页仅保留历史链接。
