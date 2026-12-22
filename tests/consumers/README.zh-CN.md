# `tests/consumers/` — 自包含下游消费者宿主与统一进程内场景体系

[English](README.md) · [简体中文](README.zh-CN.md)

消费者（Consumers）站在外部业务集成方的真实视角验证公开包边界与预编译产物：它们只消费 `integrations/`、`frontends/` 或 `dist/` 中的包，**绝不跨进 `examples/`，也不越权访问底层引擎私有接口**。

## 当前维护的五大消费者宿主

| 子目录 | 被验证的包边界 | 角色定位 |
|---|---|---|
| [`react-native-bleng/`](react-native-bleng/README.zh-CN.md) | `@blengine/react-native-bleng`（`ubrn` JSI + 预编译 `BlengFfiNative.xcframework` / `dev.blengine:bleng` AAR） | **唯一正式 RN 测试宿主**：含原生桥测试、组件测试与 iOS/Android 18 场景真机射频工作台 |
| [`flutter-bleng/`](flutter-bleng/README.zh-CN.md) | `flutter_bleng`（`uniffi-dart` `dart:ffi` + Android/iOS/macOS 原生插件） | **唯一正式 Flutter 测试工作台**：含离线状态机测试、R8 混淆验证与 Android/iOS 18 场景真机射频工作台 |
| [`tauri-bleng/`](tauri-bleng/README.zh-CN.md) | `tauri-plugin-bleng` + `@blengine/tauri-bleng` + `frontends/dashboard` | **唯一 Tauri 自动化工作台**：覆盖 macOS 窗口场景以及 Android/iOS 移动真机射频工作台 |
| [`desktop/`](desktop/README.zh-CN.md) | `bleng-desktop serve` 守护进程的 HTTP + WebSocket 浏览器承载 | **桌面浏览器端到端套件**：使用 Playwright 启动真实 Chrome 驱动守护进程工作台 |
| [`packaged/`](packaged/README.zh-CN.md) | `dist/` 下的两个 npm 归档（`@blengine/react-native-bleng`、`@blengine/tauri-bleng`） | **纯产物消费者**在没有仓库源码别名和独立 core 包的情况下验证安装、类型检查与加载运行 |

`package::smoke` 检查两个开发用归档，`package::release-smoke` 检查导出的两个发布归档。Tauri guest 自带生成类型。Tauri 工作台另行验证 Rust 插件、后端和 ACL，不使用移动端 UniFFI 二进制。

> 按 `.plan/PLAN.md` §1.6，独立 Swift/Kotlin SDK 消费者（`android/bleng`、`apple/bleng`）和过渡期 RN 内部探针均已退役。`just ffi::*` 覆盖 RN 与 Flutter 共用的 `BlengFfiNative.xcframework` 和精简 `dev.blengine:bleng` AAR。完整 SwiftPM 工程、生成的 Kotlin 绑定与 JNA 仅供内部测试。

## 统一进程内场景运行器（In-Process Scene Harness）

```mermaid
sequenceDiagram
    participant Host as 宿主机编排器 (tools.rf)
    participant App as 手机端宿主 (RN / Flutter / Tauri)
    participant UI as 置顶机器节点 (run-status 与账本)
    participant DK as nRF52840 外设 (nrfix COBS)

    Host->>DK: 获取独占租约 + 在线核验固件契约 + 开启广播
    Host->>App: 校验候选包身份 + 原子推送 bleng-scene.json
    loop 声明式步骤执行 (全程零滚动)
        App->>UI: tap / setText / wait / tapUntil (单调计数器推进)
        opt 场景中途外设协同 (Handoff)
            App-->>Host: 原子写入 handoff-request
            Host->>DK: 触发发包 / 预埋写拒绝 / 对端主动断链
            Host-->>App: 原子写入 handoff-ack
        end
        UI-->>App: 读取 42 字段 run-status 与 action-ledger
    end
    App-->>Host: 原子落盘 bleng-scene-receipt.json
    Host->>Host: 归还双端租约 + 封存 result.json 与 manifest.json
```

### 置顶机器区域（Pinned Region）与滚动内容区分离设计

