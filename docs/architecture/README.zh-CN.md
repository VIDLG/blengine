# 长期架构文档（`docs/architecture/`）

[English](README.md) · [简体中文](README.zh-CN.md)

本目录存放长期稳定的核心架构说明，用于阐述跨版本演进的模块所有权、分层边界、生命周期与恢复机制，而非单次候选实测日志或阶段性调研对比。

当前生效的四层架构（`bleng-core` / `bleng-backend-kit` → `backends/*` → `bleng` → `bleng-ffi` / `bleng-wire` / `bleng-server` / `integrations/*`）、公共契约与阶段准出条件统一以 [`.plan/PLAN.md`](../../.plan/PLAN.md) 与 [`AGENTS.md`](../../AGENTS.md) 为权威来源。

## 文档列表

- [`bleng-recovery.md`](bleng-recovery.md)：历史恢复机制设计推演（针对四层整合前的 `bleng-supervisor` / Nitro 阶段撰写；现已被 [`.plan/PLAN.md`](../../.plan/PLAN.md) 中统一的四层 `crates/bleng` + `ubrn` / `uniffi-dart` + 纯 Rust 后端架构取代，保留作为历史背景参照）。

单次候选运行记录请查阅 [`../testing/reports/`](../testing/reports/README.zh-CN.md)，专题设计研究与技术决策请查阅 [`../research/`](../research/README.zh-CN.md)。
