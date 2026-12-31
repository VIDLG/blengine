# `crates/` — 核心 Rust 库层

[English](README.md) · [简体中文](README.zh-CN.md)

第一次读代码，先看[维护者手册](../docs/architecture/README.zh-CN.md)，再用[读取练习](../docs/architecture/read-path.zh-CN.md)串起契约、引擎和回调。

本目录承载 BLEngine 的核心四层 Rust 库体系（L0、L2、L3；L1 平台后端位于同级的 [`backends/`](../backends/README.zh-CN.md)）。`tools/tests/test_layering.py` 检查 Cargo 依赖边界，包括 L3 各库之间的依赖。

| 架构层 | Crate | 核心职责（Owns） | 明确不负责（Does **not** own） |
|---|---|---|---|
| **L0** | [`bleng-core`](bleng-core/README.zh-CN.md) | 规范 BLE 契约（命令、DTO、事件、错误、UUID、GATT 拓扑）、`BleBackend` trait、同步门卫 `BackendGate` + `BackendEventIngressHandle`、跨层共享错误与终结语义（`OperationKind`、`FailureDomain`、`OperationFailure`、`ConnectionEndReason`、`NotificationEndReason`、`CompanionPresence`）以及可选 `wire`/`ts` 导出（供 wire 与 dashboard 共享的内部类型 [`@blengine/bleng-core`](bleng-core/ts/README.zh-CN.md)） | 异步运行时、后台线程、定时器、消息队列或全局 BLE 状态账本 |
| **L0** | [`bleng-backend-kit`](bleng-backend-kit/README.zh-CN.md) | 跨平台后端复用的无 SDK 机械原语：单链路串行队列 `OperationLane`、可立即撤防看门狗 `WatchdogSlot`、单进程控制器租约 `ProcessLease`、广播过滤谓词与锁外事件投递 `Shared<State>` | 任何系统蓝牙 SDK（CoreBluetooth、Android Framework BLE） |
| **L2** | [`bleng`](bleng/README.zh-CN.md) | 统一的 Tokio 原生异步引擎：`begin_*` 提交入口、类型化 `Operation<T>` + `CancelHandle`（`wait` / `cancel`）、有界拉取流（`lanes/`）、唯一错误码映射表（`failure.rs`）、可选后端装配器 `provider`（`BackendChoice`）与资源归零 `shutdown()` 屏障 | 进程间通信载体、多客户端策略、跨语言 FFI 保留胶水 |
| **L3a** | [`bleng-ffi`](bleng-ffi/README.zh-CN.md) | 全仓唯一的跨语言 Stable UniFFI 原生镜像，严格导出 `bleng_core`（纯值 DTO）与 `bleng_ffi`（`Central` 门面、`CentralFfiError`、各能力视图与记录），以及平台原生生命周期保留接口（Android `CentralLifetime` JNI 与 Apple `bleng_central_retain` / `bleng_central_retire` C ABI） | React Native JS 代码、Flutter Dart 代码或各端宿主 App 壳工程 |
| **L3b** | [`bleng-wire`](bleng-wire/README.zh-CN.md) | 桌面守护进程线协议（`ClientRequest` / `ServerFrame`）、JSON 编解码、线协议专用枚举及检入版本库的 `@blengine/bleng-wire` 内部 TypeScript 定义 | BLE 业务语义、Tauri 插件进程内命令 |
| **L3b** | [`bleng-server`](bleng-server/README.zh-CN.md) | 本地多客户端守护进程服务：客户端租约（lease）、断线宽限重连（grace/reattach）、传输承载（UDS / stdio / 本地 HTTP+WS）、每客户端有界发送队列、事件扇出与单客户端操作取消 | BLE 状态机、前端 UI 页面资源（由调用方注入） |
| **L3b** | [`bleng-client`](bleng-client/src/lib.rs) | `Channel` 封装 Unix Socket 或私有传输及 `hello` 握手；`Session` 封装状态查询、发现与 GATT 等单次操作流程 | 服务端租约策略、CLI 参数解析、MCP 工具 |
| **L3b** | [`bleng-mcp`](bleng-mcp/src/lib.rs) | `rmcp` stdio 工具、租约内有效的引用、服务范围与写入授权、操作票据 | 重复实现传输、独立二进制或 RF 验收 |

