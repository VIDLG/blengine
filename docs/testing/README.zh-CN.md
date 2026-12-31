# BLEngine 测试执行指南

[English](README.md) · [简体中文](README.zh-CN.md)

本目录把 [`.plan/PLAN.md`](../../.plan/PLAN.md) 中的验证要求组织为当前维护的执行入口，覆盖 4 层 Rust 架构、桌面/Tauri、Apple、Android、React Native 与 Flutter 各条测试链路。

- 架构、公共契约与阶段准出条件的唯一权威源为 [`.plan/PLAN.md`](../../.plan/PLAN.md)，日常工程护栏见 [`AGENTS.md`](../../AGENTS.md)。
- 历史 Windows/Linux 桌面后端、Android Kotlin / Apple Swift 后端、QEMU/BLESS 与 `react-native-internal` 等已退役或延后链路不再属于当前测试图。
- 测试分层职责与证据边界请先阅读 [测试分层职责](../research/cross-cutting/testing-layer-responsibilities.md)。
- 单次候选运行事实、失败边界与封存回执统一归档在 [`reports/`](reports/README.zh-CN.md)（按 `YYYY-MM/` 分月存放）；构建、模拟器或 `in-memory` 假后端通过绝不等同于真实 RF 通过。

## Just 命令命名空间

运行 `pixi run just --list --list-submodules` 可查看完整列表，核心入口如下：

- **根级聚合**：`pixi run just fmt`、`check`、`lint`、`verify`、`docs-check-mermaid`、`pages-build`、`loc`。
- **`just test::*`**：Rust 工作区测试（`all`、`core`、`bleng-core`、`bleng`、`uniffi`、`conformance`、`facade-contract`、`offline-stress`）与零硬件 Python 工具链测试（`tools`、`tools-fixture`）。
- **`just rf::*`**：第一层直连 Rust RF（`rust`、`rust-apple`）、第二层统一 3×2 移动端真机 RF（`scene`、`sequence`）、离线证据链验签（`verify`）与被动 BLE 抓包辅助（`sniffer-*`）。
- **`just binding::*`**：核对 6 份已审 API 快照（`snapshot-check`）、人可读冻结清单（`freeze-inventory-check`）、RN / Tauri / Flutter 三端接口成员和命令清单核对（`api-parity`）以及冻结闭环检查（`closed-loop`、`closed-loop-offline`）。
- **`just ffi::*`**：两组件（`bleng_core` + `bleng_ffi`）Apple XCFramework 与 Android AAR 构建及 ELF/符号审计（`apple-bleng-package`、`android-bleng-build`、`android-bleng-audit`）。
- **`just react-native::*`**：`ubrn-generated-check`、正式消费者类型与组件测试、R8 混淆验证、iOS/Android 原生桥接门禁与 TypeDoc 站点检查。
- **`just flutter::*`**：`generated-check`、离线全套门禁（`gate`：绑定新鲜度 + 三个工程 `dart analyze --fatal-infos` + 单测/组件测试）、macOS 应用链接检查（`consumer-macos-build`）与独立 dylib 测试（`macos-smoke`）、Android R8 混淆 DEX 接缝审计（`consumer-android-minify`）及 iOS 真机自动签名构建（`consumer-ios-device-build`）。
- **`just tauri::*`**：Tauri 插件与 workbench/quickstart 门禁及桌面射频冒烟（`gate`、`scenes`、`apple-*`、`android-*`、`ios-*`）。
- **`just desktop::*`**：桌面 CLI/守护进程（`apps/bleng-cli`）、共享 `frontends/dashboard` 构建校验与 Playwright 真实 Chrome E2E（`desktop-e2e`）。
- **`just android::*` / `just apple::*` / `just peripheral::*` / `just dev::*`**：SDK/签名预检、陈旧租约回收、独立 **nRF52840 Rust/Embassy（`nrfix`）** 外设体检及 `.work/` 维护（`dev::work-*`）。
- **`just package::*`**：本地 `dist/` 交付包构建、新鲜度与下游安装冒烟（`all`、`maven`、`apple`、`verify`、`stale`、`smoke`、`gate`、`release`、`bump-version`、`version-check`）。

## 三端行为契约

`pixi run just binding::api-parity` 核对接口成员和命令清单。`pixi run just test::facade-contract` 用[同一份样例](../../testkits/facade-contract.json)实际调用 RN、Flutter 和 Tauri guest 的公开接口。MTU、超时边界、取消回执和错误投影的共用样例放在这里；各语言特有的边界情况留在对应适配器测试中。等待超时后必须仍能重试取回结果。

共用样例运行生产门面，在原生或传输边界使用测试替身，守护 MTU 与超时范围、稳定错误码等共同行为。适配器在转换前校验传输输入，例如检查非整数值和格式错误的 ID。直接调用 Rust 时仍受[共同限制](../../crates/bleng-core/src/contract/types.rs)约束。

