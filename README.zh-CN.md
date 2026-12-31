# BLEngine

[English](README.md) · [简体中文](README.zh-CN.md) · [更新日志](CHANGELOG.zh-CN.md) · [在线项目主页](https://vidlg.github.io/blengine/) · [GitHub Releases 发布页](https://github.com/VIDLG/blengine/releases)

[![CI](https://github.com/VIDLG/blengine/actions/workflows/ci.yml/badge.svg)](https://github.com/VIDLG/blengine/actions/workflows/ci.yml)
[![Packages](https://github.com/VIDLG/blengine/actions/workflows/packages.yml/badge.svg)](https://github.com/VIDLG/blengine/actions/workflows/packages.yml)
[![Docs](https://github.com/VIDLG/blengine/actions/workflows/docs-checks.yml/badge.svg)](https://github.com/VIDLG/blengine/actions/workflows/docs-checks.yml)
[![Release](https://img.shields.io/github/v/release/VIDLG/blengine?label=release)](https://github.com/VIDLG/blengine/releases/latest)

BLEngine 是以纯 Rust 为核心的跨平台低功耗蓝牙（BLE Central）协议栈，统一服务 **React Native**、**Flutter**、**Tauri 2** 与**桌面/守护进程**应用：一份规范契约（canonical contract）、一个异步运行时（async runtime）、纯 Rust 平台后端，以及极薄的自动生成跨语言绑定。上层业务代码只面对明确的命令、有界拉取流（bounded pull lanes）与结构化错误码，而各操作系统底层的回调、句柄、线程约束与超时看门狗全部收敛在各自的后端层内。

> **当前处于 1.0 之前的开发阶段。** 公共 API/ABI 尚未冻结。请从同一次 [GitHub Release](https://github.com/VIDLG/blengine/releases) 下载配套的[发布包和原生二进制](#发布包下载)。各候选版本实际验证的设备与场景见[测试报告](docs/testing/reports/README.zh-CN.md)。

## 按角色快速导览（从哪里开始读？）

| 你的目标 | 首选阅读入口 | 工具、示例或宿主 |
|---|---|---|
| 在 **React Native** 应用（iOS / Android）中接入蓝牙 | [`integrations/react-native-bleng/API.zh.md`](integrations/react-native-bleng/API.zh.md) | [`examples/react-native-bleng-quickstart/`](examples/react-native-bleng-quickstart/README.zh-CN.md) |
| 在 **Flutter** 应用（Android / iOS / macOS）中接入蓝牙 | [`integrations/flutter-bleng/API.zh.md`](integrations/flutter-bleng/API.zh.md) | [`examples/flutter-bleng-quickstart/`](examples/flutter-bleng-quickstart/README.zh-CN.md) |
| 在 **Tauri 2** 应用（macOS / iOS / Android）中接入蓝牙 | [`integrations/tauri-plugin-bleng/API.zh.md`](integrations/tauri-plugin-bleng/API.zh.md) | [`examples/tauri-quickstart/`](examples/tauri-quickstart/README.zh-CN.md) |
| 通过 **CLI 或本地浏览器** 调试蓝牙 | [下载并运行 CLI](apps/bleng-cli/README.zh-CN.md#下载与运行) | `bleng-desktop` 或 `bleng-desktop serve` |
| 用 **Rust** 查询已有守护进程 | [Rust 客户端](examples/rust-client/README.zh-CN.md) | `bleng-client` 通过 Unix Socket 接入 |
| 在移动端与 Web 共用 **React Strict DOM** 组件 | [共享工作台界面](frontends/workbench-ui/README.zh-CN.md) | RN 示例、正式宿主与 Dashboard |
| 接入 **MCP 客户端** | [MCP 快速入门](examples/mcp/README.zh-CN.md) | [DeepSeek Harness](examples/mcp/deepseek-harness/README.zh-CN.md) · [Zed](examples/mcp/zed/README.zh-CN.md) |
| **第一次接手维护** | [架构与设计取舍](docs/architecture/README.zh-CN.md) · [跟踪一次 GATT 读取](docs/architecture/read-path.zh-CN.md) | [修改与排障](docs/architecture/maintenance.zh-CN.md) |
| 深入理解或修改 **四层纯 Rust 核心引擎与平台后端** | [`crates/README.zh-CN.md`](crates/README.zh-CN.md) · [`backends/README.zh-CN.md`](backends/README.zh-CN.md) | `crates/bleng` + `backends/{apple,android}` |
| 运行 **离线自动化门禁或 18 场景真机射频（RF）套件** | [`docs/testing/README.zh-CN.md`](docs/testing/README.zh-CN.md) · [`tests/consumers/README.zh-CN.md`](tests/consumers/README.zh-CN.md) | `tests/consumers/{react-native,flutter,tauri}-bleng` |

## 为什么要做 BLEngine

传统跨平台 BLE 库通常直接把系统回调透传给前端或业务层，导致每个接入方都要自己兜底所有平台的怪癖交集：回调落在哪个线程、取消中的连接或读写是否仍会异步回调、「已连接但未完成 GATT 发现」算什么状态、一次报错到底是本地提交被拒还是对端 ATT 拒绝。

BLEngine 通过由 `tools/tests/test_layering.py` 机械守卫的**严格四层架构（L0–L3）**把这些问题在底层一次性解决：

- **L0 — 唯一契约与公共底座（[`crates/bleng-core`](crates/bleng-core/README.zh-CN.md)、[`crates/bleng-backend-kit`](crates/bleng-backend-kit/README.zh-CN.md)）。**
  所有命令、DTO、事件、错误类型、同步门卫 `BackendGate` 与 `BleBackend` trait 定义在 `bleng-core`（并生成 `@blengine/bleng-core` 内部共享 TS 类型）；I/O 看门狗、广播过滤谓词与锁外事件投递等无平台依赖原语位于 `bleng-backend-kit`。L0 不持有任何异步运行时、Actor 或全局状态。
- **L1 — 纯 Rust 平台原生后端（[`backends/`](backends/README.zh-CN.md)）。**
  [`backends/apple`](backends/apple/README.zh-CN.md)（`objc2` 直连 CoreBluetooth）、[`backends/android`](backends/android/README.zh-CN.md)（薄 Java 接缝 `BlengSeam` 背后的纯 Rust 状态机）与 [`backends/in-memory`](backends/in-memory/README.zh-CN.md)（确定性内存模拟电台）实现 `BleBackend`，负责原生句柄生命周期、回调关联、单连接串行化 GATT I/O 与硬件看门狗。**原生提交成功 ≠ 对端送达，平台取消请求 ≠ 状态回滚。**
- **L2 — 统一异步引擎与会话权威（[`crates/bleng`](crates/bleng/README.zh-CN.md)）。**
  基于 Tokio 的单 Owner 引擎，提供每命令独立预约（reservation）、有界观察流（扫描、通知、连接终结、适配器状态、配对进度、伴随设备在场）、统一错误码映射表（`failure.rs`）、资源归零 `shutdown()` 屏障，以及按需启用的后端装配器 `provider`（`BackendChoice`）。
- **L3 — 极薄跨端交付边界（[`crates/bleng-ffi`](crates/bleng-ffi/README.zh-CN.md)、[`crates/bleng-wire`](crates/bleng-wire/README.zh-CN.md)、[`crates/bleng-server`](crates/bleng-server/README.zh-CN.md)、[`integrations/*`](integrations/README.zh-CN.md)）。**
  全仓唯一的跨语言 FFI 原生镜像 `bleng-ffi`（严格导出 `bleng_core` + `bleng_ffi` 两个 UniFFI 组件）同时驱动 **React Native**（`ubrn` JSI 桥）与 **Flutter**（`uniffi-dart` `dart:ffi` 直连）；`tauri-plugin-bleng` 在进程内直接调用 `bleng` 暴露类型化 Tauri 2 命令；`bleng-wire` + `bleng-server` 驱动多客户端本地守护进程（Unix Socket / stdio / 本地回环 HTTP+WebSocket）。

```mermaid
flowchart TD
    subgraph Apps["上层业务与跨端框架入口"]
        RN["React Native"]
        FL["Flutter"]
        TR["Tauri 2"]
        CLI["CLI 与浏览器面板"]
    end

    subgraph L3["L3: 极薄交付与传输边界"]
        FFI["bleng-ffi 原生镜像"]
        TP["tauri-plugin-bleng"]
        SRV["bleng-server + wire"]
    end

    subgraph L2["L2: 统一异步引擎与会话权威"]
        ENG["bleng 运行时"]
    end

    subgraph L0["L0: 规范契约与后端公共底座"]
        CORE["bleng-core"]
        KIT["bleng-backend-kit"]
    end

    subgraph L1["L1: 纯 Rust 蓝牙后端实现"]
        APL["backends/apple"]
        AND["backends/android"]
        MEM["backends/in-memory"]
    end

    RN -->|"ubrn JSI"| FFI
    FL -->|"dart:ffi"| FFI
    TR -->|"Tauri IPC"| TP
    CLI -->|"UDS / stdio / WS"| SRV

    FFI --> ENG
    TP --> ENG
    SRV --> ENG

    ENG --> CORE
    APL --> CORE
    AND --> CORE
    MEM --> CORE
    APL --> KIT
    AND --> KIT
```

## 核心执行模型：两阶段提交与有界拉取流

BLEngine 严格区分**命令提交准入（`begin*`）**与**蓝牙操作结算（`wait`）**，并用**有界拉取游标（`nextEvent`）**取代无界全局回调，避免 UI 线程阻塞时静默丢包或引发原生回调重入死锁：

```mermaid
sequenceDiagram
    participant App as 上层应用 (RN / Flutter / Tauri)
    participant L2 as L2: bleng 异步引擎
    participant L1 as L1: BleBackend 后端
    participant Peer as 蓝牙外设 (Peripheral)

    App->>L2: beginConnect / beginRead / beginScan
    L2-->>App: 返回操作句柄或拉取游标 (已受理)
    par 单次操作终结等待
        App->>L2: handle.wait(timeoutMs)
        L2->>L1: 单连接串行派发 + 启动看门狗
        L1->>Peer: GAP / ATT 空中请求
        Peer-->>L1: 系统蓝牙异步回调
        L1-->>L2: 释放锁后投递 BleEvent
        L2-->>App: 结构化结果或 OperationFailure
    and 独立取消请求
        App->>L2: handle.cancel()
        L2-->>App: CancelOutcome (请求回执，非状态回滚)
    and 有界事件流拉取
        App->>L2: cursor.nextEvent(timeoutMs)
        L2-->>App: 事件数据 / 安静期超时 / 保留的流终结
    end
```

## 仓库目录全景导航

每个核心目录均提供中英双语说明，点击下方链接可直接阅读各子系统的中文导览：

| 目录路径 | 层级与职责概览 |
|---|---|
| [`crates/`](crates/README.zh-CN.md) | L0–L3 核心 Rust 库层：`bleng-core`、`bleng-backend-kit`、`bleng`、`bleng-ffi`、`bleng-wire`、`bleng-server`、`bleng-client`、`bleng-mcp`。 |
| [`apps/bleng-cli/`](apps/bleng-cli/README.zh-CN.md) | 唯一的桌面可执行程序：`bleng-desktop-cli` 包构建 `bleng-desktop`，提供单次命令、`serve`、`mcp` 和 `agent`。 |
| [`backends/`](backends/README.zh-CN.md) | L1 蓝牙后端层：`apple`（macOS/iOS CoreBluetooth）、`android`（Android API 31+ Framework BLE）、`in-memory`（无硬件模拟电台）。 |
| [`integrations/`](integrations/README.zh-CN.md) | 跨平台框架适配器：[`react-native-bleng`](integrations/react-native-bleng/README.zh-CN.md)（iOS + Android）、[`flutter-bleng`](integrations/flutter-bleng/README.zh-CN.md)（Android + iOS + macOS）、[`tauri-plugin-bleng`](integrations/tauri-plugin-bleng/README.zh-CN.md)（macOS + iOS + Android）。 |
| [`frontends/`](frontends/README.zh-CN.md) | 共享前端层：[`dashboard`](frontends/dashboard/README.zh-CN.md)（React + Astryx 工作台面板）与 [`scene-contract`](frontends/scene-contract/README.zh-CN.md)（跨框架场景测试 ID 与状态投影契约）。 |
| [`examples/`](examples/README.zh-CN.md) | 客户端示例及框架快速入门（不发布）：[`tauri-quickstart`](examples/tauri-quickstart/README.zh-CN.md)、[`react-native-bleng-quickstart`](examples/react-native-bleng-quickstart/README.zh-CN.md)、[`flutter-bleng-quickstart`](examples/flutter-bleng-quickstart/README.zh-CN.md)。 |
| [`testkits/`](testkits/README.zh-CN.md) | 测试支撑层：[`bleng-testkit`](testkits/bleng-testkit/README.zh-CN.md)（脚本化后端探针与一致性检查器，仅限 `[dev-dependencies]` 引用）。 |
| [`tests/`](tests/README.zh-CN.md) | 验证资产与测试宿主：Central 侧声明式场景 [`scenes/`](tests/scenes/README.zh-CN.md)、第一层直连 Rust RF 套件 [`rf-rust/`](tests/rf-rust/Cargo.toml)、历史外设契约 [`conformance/`](tests/conformance/README.zh-CN.md)、隔离消费者宿主 [`consumers/`](tests/consumers/README.zh-CN.md)（RN / Flutter / Tauri / Desktop / Packaged）及硬件测试外设 [`peripherals/`](tests/peripherals/README.zh-CN.md)（nRF52840 Rust/Embassy + `nrfix` 单轨协议）。 |
| `api-snapshots/` | 经人工评审的 6 份公共 API 快照（`bleng-core-{rust,kotlin,swift}.txt` 与 `bleng-{rust,kotlin,swift}.txt`），作为 ABI 冻结的机械守卫。 |
| `just/`、[`tools/`](tools/README.zh-CN.md) | 模块化 Just 命令集与无环分层 Python/Shell 宿主工具链（设备租约、统一 3×2 移动 RF 场景引擎、打包校验、ABI 对齐审计、`ubrn` 与 `uniffi-dart` 生成器构建）。 |
| [`docs/`](docs/README.zh-CN.md) | 架构文档、专题设计研究、平台实测指南与按月归档的候选测试报告账本。 |
| [`.plan/PLAN.md`](.plan/PLAN.md) | 全仓唯一获批的总体架构蓝图与阶段准出条件。 |

## 核心包与产物命名

| 名称 | 角色与交付形态 |
|---|---|
| `BLEngine` / `blengine` | 项目名称、Git 仓库与 npm `@blengine/*` 作用域。 |
| `bleng-core` / `@blengine/bleng-core` | L0 规范 BLE 契约、`BackendGate` 及 wire 与 dashboard 共用的内部 TS 源码。 |
| `bleng-backend-{apple,android,in-memory}` | L1 各平台与内存模拟 `BleBackend` 实现 crate。 |
| `bleng` | L2 统一 Tokio 异步运行时、有界观察流、错误映射与后端装配器。 |
| `bleng-ffi` | L3 统一原生 FFI 镜像，通过静态 `BlengFfiNative.xcframework` 和 `dev.blengine:bleng` AAR 交付。 |
| `bleng-wire` / `@blengine/bleng-wire` | L3 桌面守护进程客户端/服务端 JSON 线协议。 |
| `bleng-server` / `bleng-client` | 服务端负责租约与分发；客户端 `Channel` 负责 Socket 或私有传输与握手，`Session` 封装单次操作流程。 |
| `bleng-mcp` | 基于 `rmcp` 的 stdio 工具适配器，按授权范围开放 BLE 能力。 |
| `@blengine/react-native-bleng` | React Native 跨平台包（基于 `ubrn` JSI，支持 iOS + Android）。 |
| `flutter_bleng` | Flutter 跨平台 FFI 插件（基于 `uniffi-dart` `dart:ffi`，支持 Android + iOS + macOS）。 |
| `@blengine/tauri-bleng` / `tauri-plugin-bleng` | Tauri 2 前端 TS 包与 Rust 插件（支持 macOS + iOS + Android）。 |

## 发布包下载

已发布的 [v0.3.0 附件](https://github.com/VIDLG/blengine/releases/tag/v0.3.0) 保持原样。本工作树的布局从下一次发布起生效，公开附件为**六个归档**（五个 SDK 归档和一个独立 CLI 归档）及 `release.json`、`SHA256SUMS`。包标识不变，`<v>` 表示去掉标签前缀 `v` 的版本号。

| 归档 | 用途 |
|---|---|
| `react-native-bleng-<v>.tgz` | 安装 React Native 包 `@blengine/react-native-bleng`。 |
| `tauri-bleng-<v>.tgz` | 安装自带生成类型的 `@blengine/tauri-bleng` JavaScript guest。 |
| `flutter_bleng-<v>.tar.gz` | 解压得到 Flutter 插件 `flutter_bleng`。 |
| `bleng-android-maven-<v>.tar.gz` | 将 Gradle 指向解压后的 Maven 仓库，在 Android 上解析 `dev.blengine:bleng`。 |
| `BlengFfiNative-<v>.xcframework.zip` | SwiftPM 为 React Native iOS 及 Flutter iOS、macOS 下载并校验同一份原生二进制。 |
| `bleng-desktop-<v>-macos-arm64.tar.gz` | 供 Apple Silicon Mac 使用的独立 `bleng-desktop`，无需安装 SDK，未做分发签名或公证。 |

**CLI**：从同一次发布下载该归档和 `SHA256SUMS`，[校验并解压](apps/bleng-cli/README.zh-CN.md#下载与运行)单个可执行文件。[MCP 客户端](apps/bleng-cli/README.zh-CN.md#内置-mcp-服务)启动 `bleng-desktop mcp`，而非 `serve --stdio`。默认选择 Apple，只提供 `ble_info`、`ble_status` 和 `ble_close`。先用 `ble_info` 做无 I/O 检查。加 `--allow-scan` 可被动扫描但不能连接；离线演示需显式指定 `--backend fake`。标准构建不含实验室参数。

**Tauri** 还需从同版本 Git 标签或对应源码路径引入 [Rust 插件](integrations/tauri-plugin-bleng/README.zh-CN.md)。Apple 目标启用 `apple-backend`，Android 目标自动链接后端。宿主需注册插件并授予所需的 Tauri ACL 权限。Tauri 不使用移动端 UniFFI 二进制，也无需单独安装 `@blengine/bleng-core`。

**React Native 与 Flutter** 共用精简的 Android AAR，内含 Java 接缝和 `libbleng_ffi.so`。生成的 Kotlin 绑定和 JNA 仅供内部测试。完整 SwiftPM 工程保留在 `dist/bleng-apple/<version>/` 供本地和 CI 测试。Apple 原生 SDK 附件只有 XCFramework ZIP。项目不提供独立 Swift 或 Kotlin SDK。

维护者按[发版要求与流程](docs/research/integrations/packaging.md#6-发版要求与流程)操作：同步 `VERSION`、填写双语 CHANGELOG、通过验证门禁、打 `v<version>` 标签，由 Release 工作流构建并上传附件。

## 快速上手

开发环境由 [pixi](https://pixi.sh) 锁定管理（自动提供匹配的 Rust、Python 与 `just`）。Pixi 不会暗中安装 Xcode、Android SDK/NDK、Flutter SDK 或硬件调试器。

```bash
pixi install

pixi run just check     # 全工作区 Rust 类型与编译检查
pixi run just test      # 全工作区 Rust 单元与集成测试
pixi run just lint      # rustfmt、clippy -D warnings、ruff、just --fmt 与依赖分层守卫
pixi run just verify    # 一键运行编译 + Lint + 全量离线测试 + API 快照与打包门禁
```

日常命令不会静默安装外部软件、接受许可证、刷写开发板固件、切换手机蓝牙或强杀未知进程。受管测试可使用已有凭据为测试宿主开发签名。钥匙串解锁、`sudo`、系统授权提示和分发签名仍由人工处理。

本机 SDK、开发签名与实物夹具配置使用 Git 忽略的 `blengine.local.toml`，可从 [blengine.local.example.toml](blengine.local.example.toml) 复制。升级时请重命名原有本地配置，按模板将环境变量切换到 `BLENG_` 前缀，并为每块 DK 明确指定 profile。测试身份协议变更后需要一起重新构建各测试宿主。

生成绑定与原生库应配套更新。文档注释变更也可能影响 UniFFI 方法校验值。诊断文案可能变化，业务判断请使用结构化错误码。

### 跨语言绑定、适配器门禁与本地打包

```bash
pixi run just binding::snapshot-check         # 校验 bleng-core + bleng 六份公共 API 快照无漂移
pixi run just binding::api-parity            # 核对三端接口成员与 Tauri 命令清单
pixi run just test::facade-contract          # 用相同输入验证 RN、Tauri、Flutter 的实际行为
pixi run just test::delivery-bench           # 本地扫描与通知交付的延迟、吞吐和分配统计
pixi run just binding::freeze-inventory-check # 校验人可读 ABI 冻结清单与快照一致
pixi run just package::smoke                 # 将 npm 产物打包至 dist/ 并在零源码引用的消费者中实跑验证
pixi run just package::apple-smoke           # 在 macOS 上对已打包的 SwiftPM 工程执行无签名构建
pixi run just package::release-smoke         # 离线验证最终导出的 npm 发布包

pixi run just ffi::android-bleng-build        # 构建并审计 Android dev.blengine:bleng AAR（纯静态构建）
pixi run just ffi::apple-bleng-package        # 构建并审计 Apple BlengFfiNative.xcframework（纯静态构建）
pixi run just react-native::formal-host-check # React Native 包类型检查与 Autolinking 校验
pixi run just flutter::gate                  # Flutter 生成绑定一致性 + 静态分析 + 单元与组件测试
pixi run just tauri::gate                    # Tauri 插件、工作台、快速开始及场景计划对齐门禁
```

`pixi run just package::all` 打包 React Native、Tauri guest 和 Flutter。`dist/@blengine/<name>/<version>/` 下的两个开发用 `.tgz` 文件保留 pnpm 原生的 `blengine-` 前缀。核心 TS 源码不单独打包。

本地候选先构建 Apple 和 Android 原生产物，再依次用 `pixi run just` 执行 `package::apple`、
`package::maven`、`package::all`。在 macOS arm64 上准备好 Dashboard 依赖后执行 `desktop::cli-release` 和 `package::desktop-cli`。六项输入齐备后执行 `package::release` 和 `package::verify`。分发时使用
`dist/release/<version>/` 下的压缩包，只有其中的 RN 和 Flutter 包才写入共享 XCFramework 的
下载地址和校验和。开发包保留本地 SwiftPM 路径。首次缺少缓存时，`package::release-smoke --allow-registry`
允许从 registry 获取第三方 npm 依赖，BLEngine 始终从导出目录安装。以上命令不会对外发布。

React Native iOS 与 Flutter iOS、macOS 共用同一静态 `BlengFfiNative.xcframework`。Flutter 两个 SwiftPM 目标均通过生成的 `CBlengFfiAnchor` 保留 FFI 符号。macOS 切片支持 macOS 12+ 的 arm64 和 x86_64。仅独立测试显式加载 `libbleng_ffi.dylib`。

[托管 macOS CI](.github/workflows/ci.yml) 运行软件检查并构建无签名 Apple 包。[本地 Apple 真机门禁](docs/testing/apple.zh-CN.md)在私有受管 Mac 上运行，iPhone 测试应用使用本地开发签名，设备和 RF 运行使用新租约。

## 分层测试与证据体系

```mermaid
flowchart LR
    subgraph Tiers["全仓单向依赖方向 (由 test_layering.py 机械强制)"]
        direction LR
        Hosts["examples/ 与 consumers/"] --> UI["frontends/"]
        Hosts --> Adapt["integrations/"]
        UI --> Adapt
        Adapt --> Crates["crates/ (L2-L3)"]
        Crates --> Back["backends/ (L1)"]
        Back --> Base["L0: core + kit"]
        Crates -.->|"仅限 dev-dep"| TK["testkits/"]
    end
```

| 验证层级 | 证明的边界 |
|---|---|
| `cargo test --workspace` | L0–L3 契约线性化、引擎并发预约、超时取消、守护进程租约与模拟后端一致性。 |
| `cargo test -p bleng-ffi` | 跨语言 UniFFI 导出表面、进程级 Owner 保留/退休注册表（`CentralLifetime` / C ABI）与句柄隔离。 |
| [`tests/consumers/`](tests/consumers/README.zh-CN.md) | 下游应用以真实消费者视角编译、链接、R8 混淆审计并运行包产物（RN、Flutter、Tauri、Playwright 浏览器、独立 Tarball）。 |
| 进程内声明式场景（In-Process Scenes） | 统一场景驱动器（`tools/rf/inproc_driver.py` + `frontends/scene-contract/`）通过原子文件 IPC 驱动手机/桌面端真实 App，无 Appium/WebDriverAgent 等脆弱外部 UI 注入服务器。 |
| 真机射频门禁（Managed RF Lanes） | 在显式设备租约下，由真实 Mac / iPhone / Android 手机与独立 **nRF52840 Rust/Embassy（`nrfix`）** 硬件外设完成端到端空中射频与故障注入验证。 |

构建或模拟器通过不代表真机可用，单次真机通过也不越界宣称未测场景。所有实测记录按日期归档于 [`docs/testing/reports/`](docs/testing/reports/README.zh-CN.md)，保留原始上下文与结论。

## 平台支持现状与能力矩阵

对于操作系统底层未开放的操作，BLEngine **绝不伪造成功或静默超时**，而是统一返回类型化的 `not_supported` 错误码，方便上层业务明确分支：

| 蓝牙能力项 | Apple（`backends/apple`：iOS & macOS） | Android（`backends/android`：API 31+） | 内存模拟（`backends/in-memory`） |
|---|---|---|---|
| 适配器快照与实时状态/权限观察 | 支持（`CBCentralManagerState` + 授权） | 支持（蓝牙开关 + 运行时权限刷新） | 模拟支持 |
| 条件过滤扫描与有界拉取游标 | 支持 | 支持（含 30 秒 5 次启动主动限流保护） | 模拟支持 |
| 单次直连、主动断开与保留型 `awaitEnd` | 支持 | 支持 | 模拟支持 |
| 常驻等待重连（`autoConnect`） | 支持（CoreBluetooth 挂起建链） | 支持（`connectGatt(autoConnect=true)`） | 返回 `NotSupported` |
| 全量 GATT 发现与服务变更失效通知 | 支持（`didModifyServices:` + 孤儿栅栏） | 支持（`onServiceChanged`） | 模拟支持 |
| 特征读写（有响应 / 无响应）与描述符读写 | 支持（直接写 `0x2902` 按规范拒绝） | 支持（API 33+ 新签名；直接写 `0x2902` 拒绝） | 模拟支持 |
| 通知与指示订阅（`beginSubscription`） | 支持 | 支持（含 CCC 写失败自动回滚本地注册） | 模拟支持 |
| 已连接 RSSI 读取与当前 MTU 查询 | 支持（`maximumWriteValueLength`） | 支持 | 模拟支持 |
| 主动协商 MTU（`beginRequestMtu`） | 返回 `NotSupported`（系统自动协商） | 支持 | 模拟支持 |
| 连接优先级调整与 GATT 缓存强制刷新 | 返回 `NotSupported` | 支持 | 模拟支持 |
| 编程触发配对 / 解绑（`CreateBond` / `RemoveBond`） | 返回 `NotSupported`（系统按需自动触发） | 支持（拉起系统配对确认弹窗） | 模拟支持 |
| 已连接 / 已配对设备清点与无扫描认领（`adopt*`） | 支持 `connected` + Key/UUID 认领 | 支持 `connected` + `bonded` + Key/MAC 认领 | 支持 `connected` + `bonded` |
| 后台状态恢复 / 伴随设备在场通知 | 支持 iOS `bluetooth-central` 状态恢复 | 支持 Android `CompanionDeviceService` 在场 | 返回 `NotSupported` |

Android API 33 及以上允许在通知订阅稳定后读取同一特征。Apple 和 Android API 31–32 要求互斥访问。在 Apple 平台，重新发现 GATT 后若仍复用了此前订阅过的原生特征，读取可能继续受限，此时请重新连接并发现服务。详见[读取准入与 Android 清理](docs/architecture/read-path.zh-CN.md)。

- **Apple（iOS + macOS CoreBluetooth）** 与 **Android（API 31+ Framework BLE）** 是当前活跃的生产后端，全面支撑 React Native、Flutter 与 Tauri 2。
- **桌面端**：macOS arm64 CLI 内嵌浏览器面板和 MCP 服务。Tauri 在进程内直接调用引擎，不经过守护进程。
- **Windows / Linux 桌面后端**、旧版 BLESS/QEMU 虚拟机外设、Android 外设角色、独立原生 Swift/Kotlin SDK 包以及旧版 Appium/XCTest/UiAutomator2 外部驱动链路均已退役或延后，不作为当前阶段门禁。

## 核心文档索引

- 总体架构与阶段准出权威：[`.plan/PLAN.md`](.plan/PLAN.md)
- 协作规范、护栏与证据入口：[`AGENTS.md`](AGENTS.md)
- 文档中心总览：[`docs/README.zh-CN.md`](docs/README.zh-CN.md)（[English](docs/README.md)）
- 测试执行总指南：[`docs/testing/README.zh-CN.md`](docs/testing/README.zh-CN.md)（[English](docs/testing/README.md)）
- 候选实测报告账本说明：[`docs/testing/reports/README.zh-CN.md`](docs/testing/reports/README.zh-CN.md)
- **React Native 使用与 API 手册**：[`README.zh-CN.md`](integrations/react-native-bleng/README.zh-CN.md) · [`API.zh.md`](integrations/react-native-bleng/API.zh.md)
- **Flutter 使用与 API 手册**：[`README.zh-CN.md`](integrations/flutter-bleng/README.zh-CN.md) · [`API.zh.md`](integrations/flutter-bleng/API.zh.md)
- **Tauri 2 使用与 API 手册**：[`README.zh-CN.md`](integrations/tauri-plugin-bleng/README.zh-CN.md) · [`API.zh.md`](integrations/tauri-plugin-bleng/API.zh.md)

## 贡献与编码约定

请先阅读 [`AGENTS.md`](AGENTS.md)：
- **模块归属清晰**：在职责所属的 crate 或包内修改，不跨层拼装重复编解码器或状态机。
- **文档与注释语言规范**：面向人类阅读的说明文档提供清晰的中文（`README.zh-CN.md` / `API.zh.md`），**所有源代码内的注释与文档字符串（Rust / Dart / TypeScript / Kotlin / Swift / Objective-C++ / Python / Shell）统一使用专业英文**。
- **契约底线不可妥协**：保持设备身份、租约（lease）、截止时间（deadline）、权限、看门狗、取消语义与资源归零（resource-zero）契约完整，绝不为迎合测试通过而放宽安全边界。

## 免责声明与状态边界

- 公共 ABI 尚未冻结；`api-snapshots/` 当前作为代码评审防漂移门禁运行。
- GitHub Release 不向注册中心提交包。向注册中心发布仍须先冻结 ABI 并单独评审。
- 任何实测结论均受限于对应产物、宿主、硬件外设与单次实测范围。
