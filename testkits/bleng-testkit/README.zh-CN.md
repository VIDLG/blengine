# `bleng-testkit` — `bleng-core` 契约测试替身与一致性探针

[English](README.md) · [简体中文](README.zh-CN.md)

`bleng-testkit` 由两个职责互补的部分组成，专供核心引擎与守护进程的 `[dev-dependencies]` 测试使用：

| 组成部分 | 本质 | 适用场景 |
|---|---|---|
| [`in-memory`](../../backends/in-memory/README.zh-CN.md)（在此重导出） | **确定性内存模拟电台**：提供一个完整可交互的虚拟外设以及 4 个专用边界故障外设（阻塞连接、拒绝连接、被动断链、多连接过滤） | 需要在无硬件环境下端到端跑通真实 `Bleng` 引擎、守护进程或离线 UI 场景 |
| `ScenarioBackend` + `BackendConformanceTracker` | **脚本化契约探针**：按预编排的 `EventScenario` 精确喂入底层回调、记录引擎发出的每一条命令，并自动断言后端契约不变量 | 需要精确验证 `crates/bleng` 内部的超时竞态、单消费者回执、二次拉取拒绝与关停排空语义 |

## 关键事实与边界

- **模拟外设参数速查**：平台标识 `Platform::Test`；默认外设 ID `1`（`FakePeripheral`，服务 `fff0`，特征 `fff1` 支持读/写/通知及 CCCD `2902`）；外设 `98` 专门挂起连接以验证取消操作；外设 `99` 在建链确认后立即触发被动断链；外设 `96` 直接返回连接失败。
- **后端装配**：测试可通过 `Bleng::open(backend, init_timeout).await` 或守护进程的 `serve::OwnerSource::backend(backend, label)` 注入后端。桌面 CLI 启用 `bleng/in-memory-backend`，`--backend fake` 选择 `BackendChoice::InMemory`。Tauri 快速入门示例默认启用插件的 `dev-fake-backend`。
- **生产零泄漏保证**：所有库层仅在 `[dev-dependencies]` 中依赖本 crate，由 `tools/tests/test_layering.py` 自动扫描 Cargo 依赖图强制守护。
- **非射频证据**：通过本 crate 驱动的任何测试仅证明引擎调度与管道逻辑正确，不构成真实蓝牙硬件或系统协议栈证据。
