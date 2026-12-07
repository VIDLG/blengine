# BLEngine

[English](README.md) · [简体中文](README.zh-CN.md)

BLEngine 是以 Rust 为核心的跨端 BLE 协议栈，面向原生、React Native、Tauri 与桌面应用：一份 canonical
契约、一个统一 async runtime、纯 Rust 平台后端，以及极薄的生成绑定。应用代码只面对命令、有界流（lane）
与类型化错误，而每个平台自身的回调、句柄和线程模型都留在各自的后端里。

> **状态：pre-release。** API/ABI 尚未冻结，没有任何产物发布，也没有通过 release gate。构建与单测证据不能替代
> 射频证据；每一次候选运行都单独记录在 [`docs/testing/reports/`](docs/testing/reports/)。

## 为什么再造一个 BLE 栈

多数 BLE 库把平台回调直接摆在应用面前。于是每个使用方都要承担所有平台怪癖的并集：回调落在哪个线程、
已取消的操作是否还会交付结果、「已连接但未发现 GATT」到底意味着什么、哪些失败只是本地提交失败而不是远端确认。

BLEngine 通过严格的四层架构（L0–L3）把这些判断一次性定下来：

- **L0 — 唯一契约与底座（`crates/bleng-core`、`crates/bleng-backend-kit`）。** 命令、DTO、事件、错误、
  `BackendGate` 与 `BleBackend` 都在 `crates/bleng-core`（含 `@blengine/bleng-core` 共享 TS 原语）；
  后端共用的 I/O watchdog、扫描过滤谓词与加锁回调投递在 `crates/bleng-backend-kit`。这里不拥有 runtime、
  actor 或 canonical BLE 状态。
- **L1 — 平台原生后端（`backends/`）。** `backends/apple`、`backends/android` 与 `backends/in-memory`
  实现 `BleBackend`，管理原生句柄、回调关联、每连接串行化 GATT I/O 与 watchdog。原生提交不等于远端送达，
  平台取消也不等于回滚。
- **L2 — 统一运行时与会话权威（`crates/bleng`）。** 单一 actor + 每条命令独立的 reservation，内置
  owner 生命周期、有界观察 lane、统一故障投影与默认关闭的 `provider`（`BackendChoice`）。
- **L3 — 薄交付边界（`crates/bleng-ffi`、`crates/bleng-wire`、`crates/bleng-server`、`integrations/*`）。**
  单一跨语言 FFI 镜像（`bleng-ffi`）驱动 Kotlin、Swift 与 React Native（ubrn JSI）；
  `bleng-wire` + `bleng-server` 驱动多客户端守护进程；`tauri-plugin-bleng` 直接基于 `bleng` 暴露
  Tauri 2 类型化命令，不绕行守护进程协议帧。

```mermaid
flowchart TD
    RN["React Native (@blengine/react-native-bleng)"] --> FFI["L3: bleng-ffi (Kotlin / Swift / JSI)"]
    Tauri["Tauri 2 (@blengine/tauri-bleng)"] --> Runtime["L2: bleng (actor、reservation、lane、provider)"]
    Daemon["CLI / 浏览器 (@blengine/bleng-wire)"] --> Server["L3: bleng-server + bleng-wire"]
    Server --> Runtime
    FFI --> Runtime
    Runtime --> Core["L0: bleng-core + bleng-backend-kit"]
    Core --> Apple["L1: backends/apple (CoreBluetooth)"]
    Core --> Android["L1: backends/android (Framework BLE + BlengSeam)"]
    Core --> Fake["L1: backends/in-memory (开发/测试模拟后端)"]
```

## 仓库结构

