# ABI 冻结评审记录

**ABI 尚未冻结。** 下表记录评审时的取舍。冻结前还须核对当前接口、同一候选的证据和人工批准。历史决定不自动覆盖后续新增的方法或变更。

## 评审范围

- `crates/bleng-ffi` 的唯一镜像包含 `bleng_core` 和 `bleng_ffi` 两个 UniFFI 组件。六份 [API 快照](../../../api-snapshots/)记录两组件在 Rust、Kotlin 和 Swift 上的形状。
- React Native 的公开入口为 `@blengine/react-native-bleng` 的 `createBlengCentral()`，原生桥为 `NativeBlengBridge`。见 [TypeScript 公共入口](../../../integrations/react-native-bleng/src/index.ts)。
- Tauri 和 Flutter 的对应能力由 `binding::api-parity` 和 `test::facade-contract` 检查。各自的句柄、传输和平台限制以对应的 [Tauri API](../../../integrations/tauri-plugin-bleng/API.zh.md) 和 [Flutter API](../../../integrations/flutter-bleng/API.zh.md) 为准。
- 测试工作台、夹具协议、租约及运行证据独立维护。版本取自 [VERSION](../../../VERSION)。

## 已签署的决定（2026-11-24）

| 项 | 决定 |
|---|---|
| D1 | 按推荐：各语言保留本地惯用名（JS `close()` / Rust `shutdown()`） |
| D2 | 按推荐：按能力 pull（`scan.nextEvent` / `connection.awaitEnd` / `notifications.nextEvent`），不加 owner 级 fan-in |
| D3 | 按推荐：显式 `timeoutMs` 参数，不引入全局 deadline 对象 |
| D4 | 按推荐：冻结字段形状；`code` 只允许追加；`message` 仅展示 |
| D5 | 按推荐：缺省字段即该分支 |
| D6 | 后续历史注记（2026-12）列出了封闭联合 `BlengPlatform = 'apple' \| 'android' \| 'inMemory'`。与实现的差异见下方 D6 复核项。 |
| D7 | **改**：`begin*` + `wait` + `cancel` 仍是唯一提交原语；**允许在其上加一层可移植 async/await 便捷接口**，该层内部只调用这三个原语，不新增提交语义。promise-only / callback 风格仍不新增 |
| D8 | **改**：当前处于开发阶段，**不承诺版本兼容性**；0.x 期间允许直接破坏形状，重建产物即可，不设弃用期 |
| D9 | 按推荐：冻结包名与 `createBlengCentral()`；native 标识（bundle id / package 名）留到真正对外发布时再核对 |


## 当前实现和冻结前复核项

- **D2**　发现结果与数据库有效性分别观察。`session.awaitInvalidated()` 和 Tauri 的 `awaitGattInvalidated` 支持重复等待，无需拉取通知。连接终态仍独立保留。
- **D4 和 D5**　按 `domain` 与完整 `code` 区分失败。`bleng.timeout` 表示本次等待超时，`bleng.operation.timeout` 表示操作已经失败。可选字段按具体类型解释，例如 `BlengEnd.failure?`。取消回执见 [bleng_core::CancelOutcome](../../../crates/bleng-core/src/contract/types.rs)，取消请求与操作终态分别结算。
- **D6**　历史记录写作三个固定平台值。当前 [BlengPlatform](../../../integrations/react-native-bleng/src/types/BlengFailure.ts) 接受已知诊断字面量和前向兼容字符串，见[生成清单](abi-freeze-inventory.md)。冻结前须确认这一差异。诊断名不决定后端可用性。
- **D7**　[operation.ts](../../../integrations/react-native-bleng/src/operation.ts) 在 `begin*`、`wait`、`cancel` 上实现 `run`。丢弃 Promise 不触发原生取消。实际导出以生成清单为准。
- **D8 和 D9**　开发阶段的决定与正式冻结后的变更流程分别评审。包版本和可发布状态以各自清单为准。

## 证据与准出

执行 `pixi run just binding::snapshot-check binding::freeze-inventory-check` 核对当前形状。按[闭环手册](abi-freeze-closed-loop-runbook.md)复核同一候选的设备、二进制和消费者证据。保留[历史窗口报告](../../testing/reports/2026-11/2026-11-24-background-dwell-window.md)的原始范围。最终状态按[架构计划](../../../.plan/PLAN.md)和[就绪度清单](abi-freeze-readiness.md)判定。
