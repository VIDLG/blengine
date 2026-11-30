# ABI 评审包 — 当前候选（2026-11-29）

**结论：现在不冻结。** 但工作区里有两处已落地的公共面变更需要一次日常 review（本文第 2、3 节）。
冻结签署留到 iOS 真机 RF 和同一候选上的完整闭环之后（第 6 节）。

机械事实（本文件写作时实跑）：

| 检查 | 结果 |
|---|---|
| `pixi run just binding snapshot-check` | `verified 3 reviewed API snapshots` |
| `pixi run just binding bleng-snapshot-check` | `verified 6 reviewed API snapshots` |
| `pixi run just binding freeze-inventory-check` | `freeze_inventory=fresh` |
| `pixi run just freeze::closed-loop-offline` | `offline=passed` |

快照与 HEAD 的差异只有两处：`bleng-rust +5`、`supervisor-rust +3`，没有删除行。

---

## 1. 对应关系

| 快照 | 源 | 说明 |
|---|---|---|
| `api-snapshots/{rust,kotlin,swift}.txt` | `crates/blehub`（`blehub-uniffi`） | 未变化 |
| `bleng-{rust,kotlin,swift}.txt` | `crates/bleng`（`bleng-uniffi`） | 三面都变了（`CancelOutcome` 进 foreign 面） |
| `supervisor-{rust,kotlin,swift}.txt` | `crates/bleng-supervisor/src/{platform,ffi}` | Rust/Kotlin/Swift 三面同时变 |

---

## 2. 变更 A — `bleng::PendingOperation`（Rust-only）

```diff
+pub trait PendingOperation: Send + Sync {
+    fn command_id(&self) -> CommandId;
+    async fn cancel(&self) -> Result<CancelOutcome, BlengError>;
+}
```

- 源：`crates/bleng/src/facade/operations.rs:28`。文档明确它是 **Rust-only**（无 UniFFI 属性），
  `async_trait` 是为了 `Arc<dyn PendingOperation>` 的 dyn 兼容。
- 破坏性：**无**（纯新增；没有实现者需要改）。
- 消费方：`crates/bleng-host/src/operation.rs`（`OperationSlot` 持有 `Arc<dyn PendingOperation>`），
  即 desktop / Tauri 的“在飞操作”记录。Kotlin/Swift 快照里没有它（已核对）。
- 与 D7 的关系：这是 D7 允许的 async/await 便捷层的 **Rust 侧支撑**；提交原语仍是 `begin_*` /
  `wait` / `cancel`，没有新增提交语义。
- 需要你决定：
  1. 名字 `PendingOperation` 与 RN JS 的 `PendingOperation<T>` 接口同名但不同层（Rust trait vs JS
     interface）。**保持同名，还是把 Rust trait 改名**（例如 `PendingCommand`）以避免文档/搜索混淆？
  2. `cancel()` 返回 `Result<CancelOutcome, BlengError>` 且不消费结果 —— 这就是已批准的长期形状：
     `AlreadyTerminal` / `NotInFlight` / `NotCancellable` / `OwnerUnavailable` 是答案，只有 `Err`
     才是真故障。

**建议：批准，保持同名。** 两处代码不在同一语言面，文档已注明 Rust-only；改名会让
`bleng-host` 的语义与 D7 文档脱节。

---

## 3. 变更 B — `ForeignPlatformOwnerSession` 新增三个方法

```diff
+    async fn wait_event_reader(&self) -> Result<(), SupervisorFfiError>;
+    async fn resource_snapshot(&self) -> Result<Vec<ForeignResourceCount>, SupervisorFfiError>;
+    async fn execute_recovery_action(&self, sequence: u64, action: ForeignPlatformRecoveryAction)
+        -> Result<ForeignPlatformActionResult, SupervisorFfiError>;
```

- 源：`crates/bleng-supervisor/src/ffi/adapter.rs`（foreign trait）与
  `crates/bleng-supervisor/src/platform.rs`（Rust 侧 `PlatformOwnerSession`，一一对应）。
