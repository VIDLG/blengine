# MCP 入口已迁移

[English](README.md) · [简体中文](README.zh-CN.md)

旧候选报告使用的 Python MCP 原型已退役。请把 `python -m tools.agent` 换成 **`bleng-desktop mcp`**。默认服务不依赖 Python 环境或仓库。标准构建不含实验室参数。复验证据或启动离线测试时，先用 `pixi run cargo build --locked -p bleng-desktop-cli --features lab` 构建，再用该二进制启动 `mcp --lab-root DIR`，仅对可信仓库显式授权 `--evidence ALIAS=DIR` 或 `--offline-tests`。

见 [Rust CLI、DSH 配置与迁移说明](../../apps/bleng-cli/README.zh-CN.md#内置-mcp-服务)。此页仅保留历史链接，不再提供第二个服务端。
