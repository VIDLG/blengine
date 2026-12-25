# BLEngine 文档中心

[English](README.md) · [简体中文](README.zh-CN.md)

本目录按文档职责分层组织。全仓唯一获批的总体架构蓝图与阶段准出条件位于根目录 [`.plan/PLAN.md`](../.plan/PLAN.md)，本目录中的文档用于支撑、解释与归档验证证据，不另立第二套计划。

## 目录分区

- [`architecture/`](architecture/README.zh-CN.md)：长期稳定的架构说明，记录跨版本的模块所有权、分层边界与恢复策略演进背景。
- [`research/`](research/README.zh-CN.md)：专题设计研究、ABI 冻结清单与审查材料、跨端集成边界对比及关键技术决策记录。
- [`testing/`](testing/README.zh-CN.md)：当前维护的测试执行操作手册，覆盖确定性单测、桌面/Tauri、Apple、Android 及三端（RN / Flutter / Tauri）移动真机场景运行规范。
- [`testing/reports/`](testing/reports/README.zh-CN.md)：按月份（`YYYY-MM/`）归档的带日期候选实测报告账本，忠实记录单次运行的构建哈希、硬件环境、通过项、失败根因与清理状态。
- [`platform-api-reference/`](platform-api-reference/README.zh-CN.md)：通过脚本自动抓取并锁定哈希的官方系统蓝牙 API 参考快照（Apple CoreBluetooth、Android Framework、Windows WinRT、Linux BlueZ），作为底层语义设计的事实依据。

## 常用入口速查

- 总体架构与阶段准出权威：[`.plan/PLAN.md`](../.plan/PLAN.md)
- 工程协作规则与证据导航：[`AGENTS.md`](../AGENTS.md)
- [维护者手册](architecture/README.zh-CN.md) · [跟踪一次读取](architecture/read-path.zh-CN.md) · [修改与排障](architecture/maintenance.zh-CN.md)
- 早期 `Bleng` 运行时走读记录：[`research/bleng/bleng-runtime-review-tutorial-2026-10-30.zh-CN.md`](research/bleng/bleng-runtime-review-tutorial-2026-10-30.zh-CN.md)
- ABI 冻结就绪度与闭环手册：[`research/abi-freeze/abi-freeze-readiness.md`](research/abi-freeze/abi-freeze-readiness.md)、[`research/abi-freeze/abi-freeze-closed-loop-runbook.md`](research/abi-freeze/abi-freeze-closed-loop-runbook.md)
- 发版要求与流程：[`research/integrations/packaging.md` §6](research/integrations/packaging.md#6-发版要求与流程)
- Flutter 集成架构与评估：[`research/integrations/flutter-integration-assessment.md`](research/integrations/flutter-integration-assessment.md)
- 测试执行总指南：[`testing/README.zh-CN.md`](testing/README.zh-CN.md)
- 候选实测报告规范：[`testing/reports/README.zh-CN.md`](testing/reports/README.zh-CN.md)