- 破坏性：**是**。这是 `#[uniffi::export(foreign)]` trait，新增方法要求每个平台实现者实现。
  UniFFI foreign trait 没有默认实现，所以没有“兼容性开关”。
- 实现者（源码已核对，均实现）：
  - `integrations/react-native-bleng/ios/ApplePlatformSession.swift`（174 / 191 / 348 行）
  - `integrations/react-native-bleng/android/.../AndroidPlatformSession.kt`（90 / 109 / 131 行）
  - 测试与 artifact consumer：`tests/consumers/apple/bleng/macos/.../TypedOperations.swift`、
    `tests/consumers/android/bleng/.../PublishedBlengTest.kt`、`crates/bleng-supervisor/tests/ffi*`
  - `crates/bleng-host/src/session.rs`（Rust 侧平台 session）
- 需要你决定：
  1. 这三个名字是否是长期名称？尤其 `execute_recovery_action(sequence, action)`——`sequence` 的
     幂等/顺序语义必须在源码注释里成为承诺（当前只写了“由 supervisor 用 context 围栏”）。
  2. `resource_snapshot` 返回 `Vec<ForeignResourceCount>`：这个 DTO 已在 supervisor 快照里，
     字段是否稳定（冻结后会成为跨语言形状）？
- 未在本轮重跑的门禁：六个 artifact consumer 的编译。它们是“公共面真的能被消费”的证明，
  冻结前必须在同一候选上跑；本轮只核对了实现存在且 Rust 侧测试通过。

**建议：批准。** 三个方法都是 owner 生命周期与恢复证据所必需，且所有实现者已在源码中更新；
把“sequence 语义”补一句注释再冻结。

---

## 4. 9 项已签决定（2026-11-24）今天是否仍成立

逐条复核，没有发现与当前代码冲突：

| 项 | 今天的证据 |
|---|---|
| D1 本地惯用名（JS `close` / Rust `shutdown`） | 未变 |
| D2 按能力 pull，无 owner fan-in | 未变；Tauri 也是 pull cursor |
| D3 显式 `timeoutMs`，无全局 deadline | 未变 |
| D4 冻结字段形状，`code` 只追加 | 本轮无字段变化 |
| D5 缺省字段即分支 | 未变 |
| D6 `BlengPlatform = string` | 未变 |
| D7 允许 async/await 便捷层 | 已实现（RN `pending.ts`）；本次 `PendingOperation` 是其 Rust 侧支撑 |
| D8 0.x 不承诺版本兼容 | 本次 foreign trait 扩张按其处理（直接破坏，重建产物） |
| D9 冻结包名与 `createBlengCentral()` | 未变 |

**你只需要确认：以上 9 条今天仍然成立。** 如果都成立，这两处变更按 D7/D8 属于已批准方向。

---

## 5. 为什么现在不冻结

1. iOS 物理设备 RF 仍未通过（需要签名手机，人工步骤）。
2. 当前候选上的 iOS 20 场景序列没有重跑；2026-11-28 闭环是 17/18，第 18 步被设备侧
   `Timed out while enabling automation mode` 挡住（skip ≠ pass）。
3. 冻结要求“同一份产物上”的完整闭环：两端各 20 场景 + 4 条 native lane + 6 个 artifact
   consumer + 9 份快照。今天只跑了离线部分。
4. 语义上还有一些“冻结后改贵”的细节可以再收敛（例如第 3 节的问题 1）。

冻结没有机械开关：它等于“以后快照必须一直绿，且任何更新都走本流程”。所以现在保持
`snapshot-check` 绿、继续开发即可。

---

## 7. 理想设计（评审用）

这一节不是“现状必须改”，而是每个面在**冻结后仍然愿意承担**的形状；第 8 节给出最小可落地集合。

### 7.1 A：`PendingOperation`

理想形状：

