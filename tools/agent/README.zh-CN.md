# MCP 入口已迁移

[English](README.md) · [简体中文](README.zh-CN.md)

旧候选报告使用的 Python MCP 原型已退役。请把 `python -m tools.agent` 换成 **`bleng-desktop mcp`**。默认服务不依赖 Python 环境或仓库。只有需要复验证据或启动离线测试，才传入可信的 `--lab-root` 和对应授权选项。

见 [Rust CLI、DSH 配置与迁移说明](../../examples/desktop/README.zh-CN.md#内置-mcp-服务)。此页仅保留历史链接，不再提供第二个服务端。
