# Desktop 守护进程与 Tauri 执行指南

[English](desktop.md) · [简体中文](desktop.zh-CN.md)

本文汇总桌面 CLI/守护进程（`examples/desktop/cli`）、共享 Web 调试面板（`frontends/dashboard`）、Tauri 2 插件（`integrations/tauri-plugin-bleng`）、Tauri 最小示例（`examples/tauri-quickstart`）以及 Tauri 自动化工作台（`tests/consumers/tauri-bleng`）的构建与验证命令。

## 组件分工、二进制与环境变量速查

```mermaid
flowchart LR
    Plans["tests/scenes/*.json"] --> PW["Playwright Chrome"]
    Plans --> WB["Tauri 工作台窗口"]
    PW -->|"WS + 令牌"| SRV["bleng-desktop serve"]
    WB -->|"Tauri IPC"| PLG["tauri-plugin-bleng"]
    QS["tauri-quickstart"] -->|"Tauri IPC"| PLG
    SRV --> ENG["crates/bleng"]
    PLG --> ENG
```

| 组件表面 | 目录路径 | 二进制 / 应用标识符 | 嵌入的前端资源 |
|---|---|---|---|
| **桌面 CLI 与守护进程** | [`examples/desktop/cli`](../../examples/desktop/README.zh-CN.md) | `bleng-desktop`（`launchd`: `dev.blengine.desktop`） | [`frontends/dashboard`](../../frontends/dashboard/README.zh-CN.md) |
| **浏览器消费者 E2E** | [`tests/consumers/desktop`](../../tests/consumers/desktop/README.zh-CN.md) | Playwright Chrome 测试套件 | 连接 `bleng-desktop serve` |
| **Tauri 2 插件与前端包** | [`integrations/tauri-plugin-bleng`](../../integrations/tauri-plugin-bleng/README.zh-CN.md) | `tauri-plugin-bleng` + `@blengine/tauri-bleng` | 无（纯适配层） |
| **Tauri 快速开始示例** | [`examples/tauri-quickstart`](../../examples/tauri-quickstart/README.zh-CN.md) | `bleng-tauri-quickstart`（`dev.blengine.quickstart`） | 独立极简 `ui/dist` |
| **Tauri 自动化工作台** | [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.zh-CN.md) | `bleng-desktop-window`（`dev.blengine.workbench`） | [`frontends/dashboard`](../../frontends/dashboard/README.zh-CN.md) |

- **环境变量契约**：`BLENG_DESKTOP_BACKEND`（取 `fake` 或 `apple`，未知值直接以退出码 `2` 报错拒绝静默回退）与 `BLENG_DESKTOP_SOCKET`（`serve` 与 CLI 子命令共享的默认 Unix Socket 路径）。
- **独立 Cargo Workspace 隔离**：`integrations/tauri-plugin-bleng`、`examples/tauri-quickstart` 与 `tests/consumers/tauri-bleng` 各自拥有独立 `Cargo.toml`，避免 Tauri 庞大依赖树污染根 `Cargo.lock`。
- **Apple 链接产物目录隔离**：开启 `--features apple-backend` 的构建分别输出至 `.work/cargo-target/apple`（CLI）与 `.work/cargo-target/tauri-apple`（工作台），防止日常无 feature 构建覆盖带真实蓝牙后端的二进制。

## 1. 守护进程、CLI 与线协议门禁（`just desktop::*`）

| 命令 | 验证的契约边界 |
|---|---|
| `desktop::check` / `desktop::lint` | 对 `bleng-wire`、`bleng-server` 与 `bleng-desktop` 执行全目标编译检查与 `clippy -D warnings`。 |
| `desktop::test` | 线协议序列化往返、多客户端租约仲裁、UDS/stdio/HTTP+WS 三载体传输、严格 CSP 校验（拒绝内联 `<style>`）、扫描过滤谓词下推、在途操作独立 `cancel` 回执、单实例 Socket 占用探测及 `bleng-desktop agent install/status/uninstall` 的 `launchd` plist 校验（`plutil -lint`）。 |
| `desktop::check-apple` / `desktop::apple-build` | 启用 `apple-backend`（`backends/apple`）类型检查并编译真实 macOS CLI 至 `.work/cargo-target/apple`。 |

## 2. 共享 Dashboard 与浏览器 E2E 门禁

| 命令 | 验证的契约边界 |
|---|---|
| `desktop::web-gate` / `desktop::web-stale` | TypeScript 检查、前端单元测试（状态机 Reducer、多连接独立页签、取消与挂起态、单调断链计数、十六进制解析器、线协议夹具）、Vite + React Compiler + Astryx/StyleX 生产构建，以及基于内容哈希的 `ui-build.json` 新鲜度校验。 |
| `desktop::desktop-e2e` | 拉起真实 `bleng-desktop serve`（随机回环端口 + URL 片段令牌 + `fake` 后端），在真实无头 Chrome 中跑通 **7 条传输/安全用例**与 `tests/scenes/*.json` 中的全部 **20 条共享声明式场景计划**。 |

## 3. Tauri 插件、快速开始与工作台离线门禁（`just tauri::*`）

`pixi run just tauri::gate` 一键串行执行下方所有零硬件 Tauri 离线检查：