| 路径 | 职责 |
|---|---|
| `crates/bleng-core` | L0 canonical BLE 契约、`BackendGate`、`BleBackend` 与 `@blengine/bleng-core` TS 共享原语。 |
| `crates/bleng-backend-kit` | L0 后端公共组件：I/O watchdog、扫描过滤谓词与加锁回调投递。 |
| `crates/bleng` | L2 统一 async runtime：actor、命令 reservation、有界观察 lane、故障投影与可选 `provider`。 |
| `crates/bleng-ffi` | L3 唯一发布的跨语言 FFI 镜像（`bleng_core` + `bleng_ffi`）及其 Android AAR（`android/`）与 Apple SwiftPM（`apple/`）打包描述文件。 |
| `crates/bleng-wire`、`crates/bleng-server` | L3 守护进程客户端/服务端线协议（`@blengine/bleng-wire`）与多客户端 lease/传输承载。 |
| `backends/apple`、`backends/android`、`backends/in-memory` | L1 纯 Rust BLE 后端：`objc2` 直连 CoreBluetooth、Android Framework BLE + 薄 Java `BlengSeam`，以及确定性内存模拟电台。 |
| `testkits/bleng-testkit` | Rust 测试共用的确定性测试后端与一致性辅助工具（由 `test_layering.py` 强制限制在 dev-dep 层）。 |
| `integrations/react-native-bleng`、`integrations/flutter-bleng`、`integrations/tauri-plugin-bleng` | 框架适配器：RN（ubrn JSI）包、Flutter（`flutter_bleng`，uniffi-dart）插件与 Tauri 2 插件。 |
| `frontends/dashboard`、`frontends/scene-contract` | 共享 React + Astryx 前端面板与跨框架 TypeScript UI 测试 ID / 状态投影场景契约。 |
| `examples/desktop/cli`、`examples/tauri-quickstart`、`examples/react-native-bleng-quickstart`、`examples/flutter-bleng-quickstart` | 可运行样例：daemon/CLI、Tauri 快速开始、React Native 快速开始与 Flutter 快速开始。永不发布。 |
| `tests/scenes/`、`tests/consumers/`、`tests/peripherals/` | 跨语言场景契约（`tests/scenes/spec/`）与面板场景计划（`tests/scenes/*.json`）、自包含消费者（`react-native-bleng`、`flutter-bleng`、`tauri-bleng`、`desktop`、`packaged`）及 nRF52840 固件/一致性套件。 |
| `api-snapshots/` | 经评审的公共 API 快照（`bleng-core-{rust,kotlin,swift}.txt`、`bleng-{rust,kotlin,swift}.txt`）。 |
| `just/`、`tools/` | 模块化 Just 配方与无环分层 host 工具链（`io`、`scenes`、`platform`、`rf`、`packaging`、`abi`、`desktop`）。 |
| `docs/` | 架构、研究、测试指南和带日期的报告。 |
| `.plan/PLAN.md` | 唯一获批的架构计划与阶段门。 |

## 命名

| 名称 | 含义 |
|---|---|
| `BLEngine` / `blengine` | 产品、仓库与 `@blengine/*` 包作用域。 |
| `bleng-core` / `@blengine/bleng-core` | canonical BLE 契约、`BackendGate` 与跨端共享原语。 |
| `bleng-backend-{apple,android,in-memory}` | `backends/` 下的平台与内存模拟 `BleBackend` 实现。 |
| `bleng` | 统一 async runtime、有界观察 lane 与可选后端 provider。 |
| `bleng-ffi` | 跨语言 FFI 原生镜像（`BlengFfi` / `dev.bleng_ffi`）。 |
| `bleng-wire` / `@blengine/bleng-wire` | 守护进程客户端/服务端线协议。 |
| `@blengine/react-native-bleng` | React Native 包。 |
| `@blengine/tauri-bleng` / `tauri-plugin-bleng` | Tauri 2 前端 JS 包与 Rust 插件。 |

## 快速开始

