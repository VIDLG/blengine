# `frontends/scene-contract` — 跨框架统一自动化场景契约

[English](README.md) · [简体中文](README.zh-CN.md)

供各跨平台真机射频工作台共享的框架无关 TypeScript 机器表面词表与编码器，使同一套声明式 18 场景计划（`tools/rf/plans.py`）能够以完全一致的语义驱动 React Native、Tauri 与 Flutter：

| 文件 | 核心职责 |
|---|---|
| `scanView.ts`、`scanControls.ts`、`scanResults.ts` | RN 和 Tauri 共用的纯状态投影与控件判定。句柄、异步提交、取消和 owner 退役仍由各宿主处理。 |
| `ids.ts` | 置顶机器表面控件与状态节点的权威 ID 词表（如 `run-status`、`action-ledger`、`start-scan`、`connect-peripheral` 等），由 `tools/tests/rf/test_workbench_ids.py` 自动与 Python 驱动及 Flutter `WorkbenchIds` 做逐项一致性校验。 |
| `runStatus.ts` | 单节点 `key=value;...` 标量状态投影编码器，严格对齐宿主侧解析器 `tools/rf/run_status.py`。 |
| `actionLedger.ts` | 有界动作账本（首行 `omitted=<n>` + 逐行 `序号|动作|结果|详情`）编码器，严格对齐 `tools/rf/action_ledger.py`。 |
| `scanFilter.ts` | 128 位规范 UUID 过滤解析、十六进制字节格式化、CCCD/CUD 常量与统一失败文本拼装。 |
| `gattProjection.ts` | 已发现 GATT 特征按声明 UUID 的唯一性解析（`none` / `invalid` / `ambiguous` / `one`）与属性列表投影。 |