| 命令 | 验证的契约边界 |
|---|---|
| `tauri::assets-stale` / `tauri::icon-check` / `tauri::bundle-check` | 核验两套前端资源（`frontends/dashboard` 与 `examples/tauri-quickstart/ui`）内容新鲜度、确定性窗口图标（`.png`/`.icns`），以及两个应用的 13 项打包不变量（Bundle ID、版本号、蓝牙权限文案、非空 `frontendDist`、无内联脚本 CSP）。 |
| `tauri::plugin-check` / `plugin-test` / `plugin-lint` | 同时编译生产形态（无 `dev-fake-backend`）与开发测试形态的 `tauri-plugin-bleng`，在 `tauri::test::MockRuntime` 下覆盖全部 41 条命令与 ACL 权限集。 |
| `tauri::workbench-test` / `window-verify` / `quickstart-window-verify` | 验证单 Owner 初始化/关闭互斥契约，并扫描编译产物断言静态前端资源已通过 `custom-protocol` 真实嵌入二进制。 |
| `tauri::mobile-check <target>` / `quickstart-mobile-check <target>` | 对插件、工作台与快速开始执行 `aarch64-apple-ios` 和 `aarch64-linux-android` 交叉编译检查。 |
| `tauri::scene <name>` / `tauri::scenes` | 在真实 macOS 窗口中基于 `fake` 后端自动执行单条或全部 **20 条声明式场景**（`scan`、`scan-filter`、`cancel-connect`、`connect-failure`、`gatt`、`io`、`io-hex`、`notify`、`descriptor`、`link-facts`、`bonds`、`devices-query`、`devices-kinds`、`adopt`、`adopt-platform`、`auto-connect`、`disconnect`、`passive-disconnect`、`recovery`、`recovery-ten`），输出 `.work/desktop-scenes/<name>.json` 回执。 |
| `tauri::ios-bootstrap` / `tauri::ios-scenes` / `tauri::android-scenes` | 在 iOS 模拟器或 Android 宿主内基于 `fake` 内存后端执行全部 20 条计划（软件链路门禁，非 RF）。 |
| `binding::api-parity` | 机械校验 React Native、Tauri 与 Flutter 三端公开命令集与错误码映射严格对齐。 |

## 4. macOS CoreBluetooth 与物理 nRF52840 射频门禁

物理射频门禁须在当前会话获授权，外设交互场景需独占 1–2 块 **nRF52840 Multifunction Fault v2 + BTP** 开发板（`dk_a` / `dk_b`）：

| 命令 | 所需物理外设 | 验证的射频契约 |
|---|---|---|
| `tauri::apple-window-gate` | 无需开发板 | 编译链接真实 CoreBluetooth 的 `bleng-desktop-window` 至 `.work/cargo-target/tauri-apple` 并校验嵌入资源。 |
| `tauri::scenes-radio` | 无需开发板（仅 Mac 控制器） | 运行 `radio-ready`（`powered_on` 与双项授权）与 `radio-scan` 真实空中扫描。 |
| `tauri::radio-fixture <a\|b>` → `tauri::apple-radio-scenes` | 1 块 DK（常驻广播） | 依次跑通 `radio-connect`、`radio-gatt`、`radio-io`、`radio-write-commit` 与 `radio-reconnect`；结束后执行 `just peripheral::nrf52840-stop` 释放外设。 |
| `tauri::radio-indication` / `tauri::radio-recovery` | 1 块 DK | 验证严格 Indication 投递（`fff50000`）以及外设主动断链（`unrequested` 归因）+ 重广播重连恢复。 |
| `tauri::apple-radio-faults` | 1 块 DK（故障钩子） | 连续验证 `radio-write-reject`、`radio-ccc-enable-reject` 与 `radio-ccc-disable-reject`，同时核对 App 侧 ATT `0x0E` 回执与外设侧原值未变回执。 |
| `tauri::apple-two-peers` | 2 块 DK（`dk_a` + `dk_b`） | 运行 `radio-two-links`（双外设并发在线与单连接独立 GATT 页签状态隔离）及 `radio-two-peers`（A → B 顺序切换）。 |
| `tauri::bundle-radio-gate` / `bundle-radio-peer-gate` | 无 / 1 块 DK | 通过 macOS LaunchServices（`open -g -W -n`）启动 `.app` 应用包并核验包级 TCC 蓝牙授权回执。 |

Tauri 在物理 Android 手机与签名 iPhone 上的 18 场景射频序列（`tauri::{android,ios}-managed-sequence`）请参见 [移动端 3×2 进程内射频场景链路](mobile-scene-lanes.zh-CN.md)。

## macOS 蓝牙 TCC 权限归属规则

macOS 将蓝牙隐私授权（`kTCCServiceBluetoothAlways`）绑定到不同的责任进程主体：

| 启动方式 | TCC 蓝牙授权归属主体 | 工程注意事项 |
|---|---|---|
| 终端直接运行（`just tauri::workbench-run apple`） | **终端或 IDE 应用**（如 Terminal、iTerm、Zed） | 一旦终端已获授权，后续重新编译未签名二进制无需重复弹窗。 |
| `.app` 应用包启动（`tauri::bundle-radio-gate`） | **`.app` 的 Bundle ID + 代码签名身份** | 必须在 `Info.plist` 中声明 `NSBluetoothAlwaysUsageDescription`（由 `tauri::bundle-check` 离线守护）。 |
| 登录常驻守护进程（`bleng-desktop agent install --backend apple`） | **`launchd` 服务项**（`dev.blengine.desktop`） | `agent install` 仅写出 plist 并打印 `launchctl bootstrap` 与 `export BLENG_DESKTOP_SOCKET=...` 命令，绝不隐式替用户执行 `launchctl`。 |

手工打开 `pixi run just tauri::workbench-run apple` 验证后按 `⌘Q` 退出时，终端 `stderr` 必须打印 `bleng: resources at exit: {...}` 且所有资源计数均为 `0`。
