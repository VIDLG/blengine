# `testkits/` — 测试替身与契约探针层

[English](README.md) · [简体中文](README.zh-CN.md)

**testkit** 是跨多个 Rust crate 和适配器共享的测试支撑层（脚本化假后端、确定性夹具与契约一致性探针）。单独设立这一层是为了保持依赖图诚实清晰：它既不是生产库（`crates/`），也不是框架适配器（`integrations/`），更不是端到端测试宿主（`tests/`）。

| 模块 | 核心内容 | 允许的消费方式 |
|---|---|---|
| [`bleng-testkit`](bleng-testkit/README.zh-CN.md) | 脚本化后端 `ScenarioBackend`、后端契约一致性检查器 `BackendConformanceTracker`，以及对 `backends/in-memory` 模拟电台的重导出 | 核心库仅限在 **`[dev-dependencies]`** 中引用 |
| [`facade-contract.json`](facade-contract.json) | 超时、MTU、失败与取消回执的共用测试样例 | 仅限 RN、Flutter 和 Tauri 公开接口测试（`pixi run just test::facade-contract`） |

## 由 `test_layering.py` 强制执行的分层规则

1. **任何包层不得伸入 `tests/`**：`crates/`、`backends/`、`integrations/` 与 `frontends/` 严禁依赖 `tests/`；跨 crate 复用的测试替身统一放在本目录。
2. **生产构建零污染**：核心库只能在 `[dev-dependencies]` 中引入 `bleng-testkit`，保证任何正式产物的 `cargo build` 都不会编译或链接测试替身。唯一例外是永不发布的示例程序（`examples/*`）与显式默认关闭的开发开关（如 `dev-fake-backend`）。
3. **严格向下依赖**：`testkits/*` 只允许依赖 `crates/`、`backends/in-memory` 及同级 testkit，绝不知晓上层传输协议、UI 或宿主应用。

## 证据边界声明

`testkits/` 完全在无硬件环境下运行。通过基于 `bleng-testkit` 的测试能够证明命令派发、并发串行化、超时取消与有界流投递逻辑正确，但**绝不构成真实蓝牙控制器、操作系统协议栈或空中射频（RF）证据**。