```rust
/// 已提交、可能仍在飞的操作。Rust-only：外部调用者自己持有具体句柄。
pub trait PendingOperation: Send + Sync + 'static {
    fn command_id(&self) -> CommandId;
    /// 请求取消，不消费结果。
    async fn cancel(&self) -> Result<CancelOutcome, BlengError>;
}

pub enum CancelOutcome {
    /// 请求已送达该操作的控制器；终态仍会照常到达。
    Requested,
    /// 操作已经终止（太晚）。
    AlreadyTerminal,
    /// 该 owner 没有问题中的操作。
    NotInFlight,
    /// owner 正在关闭，取消无法送达。
    OwnerUnavailable,
}
```

理由：协议里的 `cancel_result.cancelled` 本来就是**布尔答案**，不是错误。当前
`Result<(), BlengError>` 把“已经完成”折成 `Err`，服务端再按 `is_ok()` 映射成
`cancelled: false` 并记一条 `cancel.failed` —— 一个正常否定被写成失败日志。
理想是让 trait 本身表达这个三态，服务端只把真正的 `Err`（派发失败/不可用）记为失败。

其余理想点：

- **sealed**（可选）：所有实现都在 `bleng` 内部，密封后第三方无法新增实现，冻结面更小；
- 保持 `async_trait`：仓库没有 dynosaur，单个 async 方法不值得新增依赖；文档已解释 dyn 兼容；
- 命名：与 RN JS 的 `PendingOperation<T>` 同名是**同一概念的两层**，建议保留并互相链接文档，
  不为了搜索方便而改名。

### 7.2 B：`ForeignPlatformOwnerSession` 三个方法

理想形状：

```rust
async fn wait_event_reader_drained(&self) -> Result<(), SupervisorFfiError>;
async fn resource_counts(&self) -> Result<Vec<ForeignResourceCount>, SupervisorFfiError>;
async fn execute_recovery_action(
    &self,
    sequence: RecoverySequence,
    action: ForeignPlatformRecoveryAction,
) -> Result<ForeignPlatformActionResult, SupervisorFfiError>;
```

理由：

- `wait_event_reader` 读起来像“等待 reader 出现”，实际语义是“owner 关闭后等待 reader 排空”；
  理想名是 `wait_event_reader_drained`（Rust 侧同名方法一起改）。
- `resource_snapshot` 返回的是 `Vec<ForeignResourceCount>`，不是 Rust 的 `ResourceSnapshot` 类型；
  同名不同形是文档/搜索的陷阱，理想名 `resource_counts`。
- `sequence: u64` 与其它 id 同型，理想是 `RecoverySequence` newtype；并明确**同一 sequence 重复调用
  必须幂等**（返回同一结果或 `AlreadyApplied`，不重复执行平台动作）。
- 错误：`SupervisorFfiError` 目前把平台细节折进 `Platform { detail }`。恢复动作天然有
  `NotSupported` / `SequenceMismatch` / `OwnerRetired` 三种可编程答案，理想是 typed variant；
  至少要在文档里承诺“future drop 不等于平台停止”，平台实现必须有界。
- 双胞胎一致性：Rust `PlatformOwnerSession` 与 foreign trait 是手写同步的，理想是加一条测试
  断言两边方法名集合一致，避免只改一边。

### 7.3 D1–D9：签署选择 vs 理想

