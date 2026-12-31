# `frontends/` — 共享前端面板与跨框架场景契约

[English](README.md) · [简体中文](README.zh-CN.md)

本目录存放供多个宿主复用的前端界面与自动化场景契约原语。按照分层规则（由 `tools/tests/test_layering.py` 强制校验），`frontends/` 仅允许依赖 `crates/` 与 `integrations/`，**绝不反向依赖** `examples/` 或 `tests/consumers/`。

| 子目录 | 角色与消费方 |
| --- | --- |
| [`workbench-ui/`](workbench-ui/README.zh-CN.md) | RN 示例、RN 正式宿主与 Dashboard 共用的 React Strict DOM 控件和视图。权限、资源所有权与传输仍归各宿主。 |
| [`dashboard/`](dashboard/README.zh-CN.md) | 基于 React 19 + TypeScript + Astryx/StyleX 构建的 BLE 工作台前端。编译产物 `dashboard/dist/` 同时被桌面守护进程（[`examples/desktop/cli`](../examples/desktop/README.zh-CN.md)）和 Tauri 自动化工作台（[`tests/consumers/tauri-bleng`](../tests/consumers/tauri-bleng/README.zh-CN.md)）嵌入复用。 |
| [`scene-contract/`](scene-contract/README.zh-CN.md) | 跨框架统一的自动化测试机器表面契约：定义标准控件测试 ID（`ids.ts`）、单节点状态投影编码（`runStatus.ts`）、动作账本格式（`actionLedger.ts`）、UUID/Hex 解析（`scanFilter.ts`）与 GATT 特征匹配投影（`gattProjection.ts`）。React Native 与 Tauri 直接导入该模块，Flutter 工作台通过 `test_workbench_ids.py` 与其保持逐项机械对齐。 |

最小快速开始示例（如 `examples/tauri-quickstart/ui/`、`examples/react-native-bleng-quickstart/`、`examples/flutter-bleng-quickstart/`）刻意保留各自独立精简的示例代码，不嵌入 `frontends/dashboard`，避免示例读者被自动化测试脚手架干扰。

```mermaid
flowchart TD
    subgraph Hosts["下游宿主 (examples/ 与 tests/consumers/)"]
        CLI["bleng-desktop serve"]
        TW["Tauri 自动化工作台"]
        RNW["RN 正式测试宿主"]
        FLW["Flutter 测试工作台"]
    end

    subgraph Shared["frontends/ 共享前端层"]
        DASH["frontends/dashboard"]
        SC["frontends/scene-contract"]
        UI["frontends/workbench-ui"]
    end

    CLI -->|"嵌入 dist/ (WebSocket)"| DASH
    TW -->|"嵌入 dist/ (Tauri IPC)"| DASH
    TW --> SC
    RNW --> SC
    RNW --> UI
    DASH --> UI
    QS["RN 快速开始示例"] --> UI
    FLW -.->|"test_workbench_ids.py 机械对齐"| SC
    DASH -->|"类型依赖"| Wire["bleng-wire 与 tauri-bleng"]
```
