# BLEngine 维护者手册 · 从哪里读起

[English](README.md) · [简体中文](README.zh-CN.md) · [文档中心](../README.zh-CN.md)

**第一次接手，先打开 [`Bleng::begin_read_characteristic`](../../crates/bleng/src/facade/mod.rs)，再打开[一条读取测试](../../crates/bleng/src/runtime/tests/characteristic_io.rs)。** 前者告诉你调用者交出了什么，后者告诉你引擎收到哪些证据才能把字节交还给调用者。看懂这一来一回，就能沿用同一思路读写入、发现和订阅。

| 现在的任务 | 建议的阅读顺序 | 读完应能回答 |
|---|---|---|
| 接手仓库 | 本页 → [跟踪一次读取](read-path.zh-CN.md) → [修改与排障](maintenance.zh-CN.md) | 一个操作经过哪些判断，谁有权结束它？ |
| 排查线上问题 | [按症状定位](maintenance.zh-CN.md) → [操作时序](read-path.zh-CN.md) | 是没提交、没完成，还是已经完成但没送到调用方？ |
| 新增能力或平台 | [职责表](#谁负责什么) → [改动清单](maintenance.zh-CN.md) → [计划 §2、§16](../../.plan/PLAN.md) | 哪一层拥有规则，哪些端要补测试？ |
| 给应用接入 BLE | [RN](../../integrations/react-native-bleng/API.zh.md) · [Flutter](../../integrations/flutter-bleng/API.zh.md) · [Tauri](../../integrations/tauri-plugin-bleng/API.zh.md) | 应用如何拿到句柄、读结果并关闭？ |

## 为什么要这样设计

想象一个读请求已经交给了系统。页面在 20 ms 后放弃等待，外设在 40 ms 后才回复。同一时刻，另一个页面可能正读取同一条特征。若按 UUID 投递，旧回复有机会落到新请求上。若页面超时就释放原生队列，平台还可能认为上一条操作在执行。若所有设备共用一个原生队列，一台慢设备就能拖住其他设备。

BLEngine 因此把三个判断分开。

1. **谁有权操作这个对象。** 一个 owner 管理自己的连接与 GATT 会话。句柄标识来源和有效期，相同 UUID 可以出现在不同设备，甚至同一设备的不同特征实例上。
2. **平台实际上做到了哪一步。** 原生后端知道系统接收了什么、回调属于哪个对象、是否还能取消。每条连接独立推进，并保留尚未排空的回调关联。
3. **调用方现在能知道什么。** 引擎把回调与命令配对，区分等待期限、操作终态和观察流。各框架通过自己的传输机制呈现同一组结果。选择设备、业务重试和重订阅由应用决定。

## 谁负责什么

图中的箭头代表一次调用的方向，事件沿回调入口返回。Cargo 依赖边界由[分层测试](../../tools/tests/test_layering.py)单独检查。

```mermaid
flowchart TD
    Mobile[RN 与 Flutter] --> FFI[bleng-ffi Central]
    FFI --> Engine[Bleng]
    Webview[Tauri WebView] --> Plugin[tauri-plugin-bleng]
    Plugin --> Engine
    Agent[DSH 或 Zed] --> MCP[bleng-mcp]
    MCP --> Client[bleng-client]
    Commands[桌面命令] --> Client
    Client --> Server[bleng-server 与 bleng-wire]
    Server --> Engine
    Engine --> Owner[RuntimeOwner 与 BlengActor]
    Owner --> Gate[BackendGate]
    Gate --> Native[BleBackend 实现]
    Native --> Ingress[BackendEventIngressHandle]
    Ingress --> Port[BackendPort]
    Port --> Owner
    Owner --> Wait[单次操作结果]
    Owner --> Router[ObservationRouter]
    Router --> Streams[扫描、连接、通知等观察通道]
```

| 层 | 从源码进入 | 这一层做出的决定 |
|---|---|---|
| L0 契约 | [`bleng-core`](../../crates/bleng-core/src/lib.rs) · [`BackendGate`](../../crates/bleng-core/src/gate.rs) | 定义命令、事件、值、错误和 `BleBackend`。同步校验、绑定、派发、取消与关闭互斥。连接状态和异步等待由上层持有。 |
| L0 后端公共设施 | [`bleng-backend-kit`](../../crates/bleng-backend-kit/src/lib.rs) | 复用每条连接的操作队列、看门狗、扫描谓词、加锁修改和锁外投递。原生对象留在各平台。 |
| L1 平台 | [Apple](../../backends/apple/src/backend.rs) · [Android](../../backends/android/src/backend.rs) · [内存实现](../../backends/in-memory/src/environment.rs) | 将命令映射到平台，关联原生回调、串行化 GATT、失效和清理。内存实现提供可重复的离线行为。 |
| L2 引擎 | [`Bleng`](../../crates/bleng/src/facade/mod.rs) · [`RuntimeOwner`](../../crates/bleng/src/runtime/owner.rs) · [`BlengActor`](../../crates/bleng/src/runtime/actor.rs) | 同一代 owner 内统一有界提交、身份校验、操作记录、完成条件、事件路由和关闭。`provider` 按显式启用的功能选择后端。 |
| L3 接入 | [FFI](../../crates/bleng-ffi/src/central.rs) · [Tauri](../../integrations/tauri-plugin-bleng/src/lib.rs) · [服务](../../crates/bleng-server/src/serve/mod.rs) · [协议](../../crates/bleng-wire/src/lib.rs) | 负责外语句柄、WebView 操作表、客户端租约或传输编码。Tauri 在进程内调用 Rust，桌面服务单独处理多客户端问题。 |

**判断抽象放在哪里**。不同平台需要相同的队列上限时，把数值放在 L0 契约，把入队算法放在后端公共设施。L2 仍需单独判断请求是否属于当前会话。L1 声明平台能否区分读取响应与通知快照。L0 定义[冲突矩阵](../../crates/bleng-core/src/contract/capabilities.rs)，L1 和 L2 分别根据自己掌握的事实执行。只有 WebView 需要的操作编号表留在 Tauri。先问哪个组件掌握做决定所需的事实，再决定共享哪段代码。

[CLI](../../apps/bleng-cli/) 只装配一个 `bleng-desktop` 程序。[MCP 适配器](../../crates/bleng-mcp/)和单次 daemon 命令共用[客户端通道](../../crates/bleng-client/src/channel.rs)，BLE 租约归服务端管理。MCP 的 `deviceRef` 仅在所属会话有效，不是平台 ID，也不能证明设备身份。

## 仓库里哪些文件应该改

从异常出现的地方向内找，直到找到最早做错决定的那一层。比如 Dashboard 显示连接仍在，先找对应的 `ConnectionStateChanged`。引擎和宿主都拿到了终态，就追 UI 投影。若只有某个平台没有发出终态，再去看它的回调关联与看门狗。

| 目录 | 维护时怎么用 |
|---|---|
| [crates](../../crates/README.zh-CN.md) 和 [backends](../../backends/README.zh-CN.md) | 先看 `crates/bleng/src/facade` 对调用方的承诺，再沿 `runtime`、`lanes` 和对应平台追踪。`bleng-core` 中的 Rust 数据定义是共享契约来源 |
| [integrations](../../integrations/README.zh-CN.md) | 手写门面负责语言习惯、参数和生命周期。生成的 TS、Dart 绑定和符号锚点应从来源重新生成 |
| [frontends](../../frontends/README.zh-CN.md) 和 [examples](../../examples/) | Dashboard 与场景契约由前者维护。后者展示调用方式。排查样例前先对照包的 API |
| [testkits](../../testkits/README.zh-CN.md) 和 [tests](../../tests/README.zh-CN.md) | 脚本后端控制回调时序，`tests/consumers` 验证下游应用，`tests/scenes` 定义场景，`tests/peripherals` 控制实物夹具 |
| [just](../../just/) 和 [tools](../../tools/README.zh-CN.md) | 先查配方实际执行的脚本。构建、设备租约、证据校验和打包分属不同工具。`.work/` 和 `dist/` 是本地产物 |

## 先认清身份，再读恢复代码

| 身份 | 在哪里有效 | 哪些变化会让旧引用失效 |
|---|---|---|
| `Bleng` / owner | 一代引擎运行时。RN 与 Flutter 的 `Central.start` 装配并初始化它，进程内的 `owner_id()` 用于保留和退役 | 显式关闭结束这一代。已关闭的 FFI `Central` 不能重启 |
| `PeripheralId` | 一个后端保留的外设。跨次启动需要平台身份时看 `begin_adopt_platform` 的平台限制 | 缓存淘汰、原生对象失效或管理器换代后重新获取 |
| `ConnectionId` | 一次连接生命周期 | 重新连接分配新 ID，即使对端相同 |
| `GattSessionId` 与属性 ID | 该连接已提交的 GATT 拓扑 | 服务失效、成功替换拓扑或断开后重新发现。发现失败能否保留原拓扑取决于原先是否仍有效 |
| `SubscriptionId` | 特定连接、会话与特征的订阅 | 禁用、会话失效或断开后按需重新订阅 |
| `CommandId` | 一次提交及其回调关联 | 同一个操作再次 `wait` 沿用原命令。再次 `begin_*` 是新命令 |

不同 owner 可以产生相同的数字。Tauri `reopen` 通过 `ResourceScope` 延续扫描、连接、GATT 会话和订阅 ID 序列。旧回调、外设句柄和操作能力仍属于原 owner。

- **same-owner** 保留原 `Bleng` 与后端。[Apple 管理器](../../backends/apple/src/backend.rs)在满足条件时可以在这一代内重建。进程号相同无法证明管理器是否换过。
- **fresh-owner** 在同一进程中退役前一代，核验清理与资源归零，再装配新的 `Bleng` 和后端。移动 FFI 路径需要新建 `Central`。
- **fresh-process** 要求新进程和新启动身份。原进程消失无法证明旧资源归零。用恢复回调证明系统交还了状态，用后续连接、读值或订阅证明业务恢复。

## 哪些材料可以作为依据

[项目规则](../../AGENTS.md)和[唯一架构计划](../../.plan/PLAN.md)规定分层、约束与准出条件。本手册解释实现。通过[测试指南](../testing/README.zh-CN.md)选择验证路径，在[候选报告](../testing/reports/README.zh-CN.md)里核对设备、构建摘要和失败范围。[研究材料](../research/README.zh-CN.md)保留技术选择的背景，包括[早期恢复设计](bleng-recovery.md)里的旧 Supervisor 方案。修改当前代码时沿本页源码链接定位实现。
