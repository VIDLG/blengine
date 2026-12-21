# 专题研究与设计决策（`docs/research/`）

[English](README.md) · [简体中文](README.zh-CN.md)

本目录归档项目推进过程中的深度技术调研、ABI 冻结审查清单、跨端集成边界设计与关键实现决策。所有研究文档均服务于 [`.plan/PLAN.md`](../../.plan/PLAN.md)，不单独构成越过主计划的第二套架构标准或发布门禁。

接手项目请先读[维护者手册](../architecture/README.zh-CN.md)。早期调研保留当时的符号名。当前由 `bleng-core` 定义契约，`BackendGate` 负责同步准入，`Bleng` 持有运行时，`ObservationRouter` 路由事件。原生句柄归后端所有。固件标识、广播名和读回字节属于夹具协议。

## 主题分区

- [`abi-freeze/`](abi-freeze/)：由 `api-snapshots/` 自动生成的人可读 ABI 冻结清单、冻结评审材料、就绪度检查表与单候选全闭环运行手册（Runbook）。
- [`bleng/`](bleng/)：`crates/bleng` 运行时核心机制——Actor/Reservation 并发模型、等待者唤醒、清理所有权、扫描预约、操作取消、原生队列对账及中文代码走读教程。
- [`cross-cutting/`](cross-cutting/)：跨层级议题，涵盖后端与 FFI 接缝、分层测试职责划分、并发竞态推演、真机进程身份校验、声明式场景计划与桌面端取消机制。
- [`integrations/`](integrations/)：跨端包形态设计、包命名规范、预编译原生分发通道、React Native / Flutter / Tauri 适配器边界与 FFI 生命周期并发安全。
- [`peripheral/`](peripheral/)：独立 nRF52840 Multifunction Fault v2 固件契约、BTP 控制隔离与测试外设所有权。
- [`platform/`](platform/)：跨平台抽象与兼容性策略、规范命令/事件契约、CoreBluetooth 状态恢复评估、纯 Rust Android 后端选型及行业库对比分析。
- [`react-native/`](react-native/)：`ubrn` JSI 桥接架构、iOS 批量场景会话、宿主工具链架构、有界扫描契约、异步操作层（`BlengOperation` / `run`）、TypeDoc 文档站点与[竞品 side-by-side 代码 cookbook](react-native/api-competitor-cookbook.zh-CN.md)。

单次实测的通过/失败数据与环境边界统一记录在 [`../testing/reports/`](../testing/reports/README.zh-CN.md)，当前活跃文档入口也可参见 [`AGENTS.md`](../../AGENTS.md)。
