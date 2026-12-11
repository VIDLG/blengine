# Apple 后端与 iOS / macOS 真机验证指南

[English](apple.md) · [简体中文](apple.zh-CN.md)

## 架构与适用范围

BLEngine 在整个 Apple 生态只有**唯一一套**低功耗蓝牙实现：[`backends/apple`](../../backends/apple/README.zh-CN.md)（`bleng-backend-apple`），基于 `objc2` 用纯 Rust 直连 CoreBluetooth 实现 `bleng_core::BleBackend`，零 Swift 后端代码、零跨语言后端回调桥接，统一驱动所有 Apple 交付表面：

- **macOS 桌面 CLI 与守护进程（`bleng-desktop`）**：通过 `bleng/apple-backend` 静态链接并输出至独立目录 `.work/cargo-target/apple`。
- **Tauri 2（`tauri-plugin-bleng`）**：同时驱动 macOS 桌面窗口（`.work/cargo-target/tauri-apple`）与 iOS 宿主（`--features apple-backend`）。
- **React Native iOS（`@blengine/react-native-bleng`）** 与 **Flutter iOS / macOS（`flutter_bleng`）**：在两组件原生镜像 `BlengFfi`（`bleng_core` + `bleng_ffi`）内部通过 `Central.nativeApple` 直接装配。

## 离线与真机门禁地图

### 零硬件离线门禁（无需蓝牙电台、手机租约或证书签名）

| 命令 | 验证的契约边界 |
|---|---|
| `pixi run cargo test -p bleng-backend-apple` | 状态机、广播过滤谓词、GATT 串行队列、超时看门狗与 `restore.rs` 单元测试 |
| `pixi run just desktop::check-apple` | 校验 `bleng` 与 `bleng-desktop` 开启 `apple-backend` 特性在 macOS 上干净编译 |
| `pixi run just tauri::apple-window-gate` | 编译链接真实 CoreBluetooth 后端的 Tauri 工作台至 `.work/cargo-target/tauri-apple` 并核验前端嵌入资源 |
| `pixi run just ffi::apple-bleng-package` | 打包两组件 `BlengFfiNative.xcframework` 并审计架构切片与导出符号 |
| `pixi run just react-native::formal-host-ios-build` | 校验 `BlengFfiNative.xcframework` 在 RN 0.89+ SwiftPM iOS 模拟器工程中的完整编译链接（含 `Package.swift` 与原生单测） |
| `pixi run just flutter::macos-smoke` | 在 macOS 进程中真实加载 `libbleng_ffi.dylib`，验证 `Central.nativeApple` 启停与原生保留表 |
| `pixi run just flutter::consumer-ios-sim-build` | 验证 Flutter iOS 测试宿主与预编译 `BlengFfi` 在模拟器目标上的静态链接 |

### 真机与物理射频门禁（须在当前会话获授权并持有独占租约）

| 命令 | 验证的契约边界 |
|---|---|
| `pixi run just apple::ios-device-doctor` | 只读体检：检查 Xcode 工具链、配置的 Team ID、Apple Development 证书或现成签名 `.app` 描述文件匹配度 |
| `pixi run just react-native::formal-host-ios-device-build <udid>` | 使用本机现有签名材料构建 RN iPhone 真机候选包 |
| `pixi run just flutter::consumer-ios-device-build` | 读取本地 `blehub.local.toml` 中的 `[apple].development_team` 自动签名构建 Release Flutter `Runner.app` |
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
- 严禁将证书私钥、描述文件、设备 UDID 或 Team ID 写入 Git 跟踪文件；本机配置统一放在已忽略的 `blehub.local.toml`。

## CoreBluetooth 后台状态恢复契约

`backends/apple/src/restore.rs` 仅在宿主 `Info.plist` 的 `UIBackgroundModes` 明确包含 `bluetooth-central` 时，才将 Bundle ID 作为 `CBCentralManagerOptionRestoreIdentifierKey` 传入（缺少后台权限却请求状态恢复会导致 CoreBluetooth 直接崩溃）。Rust 判定分支单测与所有 iOS 宿主 `Info.plist` 静态契约测试（`tools/tests/platform/ios/test_ios_restoration_contract.py`）均由离线门禁强制守护；由于 iOS 仅在系统内存压力回收后由系统重拉起进程时才会触发 `willRestoreState`（人工 `devicectl` 杀进程不会触发），离线契约测试仅证明配置完备，不等同于系统后台重拉起实测。
