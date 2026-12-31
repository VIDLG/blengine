# MCP entry point moved

[English](README.md) · [简体中文](README.zh-CN.md)

The Python prototype is retired. Replace `python -m tools.agent` with **`bleng-desktop mcp`** and update client allowlists to `ble_*`. The same desktop binary defaults to Apple, not a simulator. Start with `ble_info` (no I/O); use `--allow-scan` for passive scanning or `--backend fake` for an explicit offline demo. See the [DSH and Zed quickstart](../../examples/mcp/README.md).

Standard builds have no lab flags. Developer tools live separately in `tools/bleng-dev-mcp`, not in a second server. See [building with `lab` and granting access](../../apps/bleng-cli/README.md#lab-tools-source-build-only). This page preserves historical links only.
