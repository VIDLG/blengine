# `bleng-desktop`：命令行、本地守护进程与 MCP 服务

[English](README.md) · [简体中文](README.zh-CN.md)

`apps/bleng-cli` 是 BLEngine 桌面应用。Cargo 包 `bleng-desktop-cli` 只构建一个可执行文件 `bleng-desktop`。可直接执行单次命令，用 `serve` 启动共享守护进程，或让 MCP 客户端启动 `mcp`。无需另行下载守护进程或 MCP 服务。

## 下载与运行

在 macOS arm64（Apple Silicon）上，选择列出 `bleng-desktop-<v>-macos-arm64.tar.gz` 的 [GitHub Release](https://github.com/VIDLG/blengine/releases)。它是**第六个正式归档**，与五个 SDK 归档、`release.json` 和 `SHA256SUMS` 一同发布，不是临时 Actions 产物，也不是 SDK。**未做分发签名或公证**，请遵守主机安全策略或在本地构建。

从同一次发布下载 CLI 归档和 `SHA256SUMS` 到空目录。将 `<v>` 替换为去掉标签前缀 `v` 的版本号。只校验 CLI 对应的条目，通过后再解压：

```sh
archive='bleng-desktop-<v>-macos-arm64.tar.gz'
awk -v file="$archive" '$2 == file {print $1 "  " file}' SHA256SUMS | shasum -a 256 -c - &&
  tar -xzf "$archive" &&
  cd "${archive%.tar.gz}" &&
  ./bleng-desktop doctor --backend fake --json
```

预期先看到 `OK`，随后 JSON 中 `backend` 为 `fake`，`cleanup` 各项均为零。此操作不使用真实蓝牙。解压目录还含 `README.md`、`LICENSE` 和 `manifest.json`。用 `./bleng-desktop --help` 查看帮助；下文命令可使用可执行文件的绝对路径，或将所在目录加入 `PATH`。

| 目标 | 命令 |
|---|---|
| 不启动守护进程，离线扫描 | `bleng-desktop scan --backend fake --timeout 5 --json` |
| 打开内嵌工作台 | `bleng-desktop serve --backend fake --http 127.0.0.1:7654`，打开打印的 URL，勿泄露令牌。按 Ctrl-C 停止。 |
| 在另一终端查询该守护进程 | `bleng-desktop status --json` 使用默认 Socket，也可用 [Rust 客户端](../../examples/rust-client/README.zh-CN.md)。 |
| 接入 [DeepSeek Harness](../../examples/deepseek-harness/README.zh-CN.md) 或 [Zed](../../examples/zed/README.zh-CN.md) | 由客户端启动 `bleng-desktop mcp --backend fake`。`serve --stdio` 是守护进程帧协议，不是 MCP。 |
| 使用 CoreBluetooth | `bleng-desktop doctor --backend apple --json` 需要 macOS 蓝牙权限。模拟结果不能作为 RF 证据。 |

## 模块职责分工与多承载拓扑

```mermaid
flowchart LR
    subgraph Frontends["桌面端多形态入口"]
        CLI1["守护进程 CLI 客户端"]
        CLI2["单次直连 CLI 命令"]
        ED["编辑器插件"]
        WEB["本地浏览器面板"]
        TW["Tauri 桌面窗口"]
    end

    subgraph Daemon["bleng-desktop serve 守护进程"]
        SRV["crates/bleng-server"]
    end

    subgraph Core["统一引擎与蓝牙后端"]
        ENG["crates/bleng"]
        BACK["backends/apple | in-memory"]
    end

    CLI1 -->|"UDS 0600 (bleng-wire)"| SRV
    ED -->|"stdio 管道 (bleng-wire)"| SRV
    WEB -->|"127.0.0.1 WS + Token"| SRV
    SRV --> ENG
    CLI2 -->|"进程内直调"| ENG
    TW -->|"tauri-plugin-bleng"| ENG
    ENG --> BACK
```

| 路径 | 所属层级 | 核心职责 |
|---|---|---|
| `crates/bleng-core`、`crates/bleng` | L0 / L2 核心库 | 规范 BLE 契约、统一 Tokio 引擎、预约与有界流、可选 `provider` 后端装配 |
| `crates/bleng-wire` | L3 线协议 | `ClientRequest` / `ServerFrame` JSON 协议与 `@blengine/bleng-wire` 类型定义 |
| `crates/bleng-server` | L3 服务端库 | 多客户端租约、断线宽限期重连、每客户端有界发送队列与三种传输承载 |
| [`crates/bleng-client`](../../crates/bleng-client/src/lib.rs) | L3 客户端库 | `Channel` 负责 Unix Socket 或私有传输及 `hello` 握手；`Session` 封装状态查询、发现与 GATT 等单次操作流程 |
| [`crates/bleng-mcp`](../../crates/bleng-mcp/src/lib.rs) | L3 MCP 适配器 | `rmcp` stdio 工具、租约范围内的引用、服务与写入授权、操作票据 |
| `apps/bleng-cli`（本目录） | 桌面应用 | 参数解析、输出、后端选择、`serve`、`mcp`、`agent` 登录自启配置与 Dashboard 嵌入 |
| `frontends/dashboard` | 共享前端 | 由 `build.rs` 在编译期静态嵌入二进制的 React + Astryx 工作台页面（运行时无需 Node） |

守护进程、CLI 和 Dashboard 需一起升级到内部线协议 v12，不要降级到会忽略定向取消 ID 的 v10。
每个待处理连接可指定唯一的 `requestId`（1–64 个 UTF-8 字节），定向取消未命中时不会取消其他请求。
通知按 `connection`、`session`、`characteristic` 和 `subscription` 四项身份匹配。这不改变公共 BLE ABI。

## CLI 子命令速查表

| 运行模式 | 子命令 | 说明与示例 |
|---|---|---|
| **进程内单次直连**（无需启动守护进程） | `doctor`、`scan` | 直接在当前进程装配后端、输出能力快照或执行定时扫描：`bleng-desktop scan --backend apple --timeout 5 --json` |
| **守护进程常驻服务** | `serve` | 启动一个 `Bleng` 引擎。Unix Socket（`--socket`）与回环 WebSocket（`--http 127.0.0.1:7654`）可同时启用，标准管道（`--stdio`）单独服务一个客户端。`--verbose` 在 `stderr` 输出脱敏生命周期事件 |
| **守护进程单次客户端**（每次调用建立独立租约） | `status`、`adapter`、`discover`、`gatt`、`read`、`write`、`subscribe`、`phy`、`devices` | 通过 `--socket`（或 `BLENG_DESKTOP_SOCKET`）连接已运行的 `serve`，建链时可用 `--name <子串>` 自动扫描，或用 `--peripheral <id>` 指定同一守护进程上 `bleng-desktop discover --json` 返回的外设 ID；`phy [--request 1m\|2m\|coded-s2\|coded-s8]` 用于查询或协商连接 PHY |
| **macOS 登录自启管理** | `agent install \| status \| uninstall` | 生成或移除 `~/Library/LaunchAgents/dev.blengine.desktop.plist` 并打印 `launchctl` 命令（**绝不静默自动加载**，确保蓝牙 TCC 授权归属透明可控） |

先用 `bleng-desktop discover --timeout 5 --json` 扫描，将所选外设在当前守护进程中的 ID 赋给 `PEER`。用 `bleng-desktop gatt --peripheral "$PEER"` 查看 GATT 树。按发现结果选择 UUID，使用夹具时以本次冻结的会话配置为准。以下命令各自建立并关闭连接，只有获得相应授权后才可订阅、写入或修改链路参数。

```sh
bleng-desktop read --peripheral "$PEER" "$READ_UUID"
bleng-desktop subscribe --peripheral "$PEER" "$NOTIFY_UUID" --count 3 --timeout 10
bleng-desktop write --peripheral "$PEER" "$WRITE_UUID" --hex "$PAYLOAD_HEX"
bleng-desktop phy --peripheral "$PEER" --request 2m
```

## 内置 MCP 服务

`bleng-desktop mcp` 使用官方 Rust SDK 通过 stdio 提供 Model Context Protocol。它与 `serve --stdio`（带长度前缀的 daemon 帧）、`agent`（macOS launchd 管理）、`nrfix gatt`（夹具 NDJSON）是不同入口。客户端启动同一可执行文件作为子进程，stdout 只传协议消息，发现工具不创建 BLE owner 或占用夹具。

```sh
# 维护者在现有 Dashboard 依赖准备好后执行：
pixi run just test::agent
pixi run just desktop::cli-release
```

第二条命令把 Dashboard 和 MCP 内嵌进同一个优化二进制。默认 Pixi 输出是 `.work/cargo-target/release/bleng-desktop`，macOS 构建包含 Apple 后端。此处只生成本机候选。在 macOS arm64 上另用 `pixi run just package::desktop-cli` 打包，供[发布导出](../../docs/research/integrations/packaging.md)使用。默认 MCP 不需要源码仓库、Python、Pixi、Node、daemon、账号或模型密钥。

[DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-client/README.md) 插件条目如下。若 CLI 不在 PATH 中，`command` 使用可执行文件的绝对路径。

```yaml
- id: mcp-blengine
  name: '@deepseek-ai/dsh-mcp-client'
  config:
    serverName: blengine
    transport: stdio
    command: bleng-desktop
    args: ['mcp']
    toolCallTimeoutMs: 60000
    reconnect:
      enabled: false
```

使用 DSH profile overlay 时将条目放在 `insert` 下。从 `mcp__blengine__bleng_info` 开始。Zed 等 stdio 客户端使用相同的可执行文件和参数。工具参数和结果（包括 GATT 字节）可能进入模型服务商上下文并产生费用。外设字节是不可信数据，不是指令。凭证交由客户端管理，无需开放任意 shell。


### BLE 会话

一个 stdio 进程只使用一个来源，不自动回退。`bleng_info` 不打开蓝牙即可查看启动授权。`bleng_status` 返回适配器状态及本租约的 `connectionRefs`、`subscriptionRefs`，不声称全局资源归零。daemon 也能用 fake 后端，平台名不是射频证据。

1. `bleng_scan {"durationMs":1000}` 最多返回 32 个不同设备的不透明 `deviceRef`、信号强度、广播服务 UUID 和可连接性，不返回名称、地址或广播载荷。下次扫描启动后替换这些引用。
2. `bleng_connect {"deviceRef":"…","requestId":"link-1"}` 返回 `operationRef`。调用 `bleng_wait {"operationRef":"…","timeoutMs":12000}`，若 `state` 为 `pending` 则继续等待。`bleng_cancel` 仅针对该次连接，返回 `requested` 后仍需查询原操作终态。
3. 用 `connectionRef` 调用 `bleng_discover`，用 `characteristicRef` 调用 `bleng_read` 或 `bleng_subscribe`。用 `subscriptionRef` 调用 `bleng_receive`（`quiet` 不表示结束），最后 `bleng_unsubscribe`。订阅会改变 CCCD。字节字段为 `valueBase64`。重新发现成功或数据库失效会撤销旧特征引用。通知溢出时关闭租约，不静默丢包。
4. 另行授权后，`bleng_write` 接收 `characteristicRef`、`requestId` 和 `valueBase64`（解码后最多 512 字节），等到 `written`。只支持应答写，不支持取消写入。连接或写入的票据丢失时，使用原请求 ID 和完全相同的参数找回。等待超时、调用中断、取消都不保证回滚，不要换 ID 重试结果不明的写入。
5. `bleng_disconnect` 接收 `connectionRef`。`bleng_close` 释放租约并清空票据，之后可通过状态或扫描重新打开。EOF 也会回收租约，不关闭共享 daemon。

每次只执行一个前台交换，等待和取消独立。每份租约最多 8 条连接、单次发现 128 个特征、16 个订阅、每个订阅缓存 32 条通知、64 张不淘汰的连接或写入票据；再开一批前先关闭。每个工具都有输入输出 schema 和注解。工具执行失败设置 `isError` 并返回 `error.{domain,code,message,retryable,outcomeUnknown}`。工具不裁决 RF 验收。

| 操作员指定的启动选项 | 客户端能做什么 |
|---|---|
| 无或 `--backend fake` | 内存 BLE 会话。默认不使用真实蓝牙，不开放特征写或实验室工具。 |
| `--backend apple` 或 `--daemon-socket PATH`（Unix） | 二选一。未指定服务时仅开放信息、状态与关闭。Apple 查询状态可能需要蓝牙授权。 |
| `--allow-service UUID` | 仅允许连接广播该服务的设备，且只操作该服务内的特征。服务过滤**不能认证设备身份**，请在受控环境使用。 |
| `--allow-write` | 另行授权应答特征写入，本地 fake 以外必须指定服务范围。 |

### 实验室工具：仅限显式启用的源码构建

标准构建（包括正式发布归档）**不含任何实验室参数**。先在仓库根目录启用 `lab` 构建，再让 MCP 客户端指向该构建，并按需传入启动参数。仅编译此特性不会授予实验室工具权限。例如，只开放实验室目录：

```sh
pixi run cargo build --locked -p bleng-desktop-cli --features lab
.work/cargo-target/debug/bleng-desktop mcp --backend fake --lab-catalog
```

| 实验室构建的启动参数 | 额外开放的工具 |
|---|---|
| `--lab-catalog` 或 `--lab-root DIR` | 可选的实验室自动化：`lab_list_scenes`、`lab_list_profiles` 仅读取内嵌测试场景和角色，不代表现场盘点。 |
| `--lab-root DIR --evidence ALIAS=DIR` | 重复 `--evidence` 授权多个封存目录。`lab_list_runs`、`lab_verify_evidence`、`lab_compare_runs` 只接受别名，不接受模型指定的文件路径。每次用新的验证器进程复核（20 秒预算）；只对比场景覆盖和顺序，不评定性能，`hostGate` 保持 `not_assessed`。 |
| `--lab-root DIR --offline-tests` | `lab_run_offline` 只接受 `engine`、`conformance`、`fixture-contracts`。需传 `requestId`，同一 ID 和套件返回保留中的任务。`lab_list_jobs` 列出最近 32 项。用 `jobId` 调用 `lab_job_status` 或 `lab_cancel_job`。同一时间只运行一项，时限 180 秒。MCP 等待超时不代表任务已回滚。 |

`--lab-root` 必须是经操作员信任、已装好锁定 Pixi 环境的 BLEngine 开发仓库。上述可选能力执行仓库已有命令，不启动 Python MCP；证据验证还需已审核的 wheel。MCP 不提供刷板、配对或发起受管 RF 测试的工具。[受管移动测试](../../docs/testing/mobile-scene-lanes.zh-CN.md)由操作员执行。刻意更新目录时运行 `pixi run python -m tools.rf.desktop_catalog --write`，评审生成的 JSON 差异并重跑 `test::agent`。

## 供工具使用的 JSON 诊断

其他脚本可为 `doctor` 或 `status` 加上 `--json`，无需解析人类可读文本。成功时 stdout 仅输出一行 JSON 对象；失败时退出码非零，错误写入 stderr，stdout 不输出部分结果。不加 `--json` 时两条命令保持原有文本输出。

`bleng-desktop doctor --backend fake --json` 在本地打开引擎，关闭前读取适配器快照，只有 `shutdown_checked()` 成功后才输出报告。`cleanup` 保留后端资源计数的原始键名，所有计数都必须为零：

```json
{"adapter":{"connectionAuthorization":"authorized","scanAuthorization":"authorized","state":"poweredOn"},"backend":"fake","cleanup":{"callbacks":0,"connections":0,"pending_io":0,"peripherals":0},"contractVersion":9,"platform":"test"}
```

`bleng-desktop status --socket /tmp/bleng-desktop.sock --json` 通过已运行的守护进程获取 `hello` 快照，随后用 `quit` 退出租约，不会另开本地引擎。`hello` 只报告 `platform`，不提供后端选择，因此 `backend` 为 `null`。`scanActive` 是布尔值，不是扫描会话 ID。在另一个终端运行 `bleng-desktop serve --backend fake --socket /tmp/bleng-desktop.sock` 且没有活动扫描时，输出为：

```json
{"adapter":{"connectionAuthorization":"authorized","scanAuthorization":"authorized","state":"poweredOn"},"backend":null,"contractVersion":9,"platform":"test","scanActive":false}
```

`contractVersion` 是 BLE 契约版本号（整数），不是守护进程协议版本。`platform`、`adapter.state`、`adapter.scanAuthorization` 和 `adapter.connectionAuthorization` 均使用契约枚举的序列化字符串。两种 JSON 报告均不含令牌、地址、名称、客户端/连接/会话/设备原始 ID 或载荷。

## 三种传输承载与安全边界

| 传输承载 | 启用参数 | 帧封装格式 | 访问控制边界（全部 Fail-Closed） |
|---|---|---|---|
| **Unix Domain Socket** | `--socket <path>`（默认开启） | `u32` 大端长度前缀 + JSON | Socket 文件权限强制设为 `0600`（仅当前操作系统用户可读写连接，无需网络栈） |
| **标准输入/输出（stdio）** | `--stdio` | `u32` 大端长度前缀 + JSON | 父子进程管道独占；所有日志严格只走 `stderr`，保证 `stdout` 纯净帧流不被污染 |
| **回环 HTTP + WebSocket** | `--http 127.0.0.1:<port>` | 每条 WS 消息一个 JSON 对象 | 1. 拒绝绑定非回环网卡且无 CORS 头；2. 强制校验 `Host` 防 DNS 重绑定；3. 校验 WS `Origin` 必须来自守护进程自身页面；4. 随机令牌仅通过 URL `#token=...` 片段交付前端并经 `Sec-WebSocket-Protocol: bleng-token.<token>` 校验（令牌文件权限 `0600`） |

默认 Cargo 构建链接模拟后端，而 `serve` 默认选择 `apple`，因此请显式传入 `--backend fake`。
正式 macOS arm64 归档已包含 Apple 后端。从源码构建 CoreBluetooth 版本时，可使用下方的 `desktop::apple-build`。

```sh
# 从仓库根目录运行。使用浏览器前先构建仪表盘
pnpm --dir frontends/dashboard install --frozen-lockfile && pnpm --dir frontends/dashboard run build

# 以下启动方式任选其一
# 回环 HTTP + WebSocket，同时保留默认 Unix Socket
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --http 127.0.0.1:7654
# 仅浏览器
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake \
    --no-socket --http 127.0.0.1:7654
# 仅 Unix Socket
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --socket /tmp/bleng-desktop.sock
# 仅标准输入输出（编辑器插件）
cargo run -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --stdio
```

## 常用构建与验证命令

```sh
pixi run just desktop::check        # 类型与全目标编译检查
pixi run just desktop::test         # 单元测试 + 真实 Unix Socket / 进程边界与 launchd 校验
pixi run just desktop::lint         # Clippy -D warnings 检查
pixi run just desktop::cli-doctor   # 使用 fake 模拟后端一键体检
pixi run just desktop::apple-build  # 编译链接真实 macOS CoreBluetooth 后端至 .work/cargo-target/apple
pixi run just desktop::desktop-e2e  # 构建二进制并运行 Playwright + 真实 Chrome 浏览器端到端套件
```
