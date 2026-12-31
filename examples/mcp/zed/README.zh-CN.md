# 在 Zed Agent 中使用 BLEngine

[English](README.md) · [简体中文](README.zh-CN.md) · [MCP 快速入门与提示词](../README.zh-CN.md)

每份配置包含一个本地 [MCP 服务器](https://zed.dev/docs/ai/mcp)和一份 [Zed Agent 配置](https://zed.dev/docs/ai/agent-profiles)。**只选一份**：[仅扫描](scan.settings.json)、[Apple GATT](apple.settings.json)、[守护进程 GATT](daemon.settings.json) 或 [fake 离线演示](fake.settings.json)。按[快速入门](../README.zh-CN.md)核对权限并替换占位符。

1. 运行 `zed: open settings file`。将 `context_servers.blengine` 和 `agent.profiles.blengine` 合并到**用户设置**，保留其他条目。若 Zed 找不到 `bleng-desktop`，把 `command` 改为绝对路径，保留独立的 `args`。
2. 查看 **Settings → AI → MCP Servers**。绿色只表示服务器已启动，不代表蓝牙可用。若启动失败，请查看悬浮提示和 `bleng-desktop mcp --help`。
3. 在新的原生 Zed Agent 对话中选择对应配置（例如 **BLEngine · Apple scan only**）。用 `agent: manage profiles` 核对工具白名单。[工具审批](https://zed.dev/docs/ai/tool-permissions)保留逐次确认。先试[通用配置检查](../README.zh-CN.md#两个客户端通用的提示词)。

这些配置只启用列出的 `ble_*` 工具，不启用终端或文件工具。其他配置和外部 Agent 仍可能访问该服务器。切换时先关闭租约，再**完整替换两个条目**，不要合并工具列表。用完后移除这两个条目。