由于 Android 无障碍树会裁剪 `ScrollView` 视口外的子节点，且移动端手势滑动在不同屏幕上存在位移偏差，所有移动测试工作台均采用严格的双区物理隔离（任何场景计划**严禁包含滚动步骤**）：

```mermaid
flowchart TD
    subgraph Pinned["置顶固定区 (Pinned Region - 绝不放入 ScrollView)"]
        Nav["全局导航与 Start / Close"]
        Cmd["场景操作按钮与输入框"]
        Out["最新单条观测摘要"]
        Proj["42 字段状态与动作账本"]
    end

    subgraph Scroll["可滚动人类阅读区 (workbench-content ScrollView)"]
        Topo["完整 GATT 树与历史日志"]
    end

    Pinned --- Scroll
```

## 统一 18 个托管真机射频（RF）场景全表

三端（`--surface rn|flutter|tauri`）与双移动系统（`--platform android|ios`）共用同一套场景定义（`tools/rf/sequence.py`）：

| 类别 | 场景名称 | 核心验证事实 |
|---|---|---|
| **基础发现与订阅** | `scan` | 服务 UUID 过滤扫描启动、按需单步拉取真实广播样本与显式停止 |
| | `notification` | 启用通知、确认平台实际生效模式（`notify`）、接收外设真实发包并干净退订 |
| | `indication` | 在仅支持 Indicate 的特征上启用 ATT 指示确认模式并接收对端负载 |
| | `background` | App 切入后台窗口期期间保持连接与订阅存活，切回前台后完整观测到后台期间发包 |
| **GATT 与链路事实** | `io` | 特征读取 → 有响应写 → 回读校验 → 无响应写 → 回读校验 → 已连接 RSSI 读取 |
| | `descriptor-io` | 围绕通知生命周期多次读写对端 CCCD/CUD 描述符（依赖 `descriptorReadTotal` 单调计数证伪旧缓存） |
| | `link-facts` | MTU 查询/协商、连接优先级调整与 GATT 缓存刷新（真实执行或如实返回平台 `not_supported`） |
| | `disconnect` | 本端主动断开归因（`linkEnd=operator`）、订阅随链路自动退役及需连接控件立即撤回 |
| **设备清点与常驻建链** | `inventory-adopt` | 查询 `connected`/`bonded`/`companion` 清单，凭 Key 与平台身份（UUID/MAC）无扫描认领句柄并直接重连 |
| | `auto-connect` | 外设撤回广播期间挂起常驻连接请求，外设恢复广播后自动完成建链 |
| | `connect-failure` | 对不可达/拒绝连接目标建链时准确报告结构化失败而非无限挂起 |
| | `cancel-connect` | 取消飞行中的常驻连接请求，并在外设重新广播后验证持续安静窗口内**零幽灵建链** |
| **固件协同故障注入** | `cancellation` | 外设固件挂起第 1 个读请求期间，在队列后方提交第 2 个读请求并成功取消，释放后链路正常恢复 |
| | `write-reject` | 外设固件精确拒绝单次特征写入（验证对端存储值未变且返回 ATT 拒绝码），重试同一写入成功 |
| | `ccc-enable-reject` | 外设固件拒绝 CCCD 启用写入（订阅失败且无残留注册），重试后正常订阅收包 |
| | `ccc-disable-reject` | 外设固件拒绝 CCCD 关闭写入（保留诚实状态且不崩溃），重试后正常关闭 |
| **多轮被动断链恢复** | `recovery` / `recovery-ten` | 在**同一个 `Central` Owner** 上连续循环 3 轮 / 10 轮：扫描 → 连接 → 发现 → 读取 → **对端主动断链**（第 0 轮额外验证被动断链安静窗口 `linkEnd=unrequested`） |

> 此外，涉及系统级配对弹窗人工点击确认的 `CreateBond` / `RemoveBond` 闭环独立为交互式命令 `python -m tools.rf manual-bonding --surface {rn,flutter} --platform {android,ios}`（Android 验证配对→已配对清点→解绑全闭环，iOS 验证 `not_supported` 拒绝）。
