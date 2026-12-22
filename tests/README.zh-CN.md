# `tests/` — 下游消费者宿主、声明式场景、对端契约与硬件外设套件

[English](README.md) · [简体中文](README.zh-CN.md)

本目录划分为五个子目录，分别承担**消费者宿主（Host）**、**第一层直连 Rust RF 套件**、**双端声明式数据（Data）**与**第二层外设底座（Harness）**四类职责：

| 子目录 | 类型 | 核心内容 | 读取与执行方 |
|---|---|---|---|
| [`consumers/`](consumers/README.zh-CN.md) | **宿主（Host）** | 仅消费公开包边界的自包含测试应用与套件（`react-native-bleng`、`flutter-bleng`、`tauri-bleng`、`desktop`、`packaged`） | 各框架离线门禁与真机托管 RF 门禁 |
| [`rf-rust/`](rf-rust/) | **第一层 Rust RF 套件** | 直连 `bleng::Bleng` 的原生 Rust RF 测试（`bleng-rf-rust`）：18 个 `FakeBackend` 离线契约场景 + 21 个 macOS CoreBluetooth + nRF52840 真机场景（单轨 `nrfix gatt`） | `just test::rf-rust`、`just test::rf-rust-apple` |
| [`scenes/`](scenes/README.zh-CN.md) | **数据（Central 侧）** | 跨语言协调/回执规范（`spec/{handoffs,receipts}.json`）与声明式工作台场景计划（`*.json`） | Tauri 场景执行器、桌面 Playwright 运行器、三端移动进程内驱动器及计划校验守卫 |
| [`conformance/`](conformance/README.zh-CN.md) | **历史外设数据** | 早期外设 profile 与构建契约 | 离线契约测试与证据复核 |
| [`peripherals/`](peripherals/README.zh-CN.md) | **第二层外设底座（Harness）** | **nRF52840 Multifunction Fault v2** 冻结 Profile、固定 `nrfix` wheel、双板就绪与清单检查及无硬件回归测试 | 第二层 Python 编排器（`tools/rf/`、`tools/desktop/`） |

> 注：生产级 Android AAR 与 Apple XCFramework/SwiftPM 打包描述文件位于 `crates/bleng-ffi/{android,apple}/`，不属于 `tests/`。

```mermaid
graph LR
    scenes["tests/scenes"]
    conformance["tests/conformance"]
    consumers["tests/consumers"]
    rfrust["tests/rf-rust"]
    peripherals["tests/peripherals"]
    consumers -->|"执行 Central 场景"| scenes
    rfrust -->|"读取冻结 Profile"| peripherals
    peripherals -->|"校验早期外设配置"| conformance
    consumers -.->|"真实空中 RF 交互"| peripherals
```

当前 DK-A 和 DK-B 的服务、特征与初始值由[固件 profile 与契约](peripherals/nrf52840/firmware/)定义。[场景计划](scenes/README.zh-CN.md)定义 Central 侧的操作与断言。两者独立校验。
