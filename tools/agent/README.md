# MCP entry point moved

[English](README.md) · [简体中文](README.zh-CN.md)

The Python MCP prototype referenced in earlier candidate reports is retired. Replace `python -m tools.agent` with **`bleng-desktop mcp`**. The default server needs neither a Python environment nor the repository. Standard builds have no lab flags. For workspace verification or tests, build with `pixi run cargo build --locked -p bleng-desktop-cli --features lab`, then launch that binary with `mcp --lab-root DIR` and explicitly grant `--evidence ALIAS=DIR` or `--offline-tests` only for a trusted checkout.

See [the Rust CLI, DSH configuration and migration notes](../../apps/bleng-cli/README.md#built-in-mcp-server). This page preserves historical links, not a second server.
