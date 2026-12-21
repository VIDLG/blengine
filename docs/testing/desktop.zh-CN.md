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

守护进程、CLI 和 Dashboard 需一起升级到内部线协议 v11。v10 可能忽略 `requestId`，误取消其他连接。
混用版本必须在 `hello` 握手时失败，不允许降级。公共 BLE ABI 不变。重连期间在套接字打开前点击连接，
应既不发送请求，也不在 `hello` 后留下挂起的连接尝试。

分别在守护进程和 Tauri 上验证：同一 GATT 会话内退订后重新订阅同一特征，每个 `notification`
都必须携带 `subscription`，旧订阅的缓冲值不得覆盖新值。

`connect` 和 `cancel` 的可选 `requestId` 长度为 1 至 64 个 UTF-8 字节。同一租约内，排队中或
执行中的连接不能使用相同 ID，包括重新附着后保留的自动连接。守护进程和 Tauri 对非法或重复 ID
返回非致命的 `request` 错误（`invalid_request_id` 或 `duplicate_request_id`），不回传 `requestId`，
原请求继续等待，仍可定向取消。

单次连接和自动连接都会在
`connected` 或终态 `error` 中原样返回该 ID。发送
`{"type":"cancel","operation":"connect","requestId":"a"}` 只取消尝试 `a`。
未命中时返回 `notInFlight`，不会取消其他尝试。省略 ID 时，守护进程保留原有选择顺序：
优先取消前台连接，否则取消最近提交且仍在等待的自动连接。

Dashboard 在 WebSocket 和 Tauri 上都独立跟踪每次尝试。`cancelResult` 回传 `requestId`，
取消调用失败使用 `error.cancelRequestId`，两者均不是连接终态。验证两条自动连接并发时，
取消较早的一条后，另一条仍可取消；即使另一条先成功，较早的一条也应等到自己的取消终态。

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

物理射频门禁须在当前会话获授权。外设交互场景须独占所用的每块 [nRF52840 Multifunction Fault v2 + BTP 开发板](../../tests/peripherals/nrf52840/README.zh-CN.md)（`dk_a` 或 `dk_b`）。

| 命令 | 所需物理外设 | 验证的射频契约 |
|---|---|---|
| `tauri::apple-window-gate` | 无需开发板 | 编译链接真实 CoreBluetooth 的 `bleng-desktop-window` 至 `.work/cargo-target/tauri-apple` 并校验嵌入资源。 |
| `tauri::scenes-radio` | 无需开发板（仅 Mac 控制器） | 运行 `radio-ready`（`powered_on` 与双项授权）与 `radio-scan` 真实空中扫描。 |
| `tauri::radio-fixture <a\|b>` → `tauri::apple-radio-scenes` | 1 块 DK（常驻广播） | 基础 radio 场景的 legacy/reference 入口；`radio-reconnect` 仍等待 native 多代语义。 |
| `tauri::apple-native-basic-scenes` | `dk_a` | `radio-connect`、`radio-gatt`、`radio-io`、`radio-write-commit` 的 native 候选；每个场景使用固定 Rust owner，并把关闭 snapshot 传给下一场景。 |
| `tauri::radio-indication` | `dk_a` | 使用已固定的 Rust subscription owner；[指示计划](../../tests/scenes/radio-indication.json)要求在仅支持指示的订阅路径上收到值，并完成退订交接。 |
| `tauri::radio-notification` | `dk_a` | 使用已固定的 Rust subscription owner；[通知计划](../../tests/scenes/radio-notification.json)要求在 notify 路径上收到值，并完成退订交接。 |
| `tauri::radio-recovery` | `dk_a` | 使用已固定的 Rust `nrfix end-link` owner；[恢复计划](../../tests/scenes/radio-recovery.json)要求外设主动断连，并在新连接上重新读取 GATT 值。 |
| `tauri::apple-native-peer-loss` | `dk_a` + `dk_b` | native 候选：Rust 在 A 上执行 `GAP_DISCONNECT`，核对常驻广播恢复、Central 未请求断链以及 B 的 survivor 读回。2026-12-21 最新实机证据已通过，见[peer-loss 报告](testing/reports/2026-12/2026-12-21-native-desktop-peer-loss.zh-CN.md)。 |
| `tauri::apple-radio-faults` | 1 块 DK（故障钩子） | 使用已固定的 Rust `nrfix gatt` owner，连续验证 `radio-write-reject`、`radio-ccc-enable-reject` 与 `radio-ccc-disable-reject`。 |
| `tauri::apple-radio-write-reject` | `dk_a` | 使用 Rust owner 的 `--write-error CODE`，核对调用方指定的 ATT 错误码和外设原值不变。 |
| `tauri::apple-two-peers` | 2 块 DK（`dk_a` + `dk_b`） | 使用两个已固定的 Rust owner；`radio-two-links` 检查两条连接的 GATT 页签隔离，在双链路在线时读取 A，断开 A 后读取 B，再断开 B。`radio-two-peers` 检查 A → B 顺序切换。 |
| `tauri::bundle-radio-gate` / `bundle-radio-peer-gate` | 无 / 1 块 DK | 通过 macOS LaunchServices（`open -g -W -n`）启动 `.app` 应用包并核验包级 TCC 蓝牙授权回执。 |