| 项 | 已签 | 理想 | 今天差什么 |
|---|---|---|---|
| D1 | 各语言惯用名（JS `close` / Rust `shutdown`） | 同一：只在外语面暴露 `close`，并给一张跨语言名映射表进冻结清单 | 映射表尚未进 `freeze-inventory` |
| D2 | 按能力 pull，无 owner fan-in | 同一：每条 lane 有界 + 唯一终态 + 一个生命周期排空（B 的 `wait_event_reader_drained`） | 排空方法命名（7.2） |
| D3 | 显式 `timeoutMs`，无全局 deadline | 同一：每个阻塞调用都有上界与文档化默认值/最大值；超时是分类，不是“已停止” | 需要确认 JS pending 层没有无界 await |
| D4 | 冻结字段形状；`code` 只追加；`message` 仅展示 | 同一：`category` 闭集、`code` 开集（字符串）、平台细节独立字段；客户端只 switch category/code | 需要确认 `BlengFailureInfo.code` 是开集字符串而非枚举 |
| D5 | 缺省字段即该分支 | 同一：所有和类型在 wire 上都有显式判别；缺省 ≠ unknown；未知分支要么不可能，要么写明破坏性 | 需审计 optional-field union |
| D6 | `BlengPlatform = string` | 同一：platform 只是标签，行为分支看 capabilities；未知值合法 | 需审计是否有 `platform == "apple"` 式分支 |
| D7 | 允许 `begin*/wait/cancel` 之上的 async/await 派生层 | 同一契约、两个适配器：RN 已有 `pending.ts`；Tauri 目前只有 pull cursor，理想不是第二套设计，而是同一契约的 Tauri adapter（需要时再加） | Tauri 无该层（可接受，但要写明） |
| D8 | 0.x 不承诺兼容，直接破坏、重建产物 | 同一，但冻结后切换为 additive-only；`code` 只追加；artifact 带 contract version，过期产物拒绝 | 1.0 弃用策略尚未写 |
| D9 | 冻结包名与 `createBlengCentral()` | 同一：单一入口 + 明确的返回/关闭语义；native bundle id 留到发布 | npm scope/名称预留与导出面清单未固化 |

### 7.4 最小可落地集合（如果现在就想让冻结面更理想）

按“现在便宜、冻结后昂贵”排序：

1. `PendingOperation::cancel` 返回 typed `CancelOutcome`（改 1 个 trait、1 个 impl、host/daemon 映射与测试）；
2. `ForeignPlatformOwnerSession`：`resource_snapshot` → `resource_counts`、`wait_event_reader` →
   `wait_event_reader_drained`、`sequence` → `RecoverySequence`（同步改 Rust 双胞胎与所有实现者）；
3. 把 D1/D4/D9 的映射/开集/入口约束写进冻结清单（纯文档 + 一条守卫测试）。

这三步都会改快照，必须按本文第 8 节重新批准一次；不做也可以，冻结时按现状签署。

## 8. 签署块

**2026-11-29：用户批准按理想实施，已落地（本次改动，快照已随之更新）。**

- 变更 A：`bleng::PendingOperation::cancel` 返回 `CancelOutcome`（Requested / AlreadyTerminal /
  NotInFlight / NotCancellable / OwnerUnavailable），daemon 只把 `Requested` 记为 `cancelled: true`，
  正常否定不再写成 `cancel.failed`。Rust-only，仍不进 UniFFI。
- 变更 B：`wait_event_reader` → `wait_event_reader_drained`、`resource_snapshot` → `resource_counts`、
  `sequence` → `RecoverySequence`（`ForeignPlatformActionResult` 与 `ForeignRecoveryPlan` 同步），
  并写明恢复动作的幂等承诺。Rust twin、Swift/Kotlin 实现、consumer、RN native tests 全部更新。
- 快照：`bleng-rust`、`supervisor-{rust,kotlin,swift}` 已按评审动作更新；`snapshot-check` 3 + 6 全绿；
  freeze inventory 已重渲染。

验证：`cargo test --workspace`、`apple consumer-bleng-macos`、`ffi android-bleng-build`、
`react-native formal-host-{ios,android}-build`、`tauri::gate`、`just lint`、`pytest tools/tests` 全部通过。

**2026-11-29（续）：审计项 #1（FFI 取消结果）落地。** 具体形状：

- `bleng`：21 个 handle 的 `cancel()`、`BondOperation::cancel`、`Bleng::cancel_operation` 返回
  `Result<CancelOutcome, BlengError>`；`cancel_outcome(...)` 是唯一映射点（`Closed` → `OwnerUnavailable`）。
- `bleng-supervisor`：`ForeignCancelResult { Outcome { outcome } | Failed { failure } }`；
  `supervisor::cancel_result_from(...)` 是唯一映射点；所有 `cancel_result()` / `cancel_start_result()`
  与 `SupervisedScan::cancelStartResult` 都改用它。
