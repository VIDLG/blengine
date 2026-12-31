# BLEngine with Zed Agent

[English](README.md) · [简体中文](README.zh-CN.md) · [MCP quickstart and prompts](../README.md)

Each overlay pairs a local [MCP server](https://zed.dev/docs/ai/mcp) with a [Zed Agent profile](https://zed.dev/docs/ai/agent-profiles). Choose **one**: [scan only](scan.settings.json), [Apple GATT](apple.settings.json), [daemon GATT](daemon.settings.json) or [offline fake](fake.settings.json). Follow the [quickstart](../README.md) for permissions and placeholders.

1. Run `zed: open settings file`. Merge `context_servers.blengine` and `agent.profiles.blengine` into **user settings**, preserving other entries. If Zed can't find `bleng-desktop`, set `command` to its absolute path and keep `args` separate.
2. Check **Settings → AI → MCP Servers**. Green means the server is active, not that Bluetooth works. If startup fails, check the tooltip and `bleng-desktop mcp --help`.
3. In a new native Zed Agent thread, select the matching profile (for example **BLEngine · Apple scan only**). Check the allowlist with `agent: manage profiles`. Keep [tool approvals](https://zed.dev/docs/ai/tool-permissions) on confirmation. Start with the [shared configuration check](../README.md#prompts-for-either-client).

These profiles enable only the listed `ble_*` tools, no terminal or file tools. Other profiles and external agents may still access the server. To switch, close the lease and **replace both entries** rather than merging tool lists. Remove both when finished.
