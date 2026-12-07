# `tests/` — 下游消费者宿主、声明式场景、对端契约与硬件外设套件

[English](README.md) · [简体中文](README.zh-CN.md)

本目录划分为四个子目录，分别承担**消费者宿主（host）**、**双端声明式数据（data）**与**外设控制底座（harness）**三类职责：

| 子目录 | 类型 | 核心内容 | 读取与执行方 |
|---|---|---|---|
| [`consumers/`](consumers/README.zh-CN.md) | **宿主（Host）** | 仅消费公开包边界的自包含测试应用与套件（`react-native-bleng`、`flutter-bleng`、`tauri-bleng`、`desktop`、`packaged`） | 各框架离线门禁与真机托管 RF 门禁 |
| [`scenes/`](scenes/README.zh-CN.md) | **数据（Central 侧）** | 跨语言协调/回执规范（`spec/{handoffs,receipts}.json`）与声明式工作台场景计划（`*.json`） | Tauri 场景执行器、桌面 Playwright 运行器、三端移动进程内驱动器及计划校验守卫 |
| [`conformance/`](conformance/README.zh-CN.md) | **数据（Peripheral 侧）** | 外设 GATT Profile 定义（服务、特征、属性、初始值）与固件构建契约回执（`fixture-contracts/`） | `peripherals/`、`tools/rf/` 及桌面/移动真机射频配方 |
| [`peripherals/`](peripherals/README.zh-CN.md) | **外设底座（Harness）** | 独立 **nRF52840 Multifunction Fault v2** 固件工程、BTP 控制协议驱动及无硬件协议回归测试 | 真机 RF 场景宿主动作（发包、挂起/拒绝写请求、被动断链、恢复广播）与固件契约校验 |

> 注：生产级 Android AAR 与 Apple XCFramework/SwiftPM 打包描述文件位于 `crates/bleng-ffi/{android,apple}/`，不属于 `tests/`。

```mermaid
graph LR
    scenes["tests/scenes"]
    conformance["tests/conformance"]
    consumers["tests/consumers"]
    peripherals["tests/peripherals"]
    consumers -->|"执行 Central 场景"| scenes
    peripherals -->|"实现外设 GATT 配置"| conformance
    consumers -.->|"真实空中 RF 交互"| peripherals
```

## 为什么 `scenes/` 与 `conformance/` 严格分离

两者分别描述同一条蓝牙链路的**两端**：

- **`scenes/`（Central 视角）**：只描述手机 App 或桌面窗口执行哪些用户级操作，并通过置顶的机器可读节点（`run-status`、`action-ledger` 与标准控件 ID）断言状态，绝不耦合底层固件内部实现。
- **`conformance/`（Peripheral 视角）**：只描述测试外设暴露哪些 GATT 服务/特征、初始字节以及烧录镜像必须满足的构建契约，绝不提及任何前端控件名称。

将两端解耦后，「App 的状态机与 UI 投影是否正确」与「外设固件是否提供了预期的 GATT 拓扑及故障注入能力」可以各自独立演进和校验。
