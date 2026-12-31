# 在 DeepSeek Harness 中使用 BLEngine

[English](README.md) · [简体中文](README.zh-CN.md) · [MCP 快速入门与提示词](../README.zh-CN.md)

**只选一份** [DSH MCP 客户端](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-client/README.zh.md)补丁：[仅扫描](scan.cordis.yml)、[Apple GATT](apple.cordis.yml)、[守护进程 GATT](daemon.cordis.yml) 或 [fake 离线演示](fake.cordis.yml)。按[快速入门](../README.zh-CN.md)核对权限并替换占位符。所有补丁都插入同一个 `mcp-blengine` 插件，不能叠加。

在本目录下检查配置合成，**不启动模型或服务器**：

```sh
dsh web --patch ./scan.cordis.yml --dump-config
```

如果 macOS 应用安装在 `/Applications`，但 `dsh` 不在 `PATH` 中，把命令里的 `dsh` 换成 `"/Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh"`。找到 `mcp-blengine`，确认 `args` 对应 `mcp --backend apple --allow-scan`。转储包含其他设置，请勿外传。此检查不验证工具发现。

使用 Web 界面时运行 `dsh web --patch ./scan.cordis.yml`，新建会话。切换配置时要同时修改**两条**命令中的补丁路径。先确认有 `mcp__blengine__ble_info`，再试[通用提示词](../README.zh-CN.md#两个客户端通用的提示词)。补丁只添加工具，不禁用 shell 或其他插件。请另行检查客户端权限。

补丁禁用了自动重连。若启动失败，检查可执行文件路径和诊断信息，修正后用一份补丁重启 DSH，丢弃旧引用。