`pixi run just verify` 通过 `desktop::tool-test` 各执行一次接口对齐和快照工具测试，通过 `binding::snapshot-compare` 比对新生成的快照，再用 `test::facade-contract` 检查工作区源码。首次运行前，用 `pixi run just react-native::formal-host-install` 和 `pixi run just flutter::pub-get` 准备 RN 宿主和 Flutter 包依赖。契约测试复用宿主的 Jest 工具链，Flutter 使用 `--no-pub`。测试不安装依赖、不启动设备，也不验证原生二进制。完整的 Python 工具测试需单独运行 `pixi run just test::tools`。同时改动外设夹具时，选 `test::tools-fixture` 即可，它已包含工具测试。按名称筛选的测试也包含在全量套件内。

Rust、Dashboard、跨端契约、React Native 宿主、Flutter、打包和工具测试默认每个测试进程显示一行摘要，子进程完整输出保存在 `.work/logs/`。配方直接执行 Cargo 和 Gradle，`rtk` 等输出过滤器按本地需要选用。Pixi 提供 PyYAML，用于按结构检查工作流。Flutter 通过 `--no-pub` 复用已准备的依赖。CI 直接把 Python 和 Dashboard 测试输出写入任务日志。失败时最多显示 24 行，优先列出可识别的失败用例。结果以进程退出码为准，pytest 没有选中用例时返回 5。需要实时输出可用 `BLENG_VERBOSE=true pixi run just test::tools lifecycle`。定向检查见[工具测试指南](../../tools/tests/README.zh-CN.md)。

## 打包检查

