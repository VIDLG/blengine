# Apple 后端与 iOS / macOS 真机验证指南

[English](apple.md) · [简体中文](apple.zh-CN.md)

## 架构与适用范围

BLEngine 在整个 Apple 生态只有**唯一一套**低功耗蓝牙实现：[`backends/apple`](../../backends/apple/README.zh-CN.md)（`bleng-backend-apple`），基于 `objc2` 用纯 Rust 直连 CoreBluetooth 实现 `bleng_core::BleBackend`，零 Swift 后端代码、零跨语言后端回调桥接，统一驱动所有 Apple 交付表面：

- **macOS 桌面 CLI 与守护进程（`bleng-desktop`）**：通过 `bleng/apple-backend` 静态链接并输出至独立目录 `.work/cargo-target/apple`。
- **Tauri 2（`tauri-plugin-bleng`）**：同时驱动 macOS 桌面窗口（`.work/cargo-target/tauri-apple`）与 iOS 宿主（`--features apple-backend`）。
- **React Native iOS（`@blengine/react-native-bleng`）** 与 **Flutter iOS / macOS（`flutter_bleng`）**：在两组件原生镜像 `BlengFfi`（`bleng_core` + `bleng_ffi`）内部通过 `Central.nativeApple` 直接装配。三份 SwiftPM 清单引用同一静态 `BlengFfiNative.xcframework`。Flutter 两端均通过生成的 `CBlengFfiAnchor` 保留符号。macOS 切片支持 macOS 12+ 的 arm64 和 x86_64。

## 离线与真机门禁地图

### 托管 macOS 与本地软件检查

[CI](../../.github/workflows/ci.yml) 在 `macos-latest` 上运行 Apple 后端单测、桌面链接检查、Dashboard 和 Tauri 检查及离线压力测试。CI 与[发布工作流](../../.github/workflows/release.yml)均通过 `pixi run -e apple-ci just` 执行 `ffi::apple-bleng-package`、`package::apple`、`package::verify` 和 `package::apple-smoke`。冒烟检查在仓库外对已打包的 SwiftPM 工程执行 iOS Simulator 和 macOS 无签名构建，不能作为物理 RF 证据。

下表还列出了各消费端的本地检查。

| 命令 | 验证的契约边界 |
|---|---|
| `pixi run cargo test -p bleng-backend-apple` | 状态机、广播过滤谓词、GATT 串行队列、超时看门狗与 `restore.rs` 单元测试 |
| `pixi run just desktop::check-apple` | 校验 `bleng` 与 `bleng-desktop` 开启 `apple-backend` 特性在 macOS 上干净编译 |
| `pixi run just tauri::apple-window-gate` | 编译链接真实 CoreBluetooth 后端的 Tauri 工作台至 `.work/cargo-target/tauri-apple` 并核验前端嵌入资源 |
| `pixi run just ffi::apple-bleng-package` | 打包两组件 `BlengFfiNative.xcframework` 并审计架构切片与导出符号 |
| `pixi run just react-native::formal-host-ios-build` | 校验 `BlengFfiNative.xcframework` 在 RN 0.89+ SwiftPM iOS 模拟器工程中的完整编译链接（含 `Package.swift` 与原生单测） |
| `pixi run just flutter::consumer-macos-build` | 清除 dylib 覆盖项后构建调试应用，按生成的锚点检查已链接的 FFI 符号 |
| `pixi run just flutter::macos-smoke` | 仅用于独立测试。在 SwiftPM 应用外显式加载 `libbleng_ffi.dylib`，验证 `Central.nativeApple` 启停与原生保留表 |
| `pixi run just flutter::consumer-ios-sim-build` | 验证 Flutter iOS 测试宿主与预编译 `BlengFfi` 在模拟器目标上的静态链接 |

### 本地签名与真机门禁

在私有受管 Mac 上执行预检、开发签名和真机测试。指定测试宿主使用本地已有凭据，钥匙串解锁和系统授权由人工完成。在指定 Mac 或 iPhone 上执行真机测试前须获授权并取得新的独占租约。各平台分别核验候选、RF 证据和清理结果。

