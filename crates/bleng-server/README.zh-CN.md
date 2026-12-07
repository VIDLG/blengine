# `bleng-server` — L3 本地多客户端守护进程服务层

[English](README.md) · [简体中文](README.zh-CN.md)

`bleng-server` 封装了一个**本地蓝牙守护进程**所需的全部会话与传输能力：单一 `Bleng` 引擎实例、统一的 [`bleng-wire`](../bleng-wire/README.zh-CN.md) 协议分发，以及面向多个本地并发客户端的租约与队列治理。本 crate 是纯库，不直接产出二进制，也不内嵌前端静态资源（由 [`examples/desktop/cli`](../../examples/desktop/README.zh-CN.md) 等可执行前端注入）。

## 支持的四种本地传输承载（Carriers）

四种承载全部汇入同一条 `Daemon::serve_stream` 分发路径，不存在第二套命令分发代码：

```mermaid
flowchart LR
    subgraph Clients["多路本地客户端"]
        C1["单次 CLI (UDS 0600)"]
        C2["编辑器扩展 (stdio)"]
        C3["浏览器面板 (WS + Token)"]
        C4["集成测试 (双工管道)"]
    end

    subgraph Daemon["bleng-server 守护进程服务"]
        Stream["serve_stream 协议分发"]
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
| 标准输入/输出（stdio） | `serve::serve_stdio` | 通过管道驱动守护进程的编辑器插件（如 Zed / VS Code 扩展） |
| 本地回环 HTTP + WebSocket | `serve::serve_config_with_dashboard` | 浏览器工作台面板（强制校验回环 `Host`、同源 `Origin` 与 `Sec-WebSocket-Protocol: bleng-token.<token>`） |
| 进程内双工管道 | `inproc::InProcessSession::start` | 守护进程集成测试与进程内会话桥 |

## 核心职责

- **多客户端租约与宽限期重连（Leases & Grace Reattach）**：每个客户端通过 `hello` 建立（或凭原 `client_id` 在默认 15 秒宽限期内重连恢复）租约；同一时刻由一个租约持有主动扫描控制权，其余租约可共享观察广播；租约过期后自动有序清理其持有的通知订阅与蓝牙连接。
- **每客户端有界输出队列**：慢消费者队列溢出时立即 fail-closed 断开该客户端（若其为扫描持有者则同步停止扫描），绝不静默丢弃广播帧。
- **事件扇出（Fan-out）**：扫描广播、适配器状态变更与被动断链事件各自按客户端队列独立分发。
- **跨客户端隔离的操作等待与取消**：每个客户端拥有独立的在途操作槽位（`OperationSlot` + `CancelHandle`），客户端只能取消自己发起的操作，且取消回执之后仍会如实投递该操作的最终终结帧。
- **退出资源归零报告**：服务退出时显式关闭 `Bleng` Owner 并输出 `ResourceSnapshot`。

## 明确不负责的部分

- 不实现任何 BLE 协议语义（由 `bleng` → `bleng-core` 负责）；
- 不包含任何测试假后端（测试或演示用的 `FakeBackend` 由外部通过 `OwnerSource::Backend` 注入）；
- **不被 Tauri 插件依赖**：Tauri 插件在同进程内直接调用 `bleng`，无需跨进程守护进程租约。
