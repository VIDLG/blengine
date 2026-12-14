# `tests/` — 下游消费者宿主、声明式场景、对端契约与硬件外设套件

[English](README.md) · [简体中文](README.zh-CN.md)

本目录划分为四个子目录，分别承担**消费者宿主（host）**、**双端声明式数据（data）**与**外设控制底座（harness）**三类职责：

| 子目录 | 类型 | 核心内容 | 读取与执行方 |
|---|---|---|---|
| [`consumers/`](consumers/README.zh-CN.md) | **宿主（Host）** | 仅消费公开包边界的自包含测试应用与套件（`react-native-bleng`、`flutter-bleng`、`tauri-bleng`、`desktop`、`packaged`） | 各框架离线门禁与真机托管 RF 门禁 |
| [`scenes/`](scenes/README.zh-CN.md) | **数据（Central 侧）** | 跨语言协调/回执规范（`spec/{handoffs,receipts}.json`）与声明式工作台场景计划（`*.json`） | Tauri 场景执行器、桌面 Playwright 运行器、三端移动进程内驱动器及计划校验守卫 |
| [`conformance/`](conformance/README.zh-CN.md) | **历史外设数据** | 早期外设 profile 与构建契约 | 离线契约测试与证据复核 |
| [`peripherals/`](peripherals/README.zh-CN.md) | **外设底座（Harness）** | **nRF52840 Multifunction Fault v2** 镜像声明和运行配置、直接 BTP 会话控制及无硬件协议回归测试 | 真机 RF 场景宿主动作（发包、挂起/拒绝写请求、被动断链、恢复广播）与固件契约校验 |

> 注：生产级 Android AAR 与 Apple XCFramework/SwiftPM 打包描述文件位于 `crates/bleng-ffi/{android,apple}/`，不属于 `tests/`。

```mermaid
graph LR
    scenes["tests/scenes"]
    conformance["tests/conformance"]
    consumers["tests/consumers"]
    peripherals["tests/peripherals"]
    consumers -->|"执行 Central 场景"| scenes
    peripherals -->|"校验早期外设配置"| conformance
    consumers -.->|"真实空中 RF 交互"| peripherals
```

当前 DK-A 和 DK-B 的服务、特征与初始值由[固件 profile 与契约](peripherals/nrf52840/firmware/)定义。[场景计划](scenes/README.zh-CN.md)定义 Central 侧的操作与断言。两者独立校验。