运行 `tauri::apple-radio-faults` 或 `desktop::apple-faults` 前，先释放自己手动启动的夹具。两个命令都为三项拒绝场景分别新建 `dk_a` 会话，将计划、日志和回执保存在 `.work/desktop-radio/faults-<uuid>/`。任一场景失败将终止序列，请检查当次会话和清理结果再重试。

Tauri 在物理 Android 手机与签名 iPhone 上的 18 场景射频序列（`tauri::{android,ios}-managed-sequence`）请参见 [移动端 3×2 进程内射频场景链路](mobile-scene-lanes.zh-CN.md)。

### DK-A 指示与恢复验收条件

先释放自己手动启动的夹具。`tauri::radio-recovery` 现在使用 [tools/desktop/native_recovery.py](../../tools/desktop/native_recovery.py)，要求显式 Rust CLI、manifest、Profile 和 Idle snapshot 摘要；native 参数缺失时在打开通道前失败。`tauri::radio-indication` 和 `tauri::radio-notification` 使用 `tools/desktop/native_subscription.py`，由一个已固定的 Rust owner 完成订阅启用、按 profile 发布值和退订协调。旧的通用 `radio-fixture` notification 模式在调用方迁移前仍明确保留为 reference。`tauri::apple-peer-loss` 仍是 legacy/reference 入口；`tauri::apple-native-peer-loss` 是 native 候选，最新实机证据已记录在[2026-12-21 报告](testing/reports/2026-12/2026-12-21-native-desktop-peer-loss.zh-CN.md)。

两个计划的 `subscription-enabled` 和最后一次窗口交接均须以本轮会话 ID 作为 `run_id`。须核对 `value-applied`，且 Dashboard 中只有目标特征行可显示冻结 profile 的值 `ef`。

- `radio-indication` 使用 `--mode indication`，订阅 `indications`（`fff50000`，`read indicate`）。在同一行退订，核对 `subscription-disabled` 和夹具的 `post-disable-triggered` 确认标记。
- `radio-notification` 使用 `--mode notification`，订阅 `updates`（`fff20000`，`read notify indicate`）。在同一行退订，核对 `subscription-disabled` 和夹具的 `post-disable-triggered` 确认标记。
- `radio-recovery` 使用 `--mode passive-disconnect`，订阅 `updates`（`fff20000`，`read notify indicate`）。收值后通过 `connected` 通知夹具断开对端。宿主确认带首条连接 ID 的 `unrequested` 结束记录、连接数归零后，发送 `resume`。夹具读回控制器状态并确认恢复广播，宿主收到确认后才重新扫描。须核对 `fault-triggered`、`recovery-ready` 和宿主回执中的确认记录。

恢复时重新扫描并连接 `RF-Test-A`，新连接 ID 必须不同。先确认特征列表为空，再重新发现 GATT。`read-only` 行（`fff30000`）在 `before_read` 中须无值。点击 `Read` 后，`recovered_value` 须精确匹配 `READ_1`（`52 45 41 44 5f 31`）。`readback_link` 和最终主动断连记录均须指向第二条连接，`link-ends` 计数必须恰为 `2`。

窗口运行前后须用同一 PID 和进程组核验夹具回执。Dashboard 回执须逐步匹配计划，资源计数全部归零，本轮夹具须正常退出。

## macOS 蓝牙 TCC 权限归属规则

macOS 将蓝牙隐私授权（`kTCCServiceBluetoothAlways`）绑定到不同的责任进程主体：

| 启动方式 | TCC 蓝牙授权归属主体 | 工程注意事项 |
|---|---|---|
| 终端直接运行（`just tauri::workbench-run apple`） | **终端或 IDE 应用**（如 Terminal、iTerm、Zed） | 一旦终端已获授权，后续重新编译未签名二进制无需重复弹窗。 |
| `.app` 应用包启动（`tauri::bundle-radio-gate`） | **`.app` 的 Bundle ID + 代码签名身份** | 必须在 `Info.plist` 中声明 `NSBluetoothAlwaysUsageDescription`（由 `tauri::bundle-check` 离线守护）。 |
| 登录常驻守护进程（`bleng-desktop agent install --backend apple`） | **`launchd` 服务项**（`dev.blengine.desktop`） | `agent install` 仅写出 plist 并打印 `launchctl bootstrap` 与 `export BLENG_DESKTOP_SOCKET=...` 命令，绝不隐式替用户执行 `launchctl`。 |

手工打开 `pixi run just tauri::workbench-run apple` 验证后按 `⌘Q` 退出时，终端 `stderr` 必须打印 `bleng: resources at exit: {...}` 且所有资源计数均为 `0`。