- `bleng-host`：`cancel_start()` 返回 `Result<CancelOutcome, HostError>`。
- RN：`BlengReceipt.outcome?: BlengCancelOutcome`（`requested` | `alreadyTerminal` | `notInFlight` |
  `notCancellable` | `ownerUnavailable`），并导出 `wasCancelRequested(receipt)`；Nitro 重新生成。
- Tauri：`CancelView { outcome }`（协议 snake_case 标签，来自 `CancelOutcome::label()`）；
  dashboard 的 tauri 适配器由 `outcome === "requested"` 推导 daemon 的 `cancelled` 布尔。
- daemon wire：`cancelled` 布尔不变（D4/D5 既定）。

**2026-11-29（续）：取消语义下推到 canonical crate。** 用户追问“是否从上到下一直到 crates
层都得支持”，答案是：是的，否则上层仍要在四个地方重新分类。最终分层：

- `blehub`（唯一类型）：`CancelOutcome { Requested, AlreadyTerminal, NotInFlight, NotCancellable,
  OwnerUnavailable }` + `was_requested()` / `label()`；`BleBackend::cancel_operation` 和
  `BleHub::cancel_operation` 返回 `Result<CancelOutcome, CommandDispatchError>`；hub 已关闭时返回
  `Ok(OwnerUnavailable)` 而不是 `Closed`。`CommandDispatchError` 删除 `OperationNotFound` /
  `OperationAlreadyCompleted` / `OperationNotCancellable`（它们是答案，不是分发错误）。
- `bleng`：删除自己的 `CancelOutcome`，改为 `pub use blehub::CancelOutcome`；runtime 的
  `CancellationDecision` 在 actor 处变成 `CancellationStart::{Pending, Answered}`，回执频道与
  `handle_cancellation_result` 都携带 typed outcome，只有 `Requested` 才会撤回 waiter；
  `WaiterError` 与 `BlengError` 删除对应的三个答案变体。
- 平台后端：Apple `AppleOperationCancellation` 返回 `Decision::{requested, answered}`（不再 throw
  “不可取消”），Android `cancelOperation` 返回 `CancelOutcome` 且只在 `Requested` 时合成
  `Cancelled` terminal；两者仍未开始时才抛真错。
- 上层不受影响：supervisor / RN / Tauri / daemon 的回执形状已经就是 outcome。

本轮验证（同上全部重跑）：`cargo test --workspace`、`just ffi::android-build`（含
`ProductionUniFfiRuntimeContract`）、`ffi android-bleng-build`、`apple test`（37 Swift tests）、
`apple consumer-bleng-macos`、`react-native formal-host-{android,ios}-build`、tauri plugin 21 tests、
`pytest tools/test_api_snapshots.py`（32/1864）、三个快照检查 + freeze inventory。

**2026-11-29（审后加固）：**

- 标签改为 `strum::IntoStaticStr` 派生（`#[strum(serialize_all = "snake_case")]`），`label()` 只做
  `self.into()`；`blehub` 新增 `strum` 依赖（0.28，derive）。标签仍是 wire/log 契约，由
  `commands_tests` 的 `cancellation_outcome_labels_and_acceptance_are_one_stable_contract` 钉死。
- `bleng-host::InFlightOperation::cancel` 的失败类型从 `String` 改为 `HostError`（不再在宿主接缝丢类型）；
  daemon 的 `cancel.failed` 日志因此带 typed 错误。
- `dispatch_native_cancellation` 不再把 `Closed` 当故障去 `fault()`（关闭是答案，只有仍打开却够不到 hub 才是故障）。
- `BleBackend::cancel_operation` 与 `CommandProgress::is_complete` 的文档明确写下了“取消调用必须返回”：
  回执未决会保留 reservation 与其 public-event 作用域。
- 新增回归：`cancel_by_id_for_an_unknown_operation_is_not_in_flight_not_a_fault`、
  `link_loss_keeps_the_pending_native_cancel_receipt_answerable`。RN API 文档补了一句与 Tauri 的拼写对应关系。

