# `tests/scenes` — 跨链路共享声明式场景计划与协调规范库

[English](README.md) · [简体中文](README.zh-CN.md)

本目录存放与具体运行载体解耦的**声明式 Central 侧场景数据**，包含两部分：

1. **跨语言协调与回执规范（`spec/{handoffs,receipts}.json`）**：作为 Python 宿主工具（`tools/scenes/`）、Tauri Rust 场景执行器（编译期 `include_str!`）、React Native 与 Flutter 进程内场景运行器的唯一真源（由 `test_handoff_vocabulary.py` 与 `test_receipt_vocabulary.py` 强制禁止硬编码字面量）。
2. **工作台静态场景计划（`*.json`）**：供桌面 Tauri WebView（`tauri::scenes` / `tauri::scenes-radio` / `tauri::apple-native-basic-scenes`）与桌面 Playwright Chrome 套件（`desktop::desktop-e2e`）共同执行，并由 `tools/tests/tauri/test_scene_plans.py` 自动扫描 `frontends/dashboard` 源码确保每个 `data-testid` 真实存在。
   > 注：移动端（React Native / Flutter / Tauri Mobile）的 18 个参数化真机 RF 场景计划由 `tools/rf/plans.py` 基于 [`frontends/scene-contract/`](../../frontends/scene-contract/README.zh-CN.md) 动态生成并经同一套 `spec/` 回执协议执行。

## 双端场景中途协同机制：门控（Gate） vs 带确认指令（Acked Imperative）

```mermaid
sequenceDiagram
    participant Plan as 客户端场景执行器
    participant IPC as 协调文件目录
    participant Peer as 宿主机 NrfixGattController (nRF52840)

    Note over Plan,Peer: 1. 状态门控 (acked = false)
    Plan->>IPC: 写入 subscription-enabled
    IPC-->>Peer: 观察到客户端已订阅 -> 触发硬件发包

    Note over Plan,Peer: 2. 带确认指令 (acked = true)
    Plan->>IPC: 写入 resume
    IPC-->>Peer: 命令开发板恢复广播
    Peer->>IPC: 写入 resume-applied
    IPC-->>Plan: 收到完成确认 -> 场景继续下一步
```

| 类型 | 典型标记（`spec/handoffs.json`） | `acked` | 协作语义 |
|---|---|---|---|
| **状态门控（Gate）** | `subscription-enabled`、`subscription-disabled`、`connected` | `false` | 宣告客户端已到达某确定状态，无需阻塞等待确认，供宿主机外设监听后触发后续动作 |
| **宿主机指令（Imperative）** | `publish`、`hold-*`、`drop`、`withdraw`、`resume`、`background`、`activate` | `true` | 要求宿主机立即完成外设或应用生命周期同步，客户端必须等到对应确认回执落盘后方可继续执行 |

## 核心命名与语义规则

- **`radio-*` 前缀区分硬件依赖**：带 `radio-*` 前缀的计划必须运行在真实蓝牙控制器与物理 nRF52840 外设上（严禁出现 `FakePeripheral` 等虚拟名称）；其余计划全部基于无硬件 `in-memory` 模拟后端运行。
- **精简六步原语**：`wait`、`tap`、`type`、`read`、`sleep`、`handoff`——无隐式循环语法（`recovery-ten.json` 等多轮恢复场景显式展开每轮步骤并等待单调递增计数器 `link-ends`，防止误匹配上一轮残留状态）。
- **场景策略留在计划与目录行中**：场景策略写在计划数据和 [`tools/scenes/catalog.py`](../../tools/scenes/catalog.py) 对应行里；`plan_schema.py` 与各驱动等通用 helper 保持与具体场景无关。
