# BLEngine with DeepSeek Harness

[English](README.md) · [简体中文](README.zh-CN.md) · [MCP quickstart and prompts](../README.md)

Choose **one** [DSH MCP client](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-client/README.md) patch: [scan only](scan.cordis.yml), [Apple GATT](apple.cordis.yml), [daemon GATT](daemon.cordis.yml) or [offline fake](fake.cordis.yml). Follow the [quickstart](../README.md) for permissions and placeholders. All patches insert the same `mcp-blengine` plugin; don't stack them.

From this directory, check composition **without starting a model or the server**:

```sh
dsh web --patch ./scan.cordis.yml --dump-config
```

If the macOS app is installed in `/Applications` but `dsh` isn't on `PATH`, substitute `"/Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh"` for `dsh`. Look for `mcp-blengine` with `args` matching `mcp --backend apple --allow-scan`. Keep the dump private: it includes other settings. This isn't tool discovery.

To use the Web UI, run `dsh web --patch ./scan.cordis.yml` and start a new session. For another profile, change the patch path in **both** commands. Check for `mcp__blengine__ble_info` before trying the [shared prompts](../README.md#prompts-for-either-client). The patch adds tools; it doesn't disable shell access or other plugins. Review client permissions separately.

Reconnect is disabled. If startup fails, check the executable path and diagnostics, then restart DSH with one corrected patch. Discard old references.