| 命令 | 验证的契约边界 |
|---|---|
| `pixi run just apple::ios-device-doctor` | 只读体检：检查 Xcode 工具链、配置的 Team ID、Apple Development 证书或现成签名 `.app` 描述文件匹配度 |
| `pixi run just react-native::formal-host-ios-device-build <udid>` | 使用本机现有签名材料构建 RN 真机候选包 `BlengHost.app` |
| `pixi run just flutter::consumer-ios-device-build` | 读取本地 `blengine.local.toml` 中的 `[apple].development_team` 自动签名构建 Release Flutter `Runner.app` |
| `pixi run just desktop::apple-scan` / `apple-scenes` / `apple-faults` / `apple-two-peers` | Mac 内置蓝牙控制器 + 浏览器消费者对接 1–2 块物理 nRF52840 v2 BTP 开发板 |
| `pixi run just tauri::scenes-radio` / `apple-radio-scenes` / `apple-radio-faults` / `apple-two-peers` | Mac 内置蓝牙控制器 + Tauri 窗口射频场景（另有 LaunchServices 打包权限门禁 `bundle-radio-*`） |
| `pixi run just react-native::formal-host-ios-managed-sequence …` | React Native 在签名 iPhone 上的单会话批处理 18 场景真机 RF 序列 |
| `pixi run just flutter::consumer-ios-managed-sequence …` | Flutter 在签名 iPhone 上的单会话批处理 18 场景真机 RF 序列 |
| `pixi run just tauri::ios-managed-sequence …` | Tauri 在签名 iPhone 上的单会话批处理 18 场景真机 RF 序列 |

## iPhone 单会话批处理执行模型

```mermaid
flowchart LR
    S1["1. 冻结 .app 与租约"] --> S2["2. 单次安装与身份握手"]
    S2 --> S3["3. 连续跑 N 个 BTP 场景"]
    S3 --> S4["4. verify_ios_session"]
```

托管 iOS 序列通过 `open_ios_session` 开启**单一应用会话**：全序列仅执行一次签名 `.app` 哈希冻结、`devicectl` 安装启动、`IosRadioLease`（`SCAN_OBSERVATION_SCOPE`）加锁、屏幕亮屏检查与原生挑战随机数绑定。每条场景依然各自启动独立的 `DirectFixture` BTP 会话并生成独立封存包（`phone_status=borrowed`）；序列收尾时写出 `session.json`，并由 `verify_ios_session` 联合核验会话与所有子场景证据包。详细设计见 [`ios-scene-batching.md`](../research/react-native/ios-scene-batching.md)。

## 开发者签名预检与钥匙串纪律

[`tools/platform/ios/preflight.py`](../../tools/platform/ios/preflight.py) 将只读环境体检与构建执行严格分离，绝不修改钥匙串、注册设备或请求 Apple 账号：

```sh
pixi run just apple::ios-device-doctor
pixi run just apple::ios-device-doctor prebuilt "$SIGNED_IOS_APP" "$IOS_UDID"
pixi run just apple::unlock-login-keychain   # 仅在构建新签名包时由人工输入密码解锁一次钥匙串
```

- `build-signing` 模式直接解析本地公钥证书的 X.509 Team OU（`2.5.4.11`）核对开发者身份，绝不靠证书名称括号后缀猜测 Team ID。
- `prebuilt` 模式离线校验已签名 `.app` 的内容指纹、签名完整性，以及 `application-identifier` / `get-task-allow` 与未过期开发描述文件的匹配度（遵循 Apple TN2415）。
- 严禁将证书私钥、描述文件、设备 UDID 或 Team ID 写入 Git 跟踪文件；本机配置统一放在 Git 已忽略的 `blengine.local.toml`。

## CoreBluetooth 后台状态恢复契约

`backends/apple/src/restore.rs` 仅在宿主 `Info.plist` 的 `UIBackgroundModes` 明确包含 `bluetooth-central` 时，才将 Bundle ID 作为 `CBCentralManagerOptionRestoreIdentifierKey` 传入（缺少后台权限却请求状态恢复会导致 CoreBluetooth 直接崩溃）。Rust 判定分支单测与所有 iOS 宿主 `Info.plist` 静态契约测试（`tools/tests/platform/ios/test_ios_restoration_contract.py`）仅验证配置。