`verify` 包含 `package::gate`，它运行打包测试并校验已有产物，允许 `dist/` 为空。按 [v0.3.0 之后的布局](../../README.zh-CN.md#发布包下载)，`pixi run just package::smoke` 先运行 `package::all` 打包 React Native、Tauri guest 和 Flutter，再仅安装 `dist/@blengine/<name>/<version>/` 下保留 pnpm 原生 `blengine-` 前缀的两个开发用 npm 归档。检查 guest 的生成类型能否在没有仓库源码别名和独立 core 包的情况下解析。

[Linux 打包 CI](../../.github/workflows/packages.yml) 检查三个开发包是否与当前输入一致。它在独立的 `BLENG_DIST` 中运行 `package::tauri-guest`，无需 Apple 输入即可检查导出与校验和。[发布 CI](../../.github/workflows/release.yml) 先获取原生产物，再完整导出。核对六个归档（五个 SDK 归档与 `bleng-desktop-<v>-macos-arm64.tar.gz`）及 `SHA256SUMS`、`release.json`。CLI 归档摘要须与 macOS 任务一致；该任务验证标准构建的 fake MCP 握手并检查其不含实验室参数。对导出的两个 npm 归档运行 `package::release-smoke`。两种 npm 冒烟测试均不覆盖 Tauri Rust 插件或原生链接。

[托管 macOS CI](../../.github/workflows/ci.yml) 执行软件检查。CI 和发布工作流均构建并审计无签名 Apple 包，运行 `package::apple-smoke` 验证 iOS Simulator 和 macOS。完整 SwiftPM 工程保留在 `dist/bleng-apple/<version>/` 供本地和 CI 测试，Apple 原生 SDK 发布附件只有 XCFramework ZIP。须核对 RN iOS 与 Flutter iOS、macOS 发布清单锁定同一 ZIP 和校验和，并检查 Flutter 两端的生成锚点。开发签名、真机测试与持租约的 RF 运行留在私有受管 Mac 上。详见 [Apple 门禁地图](apple.zh-CN.md)。

在 macOS 上先打包同一版本的 Flutter 和 Apple 产物，再运行 `pixi run just flutter::macos-archive-smoke`。它在仓库外创建临时应用，离线构建 Debug 和 Release，按架构核对打包锚点和动态查找所需符号。

## 生命周期检查

`pixi run just test::bleng` 包含 RSSI、GATT 重新发现、订阅和双连接的小状态空间穷举测试，在满足因果约束的前提下排列派发、取消、会话失效、终态证据和迟到回调。双连接刻意复用特征 ID，验证取消或退役一条连接不会结算另一条连接的操作或串发通知。测试检查实际 actor、等待者、预留记录和事件发布顺序，没有穷举全部 BLE 操作或线程调度。

`pixi run just test::offline-stress` 精确选择五个离线测试：引擎跨 owner、连接和挂起读取的回收；通知队列同时达到数量与字节上限后的分批读取；daemon 租约反复重连；Tauri 提交表满载时重开 owner；跨 GATT 会话的未读订阅有界保留。该入口独立于 `verify`，在 macOS CI 执行。检查点采样反映逻辑资源，不能证明操作系统堆内存趋势或长期 RF 稳定性。不要用全量运行忽略测试的方式选择这些用例。

### 硬件专项检查

- `pixi run just rf::rust-apple` 直接在 Rust 层执行全部 21 个 Layer 1 macOS CoreBluetooth 真机 RF 场景（从 `blengine.local.toml` 自动读取 DK-A/DK-B），覆盖双板对端丢失（DK-A 非预期断开期间 DK-B 保留原连接）、Service Changed 重新发现、LE 2M PHY 与大 MTU / `WriteWithoutResponse` 吞吐、排队读取消、传输中断链与 `AbortFault`、常驻 `auto_connect` 及 5 秒 Apple I/O 看门狗退役。
- `python -m tools.rf probe --surface <rn|flutter|tauri> --platform <android|ios> --probe <pair|overlap|permission>` 用于独立移动端专项实验（双连接存活 `pair`、挂起读交叠 `overlap` 及 Android Tauri 撤销 `BLUETOOTH_CONNECT` 权限 `permission`），独立于 18 场景 `smoke`/`gate`/`full` 序列；完整参数见 [移动端 3×2 进程内射频场景链路](mobile-scene-lanes.zh-CN.md)。

## 数据交付基准

在空闲主机上单独运行，避免与构建、压力测试或其他基准并行：

    pixi run just test::delivery-bench

[独立基准程序](../../crates/bleng-ffi/benches/delivery.rs)使用内存后端和优化构建。每组先预热至少 32 轮并覆盖每个活跃流，再计时 128 轮，最后另跑 128 轮统计分配。每轮输入 64 条广告（名称、服务 UUID、64 字节厂商数据和 32 字节服务数据）或 64 条 244 字节通知。多连接场景在 1、4、16 或 64 个活跃订阅间逐轮切换。批量 API 每次最多取 1 或 64 条。程序核对来源、轮次、顺序、数量和关停后的资源计数。

CSV 中吞吐以事件数/秒表示，延迟分位数为注入预构造的一轮数据到 Rust 侧 FFI 视图读完的微秒数，包含调度与校验。每条事件的分配次数和请求字节数不含构造输入，重新分配按完整请求大小计。峰值为一轮内存活分配字节的最大净增量估计，**包含输入构造**。计数覆盖基准进程所有线程，不代表 RSS、外语运行时、序列化或真实无线吞吐。请在同一主机和工具链上重复比较，不作为发布阈值。

## 日常、功能与候选验证分档

```mermaid
flowchart BT
    T1["第 1 层: 契约与一致性"] -->|"cargo test"| T2["第 2 层: 后端状态机单测"]
    T2 -->|"无硬件映射"| T3["第 3 层: FFI、R8 与快照"]
    T3 -->|"接口清单和行为契约"| T4["第 4 层: 隔离宿主与模拟"]
    T4 -->|"独占物理租约"| T5["第 5 层: 真机 18 场景 RF"]
```

| 变更范围 | 推荐离线执行入口 | 绝不隐式追加的操作 |
|---|---|---|
| 核心 Rust / 契约改动 | `pixi run just test::core`、`test::conformance`、`binding::snapshot-check` | 无关平台真机 RF、清空全局缓存 |
| 平台后端改动 | `cargo test -p bleng-backend-apple` / `bleng-backend-android`、`just ffi::android-bleng-build` | 未授权真机序列 |
| React Native 改动 | `just react-native::ubrn-generated-check`、`formal-host-check`、`formal-host-test`、`binding::api-parity` | 未授权真机安装或 RF |
| Flutter 改动 | `just flutter::gate`、`flutter::consumer-macos-build`、`flutter::macos-smoke`、`binding::api-parity` | 未授权真机安装或 RF |
| 桌面 / Tauri 改动 | `just desktop::web-test`、`tauri::gate`、`desktop::desktop-e2e`、`binding::api-parity` | 真实空中射频场景 |
| 提交前综合离线门禁 | `pixi run just fmt`、`just lint`、`just verify`、`just test::tools`、`just docs-check-mermaid` | 物理设备/RF/刷机/签名 |
| 平台真机 / RF 验证 | 按下方平台指南显式运行（须在当前会话获用户明确授权，并独占手机与 DK 租约） | 隐式刷机、切换手机蓝牙、关闭未知 App |

## 平台与专题执行指南

- [Apple 后端与 iOS 真机验证](apple.zh-CN.md) · [English](apple.md)
- [Android 后端与真机验证](android.zh-CN.md) · [English](android.md)
- [Desktop 守护进程与 Tauri 执行指南](desktop.zh-CN.md) · [English](desktop.md)
- [移动端 3×2 进程内射频场景链路](mobile-scene-lanes.zh-CN.md) · [English](mobile-scene-lanes.md)
- [`.work/` 本地构建产物保留与清理策略](workspace-artifacts.zh-CN.md) · [English](workspace-artifacts.md)
- [候选测试报告账本说明](reports/README.zh-CN.md) · [English](reports/README.md)
