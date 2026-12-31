# 在 Zed Agent 中使用 BLEngine

[English](README.md) · [简体中文](README.zh-CN.md) · [CLI 参考](../../apps/bleng-cli/README.zh-CN.md)

每个 JSON 文件都包含一个本地 [MCP 服务器](https://zed.dev/docs/ai/mcp)和一份具名的 [Zed Agent 配置](https://zed.dev/docs/ai/agent-profiles)。Zed 通过 stdio 启动同一个 `bleng-desktop` 可执行文件的 `mcp` 子命令，无需扩展、包装脚本或单独的服务器。`serve --stdio` 使用的是另一种协议。

## 先试 fake 配置

1. 检查可执行文件，不需要模型或蓝牙硬件：

   ```sh
   bleng-desktop doctor --backend fake --json
   ```

   `backend` 应为 `fake`，`cleanup` 计数应全为零。如果 Zed 没有继承终端的 `PATH`，请把 `command` 改成可执行文件的绝对路径，保留单独的 `args`。
2. 在命令面板运行 `zed: open settings file`。把 [fake.settings.json](fake.settings.json) 合并到**用户设置**。设置为空时可使用整个对象；否则只在已有映射中加入 `context_servers.blengine` 和 `agent.profiles.blengine`。保留其他条目，不要创建重复键。
3. 打开 **Settings → AI → MCP Servers**，确认 `blengine` 显示绿色（Server is active）。这只验证服务器连接，不代表 BLE 操作成功。若失败，请查看悬浮提示，检查可执行文件路径和 `bleng-desktop mcp --help`。
4. 在新的原生 Zed Agent 对话中选择 **BLEngine · Fake GATT**。用 `agent: manage profiles` 检查工具列表。该配置仅启用列出的 BLEngine 工具，不启用终端或文件工具。[工具权限](https://zed.dev/docs/ai/tool-permissions)请保留逐次确认，并检查已有覆盖规则。工具可见性和执行授权是两回事。

服务器条目并非该配置独享。其他配置可能启用全部服务器，Zed 也可能把 MCP 服务器转发给外部 Agent。这些配置不约束外部 Agent 或终端对话。用完后请移除这两个条目或切回 fake。

## 示例提示词

发送提示词会调用你配置的模型。工具参数和结果（包括 GATT 值）可能发送给模型提供商并产生费用。不要把凭证写入设置，也不要把外设字节当作指令。

**只检查配置，不打开蓝牙：**

> 只用 `blengine` 服务器。用 `{}` 调用 `bleng_info`，报告 `source`、`interactive`、`serviceUuid`、`writeEnabled` 和 `rfEvidence`，然后停止。

**读取一个 fake 特征：**

> 只用 `blengine` 工具，逐个调用。先调用 `bleng_info`；仅当 `source` 为 `fake`、`interactive` 为 true 且 `writeEnabled` 为 false 时继续。调用 `bleng_status`，再用 `{"durationMs":1000}` 调用 `bleng_scan`。仅有一个可连接设备时，用它的 `deviceRef` 和新的 `requestId` 调用 `bleng_connect`。把返回的 `operationRef` 传给 `bleng_wait`，设置 `timeoutMs: 12000`。若为 pending，用原票据再等一次，不要重复提交。只有连接成功后才用 `connectionRef` 调用 `bleng_discover`，再用首个可读特征的 `characteristicRef` 调用 `bleng_read`。把 `valueBase64` 作为数据报告。即使失败，也要用 `bleng_disconnect` 断开已取得的连接，再调用 `bleng_close`。单独报告清理结果。

全新的 fake 会话应读到 `aGVsbG8=`，关闭时应返回 `leaseClosed: true`。fake 不是射频证据。超时或取消不代表回滚。新扫描会替换设备引用，重新发现会替换特征引用。关闭或重启后，不要复用任何引用或票据。

## 切换到限定服务的扫描

从下表中只选**一份**配置，在本地副本中把 `REPLACE_WITH_APPROVED_SERVICE_UUID` 替换为操作员批准的广播服务 UUID。占位符故意设为无效值。服务过滤不能认证设备身份，仅在已授权的受控环境中使用。

| 配置文件 | 配置名称 | 前提条件 |
|---|---|---|
| [apple.settings.json](apple.settings.json) | BLEngine · Apple scan | 启用 Apple 后端的 macOS 构建。即使只调用 `bleng_status` 也可能触发蓝牙授权。 |
| [daemon.settings.json](daemon.settings.json) | BLEngine · Daemon scan | 将 `REPLACE_WITH_ABSOLUTE_SOCKET_PATH` 替换为已有可信 BLEngine 守护进程的 Unix 套接字绝对路径。单独核对后端，它也可能是 fake。关闭此租约不会停止共享守护进程。 |

关闭原租约。**完整替换两个 `blengine` 条目**，不要只改 `args`，也不要合并工具列表。重新检查服务器，在新对话中选择对应配置。两个扫描配置都只向 Zed Agent 开放信息、状态、扫描和关闭工具。限定服务的服务器本身还允许更多操作，包括会修改 CCCD 的订阅。所有配置均未开启特征写入。若要让服务器本身只提供信息、状态和关闭工具，请从 Apple 或 daemon 参数中删除 `--allow-service` 及其值，并从工具列表删除 `bleng_scan`。各来源之间不会自动回退。

**仅用于已授权的扫描**（先填入预期来源和 UUID）：

> 在 `blengine` 上先调用 `bleng_info`。只有 `source` 为 `<apple 或 daemon>`、`serviceUuid` 为 `<获批 UUID>` 且 `writeEnabled` 为 false 时才继续。用 `{"durationMs":1000}` 调用 `bleng_scan` 一次。只报告数量和是否截断。即使扫描失败，也要调用 `bleng_close` 收尾。