工具链由 [pixi](https://pixi.sh) 管理：Rust、Python 和 `just` 来自 lockfile。Pixi 不安装 SDK、Xcode、
Android platform tools 或厂商调试器。

```bash
pixi install

pixi run just check     # cargo check --workspace
pixi run just test      # cargo test --workspace
pixi run just lint      # rustfmt、clippy -D warnings、ruff、just --fmt
pixi run just verify    # check + lint + 测试 + 已评审 API snapshot 与打包门禁
```

任何 recipe 都不会偷偷安装工具链、接受许可证、刷写固件、切换射频或关闭别人的 App。签名、钥匙串访问和 `sudo`
都是只能由人完成的步骤。

### 绑定与产物

```bash
pixi run just binding snapshot-check         # bleng-core + bleng 公共 API 快照校验
pixi run just binding freeze-inventory       # 重新生成 ABI freeze inventory
pixi run just package::smoke                 # 打包 npm 产物到 dist/ 并运行 packaged 消费者验证

pixi run just ffi android-bleng-build        # 暂存 Android AAR（仅静态构建）
pixi run just react-native formal-host-check # RN 包 typecheck + autolinking
pixi run just react-native api-site          # 生成 TypeDoc 站点
```

`android-bleng-build` 从不选择、安装或启动设备。设备与射频工作永远是单独且显式 lease 的步骤。

## 测试与证据

| 层级 | 证明什么 |
|---|---|
| `cargo test --workspace` | 契约、引擎、FFI、daemon 与模拟后端一致性。 |
| `cargo test -p bleng-ffi` | 导出的 UniFFI 表面、生命周期保留与 capability 句柄。 |
| `tests/consumers/` | 已发布/staged 产物（Tauri 为工作台）能在自包含宿主中编译、链接并运行。 |
| 进程内 UI 场景 | 统一的 React Native / Tauri 进程内场景运行器（`tools/rf/inproc_driver.py` + `frontends/scene-contract/`）通过文件 IPC 驱动真实 App，并回传一份回执。 |
| RF lane | 真实射频、对端和 fixture，逐次运行，并在显式 lease 下进行。 |

证据是分层记录的。构建通过、单测通过或模拟器运行都不是设备结果；一次设备结果也不是通用的射频结论。
[`docs/testing/reports/`](docs/testing/reports/) 里的历史报告保留当时的判定，新的候选另写一份，而不是改写旧的。

## 平台状态

- **Apple**（CoreBluetooth）和 **Android**（framework BLE）是活跃的生产 lane。
- **Desktop / Tauri**（macOS 优先）是活跃的样例与适配器 lane。
- **Windows**、旧版 BLESS/QEMU fixture、Android peripheral lane、独立原生 Swift/Kotlin SDK 消费者及旧版 Appium/XCTest/UiAutomator2 宿主已退役/延期，不是当前门禁。

## 文档

- 产品与阶段权威：[`.plan/PLAN.md`](.plan/PLAN.md)
- 工作规则与证据导航：[`AGENTS.md`](AGENTS.md)
- 文档地图：[`docs/README.md`](docs/README.md)
- 恢复架构（历史基线）：[`docs/architecture/bleng-recovery.md`](docs/architecture/bleng-recovery.md)
- 测试执行：[`docs/testing/README.md`](docs/testing/README.md)
- 证据账本策略：[`docs/testing/reports/README.md`](docs/testing/reports/README.md)
- React Native API 参考：[`API.md`](integrations/react-native-bleng/API.md) ·
  [`API.zh.md`](integrations/react-native-bleng/API.zh.md)
- Tauri API 参考：[`API.md`](integrations/tauri-plugin-bleng/API.md) ·
  [`API.zh.md`](integrations/tauri-plugin-bleng/API.zh.md)
- 生成的 TypeDoc 站点及其规则：
  [`docs/research/react-native/typedoc-site.md`](docs/research/react-native/typedoc-site.md)

## 参与贡献

先从 [`AGENTS.md`](AGENTS.md) 读起。简而言之：在代码所属的 crate 中修改；保持身份、lease、deadline、权限、
超时、回滚与 cleanup 契约不被削弱，不要为了让测试变绿而放松它们；未在计划中重新启用的归档 lane 不得当作当前门禁。

## 状态与不做承诺的部分

- ABI 尚未冻结。`api-snapshots/` 是评审门，不是已发布的契约。
- 尚未发布任何版本，本 README 不暗示任何 release 或冻结门已经通过。
- 本仓库记录的任何结论都限定在产生它的产物、宿主、fixture 和运行范围内。