## 9. 其他公共面审计（2026-11-29）

按同一套标准扫过九份快照。按严重度排序，**本次只记录，不擅自扩大改动面**：

| # | 面 | 现状 | 为什么不理想 | 建议 |
|---|---|---|---|---|
| 1 | 取消语义（FFI） | **已收敛（2026-11-29，含下推 canonical crate）**：`CancelOutcome` 唯一地在 `blehub` 定义；`BleBackend::cancel_operation` / `BleHub::cancel_operation` 返回 `Result<CancelOutcome, CommandDispatchError>`，三个“答案”变体已从 `CommandDispatchError` 删除；`bleng` runtime 同型作答、facade 再导出（`BlengError` 的对应三变体也已删除），不再有第四分分类；supervisor 的取消回执统一为 `ForeignCancelResult`（`Outcome` / `Failed` 两臂）；RN 的 `BlengReceipt.outcome`（camelCase 联合 + `wasCancelRequested`）与 Tauri 的 `CancelView.outcome`（协议 snake_case 标签）都已对齐；daemon wire 的 `cancelled` 布尔保持不变 | 已修：不再出现「同一事实 Rust 是答案、FFI 是 failure」 | 完成；后续只跟快照冻结走 |
| 2 | 超时类型 | supervisor 全部 `timeout_ms: f64`，`bleng` 是 `u64` | `f64` 是为 foreign 面（Kotlin Double / JS number）选的，且有 `normalize_timeout` 校验（finite、整数、1 ms–24 h）；不是缺陷，但跨层不一致 | 在冻结清单里写明映射与校验；若将来 foreign 面能安全用 `u64` 再统一 |
| 3 | lane 拉取命名 | `next_state` / `next_event` / `next_observation` / `next_adapter_observation` / `await_end` | **已定（2026-11-29）**：只有 `SupervisedAdapterObservation::next_snapshot` 名不副实（返回 `ForeignAdapterObservation`），已改名 `next_adapter_observation`；`await_end` 保留，因为它与 RN 的 `connection.awaitEnd` 逐字对齐，改名会动 RN 公共面而收益低 | lane→方法映射写进冻结清单（`scan_next` / `next_state` / `next_event` / `next_observation` / `next_adapter_observation` / `await_end`） |
| 4 | 恢复错误分类 | **已收敛（2026-11-29）**：`SupervisorFfiError` 新增 typed variants（`AlreadyActive`、`AlreadyStarted`、`ContextMismatch`、`MissingResource`、`ResourcesNotZero`、`StartupCleanup`、`RetirementCleanup`、`RecoveryNotPending`、`RecoveryNotPlatform`、`RecoveryTargetMissing`、`InvalidRecoveryTarget`、`RecoverySequenceMismatch`、`RecoveryRejected`），`Platform { detail }` 只留真正无法分类的原生/BLeng 失败；`RecoveryError` 加 `strum` 派生的 `label()`，`RecoveryRejected { reason, detail }` 的 `reason` 是稳定 snake_case 开集 code（符合 D4） | 已修：不再把恢复动作的可编程答案折成字符串 | 完成；先由 `ffi::types::supervisor_error_tests` 六个用例钉死映射，再随快照冻结 |
| 5 | `ForeignRecoveryLink` | 三个 id 都是 `String` | 对外是 wire 风格的不透明 id，无法防止与其它字符串混用 | 与协议保持一致即可；冻结清单注明「不透明、不可解析」 |
| 6 | 可选字段联合 | 大量 `BeginResult { handle: Option, failure: Option }` | 这是 D5 的既定编码（缺省即分支），不是缺陷 | 冻结时确认「严禁两个分支同时缺失/同时存在」的校验在 Rust 侧存在（已有） |
| 7 | 服务主次 | **已收敛（2026-11-29）**：`GattService.primary` 从 `Option<bool>` 改成 `bool`（`SupervisedGattService::primary() -> bool`）；两个平台契约对每个被发现服务都给答案（`isPrimary` / `SERVICE_TYPE_*`），`unknown` 只是让调用方多一个分支；RN 的 `BlengServiceKind` 因此收窄成 `'primary'`/`'secondary'` | 已修 | 完成：blehub/supervisor 快照、`bleng-protocol` 的 TS（`primary: boolean`）、Android builder、Apple、RN 文档四处一起改 |

