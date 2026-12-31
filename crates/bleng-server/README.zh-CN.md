# `bleng-server` — L3 本地多客户端守护进程服务层

[English](README.md) · [简体中文](README.zh-CN.md)

`bleng-server` 封装了一个**本地蓝牙守护进程**所需的全部会话与传输能力：单一 `Bleng` 引擎实例、统一的 [`bleng-wire`](../bleng-wire/README.zh-CN.md) 协议分发，以及面向多个本地并发客户端的租约与队列治理。本 crate 是纯库，不产出二进制，也不内嵌前端资源。[`apps/bleng-cli`](../../apps/bleng-cli/README.zh-CN.md)（包名 `bleng-desktop-cli`）构建唯一的 `bleng-desktop`，由其 `serve` 子命令注入 Dashboard 并运行本服务。`serve --stdio` 传输带长度前缀的 `bleng-wire` 帧，**不是 MCP**。

客户端库 [`bleng-client`](../bleng-client/src/lib.rs) 的 `Channel` 负责 Unix Socket 或私有传输及 `hello` 握手，`Session` 封装单次与持久会话、通知队列和 GATT 失效。[`bleng-mcp`](../bleng-mcp/src/lib.rs) 通过该客户端为 `bleng-desktop mcp` 提供 `rmcp` 工具，限制引用的租约范围，并落实服务范围与写入授权。关闭客户端租约不会关闭共享守护进程。

## 支持的三种本地传输承载（Carriers）

前端选择承载方式并提供 `OwnerSource`，守护进程据此打开一个 `Bleng` 引擎。Unix Socket 和 stdio 经由 `Daemon::serve_stream`，测试也通过此方法接入 `tokio::io::duplex` 双工管道。WebSocket 经由 `Daemon::handle_ws`，两条路径最终都调用 `Daemon::run_session`。

```mermaid
flowchart LR
    subgraph Clients["多路本地客户端"]
        C1["单次 CLI (UDS 0600)"]
        C2["编辑器扩展 (stdio)"]
        C3["浏览器面板 (WS + Token)"]
        C4["集成测试 (双工管道)"]
    end

    subgraph Daemon["bleng-server 守护进程服务"]
        Stream["Daemon::run_session 协议分发"]
        Leases["租约与断线宽限表"]
        Queues["每客户端有界输出队列"]
    end

    C1 -->|"bleng-wire"| Stream
    C2 -->|"bleng-wire"| Stream
    C3 -->|"bleng-wire"| Stream
    C4 -->|"bleng-wire"| Stream

    Stream --> Leases
    Leases -->|"唯一 BLE Owner"| Engine["L2: bleng"]
    Engine -->|"广播/状态扇出"| Queues
    Queues --> Stream
```

| 传输承载 | 入口函数 | 典型消费方 |
|---|---|---|
| Unix Domain Socket | `serve::serve` / `serve_config` | `bleng-desktop serve` 守护进程与单次 CLI 子命令（`0600` 文件权限隔离） |
| 标准输入/输出（stdio） | `serve::serve_stdio` | 通过管道收发 `bleng-wire` 帧的宿主进程 |
| 本地回环 HTTP + WebSocket | `serve::serve_config_with_dashboard` | 浏览器工作台面板（强制校验回环 `Host`、同源 `Origin` 与 `Sec-WebSocket-Protocol: bleng-token.<token>`） |


## 核心职责

- **多客户端租约与宽限期重连（Leases & Grace Reattach）**：每个客户端通过 `hello` 建立（或凭原 `client_id` 在默认 15 秒宽限期内重连恢复）租约；同一时刻由一个租约持有主动扫描控制权，其余租约可共享观察广播；租约过期后自动有序清理其持有的通知订阅与蓝牙连接。
- **每客户端有界输出队列**：慢消费者队列溢出时立即 fail-closed 断开该客户端（若其为扫描持有者则同步停止扫描），绝不静默丢弃广播帧。
- **事件扇出（Fan-out）**：扫描广播、适配器状态变更与被动断链事件各自按客户端队列独立分发。
- **GATT 失效**：已发现的数据库失效时，即使没有通知订阅，在线的所属租约也会收到携带 `connection` 和 `session` 的 `gattInvalidated`。客户端应丢弃匹配的拓扑，并在再次访问属性前重新发现。重新发现、刷新缓存和断开连接成功时，相应回执已表明旧会话失效。
- **操作等待与取消**：每个会话最多一个前台操作，每个租约最多 16 个并发自动连接。定向 `cancel` 可在提交前移除排队的连接，守护进程返回 `requested` 和对应的取消终态。已提交的操作由其控制器处理取消，取消不等于回滚。
- **退出资源归零报告**：服务退出时显式关闭 `Bleng` Owner 并输出 `ResourceSnapshot`。

## 源码导航

`src/serve/dispatch.rs` 统一路由，`session.rs` 负责排队、带外取消和重新附着，`leases.rs` 负责资源归属与清理。`connection.rs` 和 `subscription.rs` 分别管理连接、订阅的登记、事件转发和迟到结果回收。扫描、GATT 读写、链路设置和设备清单分别见 `scan.rs`、`gatt.rs`、`link.rs`、`devices.rs`。

## 明确不负责的部分

- 不实现任何 BLE 协议语义（由 `bleng` → `bleng-core` 负责）；
- 不自带模拟后端。CLI 启用 `bleng/in-memory-backend`，用 `--backend fake` 选择离线模拟，不构成 RF 证据；
- **不被 Tauri 插件依赖**：Tauri 插件在同进程内直接调用 `bleng`，无需跨进程守护进程租约。
