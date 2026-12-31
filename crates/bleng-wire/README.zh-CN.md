# `bleng-wire` — L3 桌面守护进程线协议

[English](README.md) · [简体中文](README.zh-CN.md)

`bleng-wire` 是**桌面本地守护进程线协议**的唯一定义处：包含客户端请求枚举 `ClientRequest`、服务端响应/推送帧枚举 `ServerFrame`、标准 JSON 文本序列化以及同步生成的 TypeScript Schema（[`@blengine/bleng-wire`](ts/README.zh-CN.md)）。

> `bleng-core` 定义 BLE 底层契约。Tauri Rust 插件直接依赖 `bleng` 与 `bleng-core`，不经过守护进程线协议。JavaScript guest 自带生成类型，无 `@blengine/bleng-core` 依赖。

```mermaid
flowchart LR
    Core["bleng-core (feature = wire)"] -->|"零拷贝重导出"| Wire["crates/bleng-wire"]
    Wire -->|"ClientRequest / ServerFrame"| Daemon["bleng-server 本地传输承载"]
    Wire -->|"ts-rs 逐字节门禁"| TS["@blengine/bleng-wire"]
    Fixtures["fixtures/*.json"] -->|"Rust 往返校验"| Wire
    Fixtures -->|"前端 Reducer 校验"| Dash["frontends/dashboard"]
    TS --> Dash
```

## 核心导出与协议要素表

| 导出项 | 职责与契约规则 |
|---|---|
| `PROTOCOL_VERSION`（当前 `13`，握手与状态携带后端来源） | 协议版本号，守护进程在 `hello` 握手时严格精确比对，任何帧结构变更必须递增 |
| `MAX_REQUEST_FRAME_BYTES` / `MAX_RESPONSE_FRAME_BYTES` | 入站请求帧上限 `64 KiB`、出站响应帧上限 `4 MiB`，越界立即拒绝 |
| `ClientRequest` | 客户端可发送的全部指令（`hello`、`status`、`cancel`、`scanStart`/`Stop`/`Watch`、`connect`/`disconnect`、GATT 与描述符读写、RSSI/MTU/PHY/优先级/缓存刷新、配对、设备清点/认领、订阅、`quit`） |
| `ServerFrame` | 守护进程返回的全部类型化响应与异步推送帧（含 `hello` 全量租约快照、广播 `event`、`gatt`、`phy`、`notification`、`connectionEnded`、`error` 等） |
| `bleng-core` 重导出记录 | `AdapterSnapshot`、`DeviceRecord`、`GattService`、`MtuInfo`、`PhyInfo`/`PhyPreference`、`BondState`、`CancelOutcome` 等直接复用 `bleng-core` 结构体，零冗余 `*Dto` 拷贝 |
| 线协议专用词表 | `ErrorCategory`（`protocol` / `identity` / `request` / `host` / `adapter`）、`AdoptSource`、`Subscription` |

客户端与守护进程必须一起升级。v13 通过握手与状态报告装配来源，并在 `scanDone.failure` 中保留扫描失败终态。v12 新增连接 PHY 查询与协商（`queryPhy`、`requestPhy` 与 `phy` 帧）。
v11 支持按 `requestId` 定向取消，要求通知值携带 `subscription`，
并新增异步推送帧 `gattInvalidated`。其 `connection` 和 `session` 精确标识需丢弃的拓扑，链路可以继续保持连接。
v10 可能静默忽略目标 ID，误取消其他连接。握手被拒绝时不得降级重试。

## 编码与三轴错误帧规则

1. **单一编码铁律**：所有 `u64` ID 序列化为**十进制字符串**（防止浏览器 `JSON.stringify` 因 `bigint` 报错或 `Number` 精度丢失），所有二进制字节负载采用**带填充标准 Base64**，缺省值为 `null`，所有 JSON 键名与枚举标签统一为 `camelCase`。
2. **三轴错误分类（`ServerFrame::Error`）**：
   - `category`：指出哪一层边界拒绝（线协议/租约 `protocol`/`identity` 视为致命错误；参数校验 `request`；引擎执行 `host`）；
   - `domain`：当由 `bleng` 引擎产生时填入共享 `FailureDomain`（`submission`、`operation`、`delivery` 等），传输层拒绝则为 `null`；
   - `code`：稳定的机器可读错误码（如 `bleng.timeout`、`scan_active`）。

## 已检入且受双端 Fixture 保护的 TypeScript 类型

线协议与 dashboard 共用内部 TypeScript 源码 `@blengine/bleng-core`。检入 `ts/` 后，dashboard 可直接导入 `@blengine/bleng-wire`，无需运行生成器。两个内部 TS 工程均不单独打包。

```sh
pixi run cargo test -p bleng-wire -- --ignored   # 重新生成 crates/bleng-wire/ts/index.ts
pixi run cargo test -p bleng-wire               # 逐字节校验检入的 index.ts 无漂移，并跑通全部共享 JSON 夹具
```

`fixtures/{request,frame}/*.json` 同时被 Rust 侧 `tests/fixtures.rs` 与前端面板 `frontends/dashboard/src/fixtures.test.ts` 加载验证，保证 Rust 与 TypeScript 对每一种帧格式的解析严格一致。
