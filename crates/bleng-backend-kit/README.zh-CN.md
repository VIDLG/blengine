# `bleng-backend-kit` — L0 跨平台后端共享基础设施

[English](README.md) · [简体中文](README.zh-CN.md)

供 [`backends/apple`](../../backends/apple/README.zh-CN.md) 与 [`backends/android`](../../backends/android/README.zh-CN.md) 共同复用的纯 Rust 机械原语库，零操作系统蓝牙 SDK 依赖。

| 模块 | 核心职责 |
|---|---|
| `lane` | 单连接串行化操作队列 `OperationLane` 与排队期操作取消记账 |
| `notifications` | 根据活跃订阅及待完成的 I/O 校验特征读取与订阅变更，选择通知模式并识别 CCCD |
| `lease` | `ProcessLease`：保证单进程内同一时刻仅允许存在一个原生蓝牙控制器 Owner |
| `scan` | 规范广播过滤谓词（`ScanOptions` 服务 UUID、名称前缀/精确名、最小 RSSI、厂商数据等匹配） |
| `shared` | `Shared<State>` 互斥锁包装器：在锁内收集 `BleEvent`，释放锁后再投递给外部，杜绝回调重入死锁 |
| `timer` | 支持即时撤防（immediate-disarm）的硬件 I/O 看门狗槽位 `WatchdogSlot` 与后台截止时间线程 |
