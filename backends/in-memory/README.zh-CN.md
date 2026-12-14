# `bleng-backend-in-memory` — 无硬件确定性内存模拟电台

[English](README.md) · [简体中文](README.zh-CN.md)

本 crate 解决一个纯粹的工程问题：**“在没有任何蓝牙硬件的环境里提供一个完整实现 `bleng_core::BleBackend` 的确定性后端。”** 它模拟了一个标准可交互外设（`FakePeripheral`）以及若干专门用于触发边界故障的外设（挂起连接以测试取消、拒绝连接、建链后立即被动断链），完整支持适配器电源状态、配对/解绑、GATT 服务发现、特征与 CCCD（`0x2902`）读写、通知推送以及 `connected` / `bonded` 设备清点。

```mermaid
flowchart TD
    Prov["bleng::provider (InMemory)"] --> Fake["FakeBackend (environment.rs)"]
    TK["testkits/bleng-testkit"] -->|"重导出"| Fake
    Fake -->|"完整实现"| Trait["bleng_core::BleBackend"]
```

同一会话内，挂起的读取在取消或断连前阻止变更该特征的订阅。默认 `FakeBackend` 在订阅生效期间允许写入，拒绝读取。用 `FakeBackend::with_value_callbacks(ValueCallbackMode::IndependentSnapshots)` 可验证同一特征的独立读取与通知。冲突、重复启用或停用与当前订阅不匹配的目标均返回 `InvalidState`，不产生事件，也不改变 CCCD。订阅变更同步完成，成功停用后即可恢复读取。

## 为什么独立成后端 crate 且默认关闭

`FakeBackend` 走标准 `BleBackend` 派发与事件回流边界，不走任何内部捷径；同时它在 `bleng::provider` 中受默认关闭的 `in-memory-backend` feature 门控，确保正式移动/生产构建绝不会意外打入模拟电台代码。

## 证据边界

本模块不接触任何真实无线电或系统蓝牙栈，仅用于验证引擎流水线、协议编解码与前端 UI 状态流转，**永远不作为真实射频（RF）或平台兼容性证据**。
