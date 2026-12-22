# 桌面链路示例：`bleng-desktop` CLI / 本地守护进程与浏览器面板

[English](README.md) · [简体中文](README.zh-CN.md)

本目录承载以 macOS 为优先目标的 BLEngine 桌面命令行与本地守护进程示例（`examples/desktop/cli`，二进制名 `bleng-desktop`）。该示例与 Tauri 工作台共享相同的纯 Rust 内核与 [`frontends/dashboard`](../../frontends/dashboard/README.zh-CN.md) 前端界面，仅作开发工具与示例参考，本身不对外签名发布。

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
| `crates/bleng-server` | L3 服务端库 | 多客户端租约、断线宽限期重连、每客户端有界发送队列与四种传输承载 |
| `examples/desktop/cli`（本目录） | 可运行示例 | 单次命令前端、常驻守护进程 `serve` 以及 macOS `launchd` 登录自启配置生成（`agent install/status/uninstall`） |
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

连接守护进程后，可用 `bleng-desktop discover --name-prefix RF-Test` 查找测试设备。
`--name RF-Test-` 可匹配两台设备，指定 `RF-Test-A` 或 `RF-Test-B` 可选定其中一台。
`bleng-desktop read --name RF-Test- fff30000` 读取只读特征，预期值为 `READ_1`（`52 45 41 44 5f 31`）。

## 三种传输承载与安全边界

| 传输承载 | 启用参数 | 帧封装格式 | 访问控制边界（全部 Fail-Closed） |
|---|---|---|---|
| **Unix Domain Socket** | `--socket <path>`（默认开启） | `u32` 大端长度前缀 + JSON | Socket 文件权限强制设为 `0600`（仅当前操作系统用户可读写连接，无需网络栈） |
| **标准输入/输出（stdio）** | `--stdio` | `u32` 大端长度前缀 + JSON | 父子进程管道独占；所有日志严格只走 `stderr`，保证 `stdout` 纯净帧流不被污染 |
| **回环 HTTP + WebSocket** | `--http 127.0.0.1:<port>` | 每条 WS 消息一个 JSON 对象 | 1. 拒绝绑定非回环网卡且无 CORS 头；2. 强制校验 `Host` 防 DNS 重绑定；3. 校验 WS `Origin` 必须来自守护进程自身页面；4. 随机令牌仅通过 URL `#token=...` 片段交付前端并经 `Sec-WebSocket-Protocol: bleng-token.<token>` 校验（令牌文件权限 `0600`） |

默认 Cargo 构建链接模拟后端，而 `serve` 默认选择 `apple`，因此请显式传入 `--backend fake`。
在 macOS 上使用 CoreBluetooth 时，请先运行下方的 `desktop::apple-build`，再使用该构建产出的二进制文件。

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
