# `bleng` — L2 统一异步引擎与会话运行时

[English](README.md) · [简体中文](README.zh-CN.md)

宿主通过 `Bleng` 使用 BLE 引擎。内部的 `RuntimeOwner` 管理 Tokio 运行时、Actor 和 `ObservationRouter`。Actor 跟踪操作、截止时间与取消，通过 `bleng_core::BackendGate` 将命令派发给选定的 `BleBackend`，并将观察事件路由到有界拉取流。

## 职责边界

- **负责（Owns）**：Owner 生命周期（`Bleng::open` / `Bleng::new` + 可选 `provider` 后端装配）、私有 Tokio Actor 循环（`runtime/`）、`begin_*` 提交接口、类型化 `Operation<T>` + `CancelHandle` 句柄（`wait` / `cancel`）、有界观察流（扫描、适配器、伴随设备、连接终结、通知、配对进度）、规范错误码映射（`failure.rs`）以及资源归零屏障 `shutdown()`。
- **不负责（Does not own）**：具体系统蓝牙实现（通过注入 `BleBackend` 获得）、跨语言 FFI 保留胶水（属于 `bleng-ffi`）、守护进程传输协议或前端 UI。

```mermaid
flowchart LR
    Caller["上层适配器 / 调用方"] -->|"begin_* / shutdown"| Facade["Bleng 门面"]
    Facade -->|"提交许可"| Actor["BlengActor"]
    Actor -->|"并发许可 + 参数校验"| Gate["L0: BackendGate"]
    Gate -->|"同步派发"| Backend["L1: BleBackend"]
    Backend -->|"BleEvent"| Ingress["FIFO 事件回流"]
    Ingress --> Actor
    Actor -->|"结算单次终结"| Waiter["Operation 等待者"]
    Actor --> Router["ObservationRouter"]
    Router --> Lanes["有界拉取流 (lanes/)"]
    Waiter -->|"failure.rs 映射"| Caller
    Lanes -->|"next_event"| Caller
```

## 推荐源码阅读顺序

| 顺序 | 路径 | 阅读重点 |
|---|---|---|
| 1 | `src/lib.rs` | 模块职责边界：本 crate 负责异步生命周期与有界流，`bleng-core` 负责纯契约 |
| 2 | `src/facade/mod.rs` | `Bleng` 主门面对象：`open`、各类 `begin_*` 提交方法与 `shutdown` |
| 3 | `src/facade/operations.rs` | 泛型 `Operation<T, K>`、值类型 `CancelHandle` 与具名操作别名 |
| 4 | `src/runtime/` | Tokio Actor 主循环：并发许可、统一预约表 `reservations/`、FIFO 事件路由与观察者注册 |
| 5 | `src/lanes/` | 有界拉取流（`ScanDelivery`、`AdapterDelivery`、`CompanionPresenceDelivery`、`ConnectionLane`、`NotificationDelivery`、`BondProgressDelivery`） |
| 6 | `src/failure.rs`、`src/error.rs` | 全仓唯一的错误域与稳定 `code` 投影表（`OperationFailure`） |
| 7 | `tests/typed_operations.rs`、`tests/write_ccc_loss_model.rs` | 黑盒契约测试：验证单消费者等待、取消语义与 CCC 写入丢失模型 |

## 贯穿全局的第一铁律

**提交可能同步失败。** 例如，有界提交队列已满时，`begin_*` 会直接返回错误。`Ok(handle)` 仅表示请求已入队。actor 在派发前决定是否准入并预留资源，后端仍可拒绝命令。通过 `handle.wait(timeout_ms).await` 获取操作结果，从 `src/lanes/` 下的有界流拉取持续事件。

## 安全与契约状态

`bleng` 是内部核心 Rust crate，全局启用 `#![deny(unsafe_code)]`。其对外跨语言投影通过 `bleng-ffi` 纳入 `api-snapshots/bleng-{rust,kotlin,swift}.txt` 快照评审。