根据 [Apple TN3115](https://developer.apple.com/documentation/technotes/tn3115-bluetooth-state-restoration-app-relaunch-rules)，应用崩溃或被系统从内存中移除后，均有资格由系统在后台重新拉起。应用必须有待处理的 Core Bluetooth 请求，且对应的蓝牙事件必须实际发生。仅凭崩溃无法保证恢复。用户强制退出应用和在“设置”中切换蓝牙电源另有规则，详见 TN3115，尤其是注 5 对 iOS/iPadOS 26 上 AccessorySetupKit 的说明。用 `devicectl` 终止进程或手动启动应用均无法证明 iOS 已调用 `centralManager(_:willRestoreState:)`。

## 需单独授权的 iPhone 真机探针

这两项独立实验不属于托管序列或发布门禁。仅限专用测试 iPhone 和 DK-A，运行前须分别取得新的独占租约。**严禁使用用户设备。** 须明确授权射频操作、安装、夹具启动以及下文所选的具体操作。常规射频授权不涵盖切换手机蓝牙电源、更改权限或使应用崩溃。系统授权弹窗只能由人工处理，遇阻即停，严禁自动确认或绕过。

使用对应平台的已签名测试宿主及已核验的目录树哈希，每次尝试使用新的输出目录。`--timeout` 以秒计。Tauri 恢复探针默认 360 秒，要求大于 0 且不超过 2400 秒。RN 设置探针为开关还原、应用激活、回执确认和清理预留时间，默认 830 秒，要求大于 730 且不超过 2400 秒，开始场景 IPC 时仍须剩余至少 730 秒。保留完整尝试目录，包括 `plan.json`、`result.json`、`manifest.json`、会话证据和 `a-close.json`。原始失败以及设置还原、应用清理、夹具关闭或租约释放中的任何失败均须如实记录。判定成功前须检查 `cleanup_errors` 并核实清理完成。不得操作归属不明的进程。

### Tauri • 待处理连接与系统重新拉起

```sh
pixi run python -m tools.rf.probe_ios_restore --surface tauri --platform ios --probe restore \
  --device "$IOS_UDID" --app "$SIGNED_IOS_APP" --app-tree-sha256 "$APP_TREE_SHA256" \
  --dk-a-identity "$DK_A_IDENTITY" --output "$NEW_OUTPUT" \
  --authorize-install --authorize-fixture-start --authorize-owned-crash
```

崩溃授权仅限向当前租约下刚核实身份的 Tauri 测试进程尝试发送**一次** `SIGABRT`。探针暂停 DK-A 广播，确认连接请求仍在等待，将宿主切至后台，再次核实进程归属后才发送信号。须证明原进程已消失，之后才恢复广播。等待 iOS 自动拉起宿主，禁止手动启动。

本次运行的 `boot` 与 `callback` 回执必须来自同一个仍存活的新进程，PID 与启动标识均须区别于原进程。启动记录中的保留外设数须为零，后端 `willRestoreState` 回调须报告恰好一个保留外设。仅有启动记录既无法证明恢复，也不能授权终止新进程。须核实 DK-A 唯一对端断开、夹具被动关闭、所属应用清理和租约释放。仅凭回调无法证明应用层已接管外设。

### React Native • 原 owner 上的中断与恢复（same-owner）

```sh
pixi run python -m tools.rf.probe_ios_loss --surface rn --platform ios --probe "$LOSS_PROBE" \
  --device "$IOS_UDID" --app "$SIGNED_IOS_APP" --app-tree-sha256 "$APP_TREE_SHA256" \
  --dk-a-identity "$DK_A_IDENTITY" --output "$NEW_OUTPUT" --xctestrun "$XCTESTRUN" \
  --authorize-install --authorize-fixture-start --authorize-settings-cycle
```

每次仅选择一项已明确授权的“设置”开关操作。`radio` 切换**整机**蓝牙电源，`permission` 仅切换 RN 测试宿主已有的蓝牙权限。须提供已签名“设置”界面测试运行器对应的现有 `.xctestrun` 文件。仅在明确核实目标开关初始为**开启**时执行，初始关闭或状态不明时立即停止。操作前须由 `hold-verify.json` 证明 DK-A 已连接，`settings.json` 须记录运行器成功退出且依次出现 `initial-on` → `observed-off` → `restored-on`。无法核实开关已恢复时，须记录失败并交由人工复核。

按[恢复证据](../architecture/README.zh-CN.md)区分 owner、管理器和连接。保留同一 `Central`，显式重连须有新 `ConnectionId`。原生管理器是否换代需要独立证据。进程退出后的新启动单列为 fresh-process。

重新激活前须确认原进程仍在，并核验本次运行的四步 `receipt.json`（`open` → `hold-verify` → `recover` → `close`）。须验证前后在同一 DK-A 上读到相同的只读值，旧连接以 `unrequested` 结束，适配器先进入 `poweredOff` 或 `unavailable`，再回到 `poweredOn` 且扫描与连接均已授权，随后建立新连接并在关闭后实现资源归零。确认进程死亡须保留 `absence.json` 和进程清单。即使开关已恢复开启，该次尝试仍须记为失败。