结论：#1 已在本轮收敛完成（Rust / supervisor FFI / RN / Tauri 四个面同一个答案，daemon wire 不变）；
#3/#4/#7 已在 2026-11-29 按理想形状落地（改名 + typed 错误 + `primary: bool`），快照与
freeze inventory 已随改动一起重生成；#2/#5/#6 是已经自洽的取舍，只需写进冻结清单。

### 9.1 本轮（#3/#4/#7）的验证记录

每一行都用当前树重跑过（不是引用旧报告）：

| 命令 | 结果 |
|---|---|
| `cargo test --workspace` | 35 个测试二进制全绿（含新增 `ffi::types::supervisor_error_tests`） |
| `pixi run just lint` | `cargo clippy` 无 issue、`ruff` 通过、peripheral profiles 通过 |
| `pixi run just binding::snapshot-check` / `bleng-snapshot-check` | 3 + 6 份快照 verified |
| `pixi run python -m unittest tools.test_api_snapshots` | 32 tests OK |
| `pixi run just binding::freeze-inventory-check` | `freeze_inventory=fresh` |
| `pixi run just apple::consumer-bleng-macos` | `apple_bleng_artifact_consumer=passed` |
| `pixi run just ffi::android-backend-test` | `:library:testDebugUnitTest` + debug/release AAR，BUILD SUCCESSFUL |
| `pixi run just ffi::android-bleng-build` | AAR publish + static consumer build passed |
| `pixi run just react-native::formal-host-android-build` / `formal-host-ios-build` | 两端都编译通过（Swift/Kotlin 的 `when`/`switch` 因新增变体必须穷尽） |
| `pixi run just tauri::gate` | 全绿（含 22 个 plugin tests） |
| `pixi run just desktop::web-gate` | dashboard typecheck/tests/build 通过 |

### 9.2 顺带修掉的一个真实竞态（Tauri plugin）

`tauri::gate` 暴露出 `the_end_is_retained_for_a_window_that_missed_it` 约 1/3 概率失败
（`unknown_connection` 应答一个刚断开的 link）。根因不是测试不稳定，而是插件自己的状态机：
`disconnect` 命令在 host 确认后立刻把 link 从“live 集合”删掉，而记录 end 事实的 watcher 是另一个任务；
两者之间就存在「既不在 live、也还没 end」的窗口，`connection_end` 于是把它读成未知 link。
修法把两半并成一张表（`LinkRegistry` + `LinkPhase::{Live, Ending, Ended}`，一把锁）：
`disconnect` 只把 link 标成 `Ending`（于是 `status` 立刻不再列出它），end 事实到达时同一把锁里
转成 `Ended`。另修了 `end_notice()` 的注册顺序（`Notified` 未 `enable`/未轮询时
`notify_waiters` 唤不醒它，注释原先声称的保证并不成立），并加回归
`a_pull_right_after_disconnect_never_reads_the_link_as_unknown`（50 次成对操作）。
修后连续 8 次全绿，`tauri::gate` 再跑全绿。

已知后续（不阻塞）：RN workbench App（`tests/consumers/react-native-bleng/src/useManualScan.ts`）
的 action ledger 只有 `succeeded`/`failed` 两态，一个回答 `notCancellable` / `alreadyTerminal` 的
cancel 会记成 `succeeded`。当前没有任何场景会点到这种 cancel（真机 `cancellation` 场景的 cancel
都是 `requested`，账本文本因此不变），且它不会伪造 `gattRead=cancelled` —— 等待的终态才是证据。
若将来场景需要区分，建议给账本加第三态（`answered`）而不是把正常回答写成失败。