[`apps/bleng-cli`](../apps/bleng-cli/README.zh-CN.md)（Cargo 包 `bleng-desktop-cli`）将上述库装配为唯一的 `bleng-desktop` 可执行程序。`mcp` 使用 MCP，`serve --stdio` 使用带长度前缀的 `bleng-wire`。标准构建不含实验室参数。

不在本目录内的同级分层：
- [`backends/`](../backends/README.zh-CN.md)：`apple`、`android`、`in-memory` 三个 L1 后端实现；
- [`integrations/`](../integrations/README.zh-CN.md)：React Native、Flutter 与 Tauri 2 框架适配器；
- [`frontends/`](../frontends/README.zh-CN.md)：共享工作台面板与跨框架场景契约；
- [`examples/`](../examples/README.zh-CN.md)：可运行快速开始示例；
- [`testkits/`](../testkits/README.zh-CN.md)：`bleng-testkit` 确定性测试替身；
- [`tests/`](../tests/README.zh-CN.md)：消费者宿主、声明式场景与硬件外设套件。

## 单向依赖铁律

```mermaid
flowchart TD
    subgraph L3["L3: 跨语言 FFI 与本地守护进程"]
        FFI["bleng-ffi"]
        SRV["bleng-server"]
        WIRE["bleng-wire"]
        CLIENT["bleng-client"]
        MCP["bleng-mcp"]
    end

    subgraph L2["L2: 统一异步引擎"]
        ENG["bleng"]
    end

    subgraph L1["L1: 平台蓝牙后端 (../backends/)"]
        APL["backends/apple"]
        AND["backends/android"]
        MEM["backends/in-memory"]
    end

    subgraph L0["L0: 规范契约与后端公共组件"]
        CORE["bleng-core"]
        KIT["bleng-backend-kit"]
    end

    FFI --> ENG
    FFI --> CORE
    MCP --> CLIENT
    MCP --> WIRE
    CLIENT --> SRV
    CLIENT --> WIRE
    CLIENT --> CORE
    SRV --> ENG
    SRV --> WIRE
    WIRE --> CORE

    ENG -.->|"可选 provider"| APL
    ENG -.->|"可选 provider"| AND
    ENG -.->|"可选 provider"| MEM
    ENG --> CORE

    APL --> CORE
    APL --> KIT
    AND --> CORE
    AND --> KIT
    MEM --> CORE
    KIT --> CORE
```

- `backends/*` **只能**依赖 `crates/bleng-core` 与 `crates/bleng-backend-kit`，绝不反向依赖 `bleng`；
- `integrations/tauri-plugin-bleng` 直接依赖 `crates/bleng` 与 `crates/bleng-core`，**绝不**依赖守护进程的 `bleng-wire` 或 `bleng-server`；
- `testkits/bleng-testkit` 在 `crates/*` 中**仅允许**出现在 `[dev-dependencies]`，桌面 CLI 的 `fake` 后端来自 `backends/in-memory`，不依赖测试工具包。

## 契约校验与快照保护

本目录下所有 crate 均标记 `publish = false`（BLEngine 发布 SDK 归档和桌面 CLI，不单独发布内部 Rust crate）。其中跨语言冻结边界（`bleng_core` 纯值 DTO + `bleng_ffi` 能力面）由根目录 `api-snapshots/` 下的 6 份快照文件（`bleng-core-{rust,kotlin,swift}.txt` 与 `bleng-{rust,kotlin,swift}.txt`）守护，通过 `pixi run just binding::snapshot-check` 精确拦截任何意外符号漂移。
