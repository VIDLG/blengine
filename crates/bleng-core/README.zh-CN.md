# `bleng-core` — L0 规范 BLE 契约、同步门卫与跨层共享原语

[English](README.md) · [简体中文](README.zh-CN.md)

`bleng-core` 位于四层架构的最底层（**L0**）。其上所有模块（`bleng-backend-kit`、`backends/*`、`bleng`、`bleng-ffi`、`bleng-wire` 与各端适配器）均使用此处定义的数据类型对话；本 crate 完全不知晓 Tokio、后台线程、定时器、传输协议或任何操作系统蓝牙 SDK。

```mermaid
flowchart LR
    subgraph Upper["上层引擎与跨语言投影 (L2 / L3)"]
        L2["bleng 异步引擎"]
        FFI["bleng-ffi (ffi)"]
        WIRE["bleng-wire (wire)"]
        TS["@blengine/bleng-core"]
    end

    subgraph Core["L0: crates/bleng-core"]
        DTO["contract/ 规范契约"]
        GATE["BackendGate 门卫"]
        ING["BackendEventIngressHandle"]
    end

    subgraph L1["L1: backends/*"]
        BE["impl BleBackend"]
    end

    L2 -->|"提交命令"| GATE
    GATE --> BE
    BE -->|"回推 BleEvent"| ING
    ING --> L2
    DTO --> FFI
    DTO --> WIRE
    DTO --> TS
```

## 模块划分表

| 模块路径 | 核心职责 |
|---|---|
| `src/contract/` | 命令、纯值 DTO、事件、`BackendError`、不透明 `u64` ID 包装、GATT 拓扑结构，以及跨层故障与终结词表（`OperationKind`、`FailureDomain`、`OperationFailure`、`ConnectionEndReason`、`NotificationEndReason`、`CompanionPresence`） |
| `src/backend.rs` | `BleBackend` trait，由 `backends/{apple,android,in-memory}` 实现 |
| `src/gate.rs` | 同步门卫 `BackendGate`：在进入后端前统一完成参数边界校验与派发 |
| `src/ingress.rs` | `BackendEventIngressHandle` 与 `BleEventSink` 事件上行回流接口 |
| `src/wire.rs` + `ts/` | 按需启用的 `wire` / `ts` 特性：`ScanFilters`、`ScanState`、标准 Base64 编解码及 wire 和 dashboard 共用的内部 TypeScript 源码 [`@blengine/bleng-core`](ts/README.zh-CN.md)（`ts/index.ts`）。Tauri guest 自带生成类型，无需独立 core 包 |

## 明确不负责的部分

不持有异步运行时、Worker 线程、定时器、邮箱或全局 BLE 状态账本。`BackendGate` 仅做同步参数校验与派发转发，不是运行时。

## 契约与快照状态

属于 **ABI 冻结保护层**。启用 `feature = "ffi"` 导出的纯值 UniFFI DTO 形状由 `api-snapshots/bleng-core-{rust,kotlin,swift}.txt` 快照固定，通过 `pixi run just binding::snapshot-check` 校验；`ts/index.ts` 由 `cargo test -p bleng-core --features ts` 逐字节对比校验。
