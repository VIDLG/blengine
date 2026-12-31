# 候选测试报告账本（`docs/testing/reports/`）

[English](README.md) · [简体中文](README.zh-CN.md)

本目录是按月份（`YYYY-MM/`）归档的带日期实测证据账本。每篇报告忠实记录单次验证或审查节点的候选产物哈希、宿主机/测试手机/nRF52840 外设上下文、实测结果、失败根因、资源清理状态以及尚未覆盖的边界。

## 目录组织规则

- `2026-08/` 至 `2027-01/`：按月分桶存放 `YYYY-MM-DD-<topic>.md` 报告。
- **历史不可篡改原则**：已归档报告固定反映当次候选的真实结果，绝不为了“让旧记录看起来全绿”而事后改写。后续新候选通过后应新增一篇带新日期的报告予以替代说明，同时保留历史失败记录作为回归溯源依据。

## 阅读与使用守则

- [0.6.0 真机 MCP 候选](2027-01/2027-01-01-mcp-native.zh-CN.md)：`ble_*`、线协议 v13、DSH 真机 DK-A，以及单独授权的写入和订阅验证。

- [0.6.0 桌面产品归档](2027-01/2027-01-01-desktop-cli.zh-CN.md)：解压后的 CLI、DSH 插件、Rust 客户端和限定服务的 Apple BLE 冒烟。

- [0.6.0 本地发布候选](2026-12/2026-12-31-0.6.0-candidate.zh-CN.md) · [六组完整会话摘要](2026-12/2026-12-31-0.6.0-candidate.json)。使用 nrfix 0.4.0 宿主重新实测，另经 Rust MCP 复验。

- [2026-12-31 工作台与 DK 实测](2026-12/2026-12-31-workbench-rf.zh-CN.md) · [六个 full 批次摘要](2026-12/2026-12-31-workbench-rf.json)。保留首次失败、iOS 续传限制与 MCP 复验结果。

- 架构规范与阶段准出条件请以 [`.plan/PLAN.md`](../../../.plan/PLAN.md) 为准。
- 日常开发边界与最新证据导航请查阅 [`AGENTS.md`](../../../AGENTS.md)。
- 测试命令与分层职责请查阅 [`../README.zh-CN.md`](../README.zh-CN.md)。
- 2026-12-20 桌面 native fixture 报告见[桌面 native 迁移报告](2026-12/2026-12-20-managed-desktop-native.md)；已覆盖 Apple workbench 写入/CCC 拒绝、被动断链/END_LINK 和双板场景，其他桌面长测仍单独核销。
- [2026-12-21 native peer-loss 报告](2026-12/2026-12-21-native-desktop-peer-loss.zh-CN.md)记录了 Rust DK A/B 的最新 `GAP_DISCONNECT` 实机证据、Central 未请求断链、survivor 读回和资源零清理。
- 当前六宿主 quick/full 耗时和可独立复验索引见 [2026-12-20 受管矩阵提速报告](2026-12/2026-12-20-managed-speed.md)、[quick 索引](2026-12/2026-12-20-managed-quick.json)和[full 索引](2026-12/2026-12-20-managed-speed.json)。
- 报告中的 `passed`、`failed`、`blocked`、`pending` 与 `unverified` 仅对当次记录的构建产物、设备、固件和会话有效，不得跨产物或跨平台外推为“已通过发布/冻结门禁”。
