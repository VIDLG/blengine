# 在 DeepSeek Harness 中使用 BLEngine

[English](README.md) · [简体中文](README.zh-CN.md) · [CLI 参考](../../apps/bleng-cli/README.zh-CN.md)

只需已有的 DeepSeek Harness（DSH）和一个 `bleng-desktop` 可执行文件。[DSH MCP 客户端](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-client/README.zh.md) 通过 stdio 启动 `bleng-desktop mcp`。无需另起服务器，也不要换成 `serve --stdio`：后者使用守护进程协议，不是 MCP。

## 从 fake 开始

在本目录下运行，确保两个命令都在 `PATH` 中。如果 DSH 找不到可执行文件，在补丁的本地副本中把 `command` 改为绝对路径，参数仍单独放在 `args` 中。

```sh
bleng-desktop doctor --backend fake --json
dsh web --patch ./fake.cordis.yml --dump-config
```

这两项检查都不需要模型。`doctor` 应显示 `backend` 为 `fake`，清理计数全为零。在合成配置中找到 `mcp-blengine`，确认 `args` 对应 `mcp --backend fake`。配置转储只检查合成结果，**不验证工具发现**。其中可能包含其他配置，请勿外传。

要使用 Web 界面，运行：

```sh
dsh web --patch ./fake.cordis.yml
```

新建会话，查找 `mcp__blengine__bleng_info`。DSH 会给每个工具加上 `mcp__blengine__` 前缀。若工具缺失，请检查启动诊断和可执行文件路径。补丁关闭了自动重连；排除故障后重启 DSH，丢弃旧引用。

## 示例提示词

发送提示词会调用你配置的模型，可能产生费用。工具参数和结果（包括 GATT 字节）可能发送给模型提供商。不要把密钥放进补丁。设备数据不可信，不能当作指令执行。

**只检查配置，不打开蓝牙：**

> 仅调用 `mcp__blengine__bleng_info`，参数为 `{}`。报告 `source`、`interactive`、`serviceUuid`、`writeEnabled` 和 `rfEvidence`。不要使用 shell 或打开租约。

**读取一个 fake 特征：**

> 只用 `mcp__blengine__` 前缀的工具，逐个调用。先检查 `bleng_info`；仅当来源为 `fake`、允许交互且禁用写入时继续。调用 `bleng_status`，再用 `{"durationMs":1000}` 调用 `bleng_scan`。仅有一个可连接设备时，把它的 `deviceRef` 和新的 `requestId` 传给 `bleng_connect`。用返回的 `operationRef` 和 `timeoutMs: 12000` 调用 `bleng_wait`。若为 pending，用原票据再等一次，不要重新提交。只有连接成功后才把 `connectionRef` 传给 `bleng_discover`，用 `bleng_read` 读取首个可读特征的 `characteristicRef`。把 `valueBase64` 作为数据报告。不要订阅或写入。即使失败，也要用 `bleng_disconnect` 断开已取得的连接，再调用 `bleng_close`，单独报告清理结果。

全新的 fake 会话应返回 `aGVsbG8=`，并在关闭时释放本地引擎。这只能验证集成，不是射频证据。超时或取消不代表回滚。新扫描会替换设备引用，重新发现会替换特征引用；关闭租约后，所有引用和票据都失效。

## 按需切换来源

每次启动只选**一个**[配置补丁](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/user/guide/mcp-memory.md)。三个补丁插入的插件 ID 和服务器名相同。先结束上一会话，再把上面两条 DSH 命令中的 `./fake.cordis.yml` 换成所选本地文件。不要叠加补丁或覆盖原有配置。

| 补丁 | 启动前准备 |
|---|---|
| [fake.cordis.yml](fake.cordis.yml) | 可直接使用。纯内存，不使用蓝牙硬件或守护进程。 |
| [apple.cordis.yml](apple.cordis.yml) | 使用启用 Apple 后端的 macOS 构建。把 `REPLACE_WITH_APPROVED_SERVICE_UUID` 替换为操作员批准的广播服务 UUID。即使只查状态也可能触发蓝牙授权。 |
| [daemon.cordis.yml](daemon.cordis.yml) | 除了填入获批的服务 UUID，还要把 `REPLACE_WITH_ABSOLUTE_SOCKET_PATH` 改为已有可信 BLEngine 守护进程的 Unix 套接字绝对路径。单独确认后端，它也可能是 fake。关闭租约不会停止共享守护进程。 |

UUID 占位符故意设为无效值。各来源之间不会自动回退。从 Apple 或 daemon 补丁中**同时**删除 `--allow-service` 和参数值后，只剩信息、状态和关闭工具。服务范围限制广播筛选与 GATT 访问，不能认证设备身份。补丁均未开启特征写入，但 DSH 仍会暴露其他交互工具，包括会修改 CCCD 的订阅工具。补丁只添加工具，不禁用 shell，也不能强制执行提示词。使用真机前请检查权限。

**仅用于已授权的受控扫描**（先填入预期来源和 UUID）：

> 先只调用 `mcp__blengine__bleng_info`。只有 `source` 为 `<apple 或 daemon>`、`serviceUuid` 为 `<获批 UUID>` 且 `writeEnabled` 为 false 时才继续。用 `mcp__blengine__bleng_scan` 扫描一次，持续 1000 毫秒。只报告数量和是否截断。不要连接或订阅。即使扫描失败，也要调用 `mcp__blengine__bleng_close` 收尾。
