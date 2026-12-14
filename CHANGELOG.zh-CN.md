# 更新日志

[English](CHANGELOG.md) | 简体中文

本文件记录 BLEngine 的所有重要版本变更，遵循
[Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 与
[语义化版本](https://semver.org/lang/zh-CN/)规范。

> 执行打包发布（`just package::release`）时，会自动从本文件与
> [`CHANGELOG.md`](CHANGELOG.md) 抽取对应版本说明，拼装进 GitHub Release 正文
> （`dist/release/<version>/RELEASE.md`，英文置顶 + 中文折叠块）。

## [0.3.0] - 2026-12-15

### 新增

- React Native 和 Flutter 的 GATT 会话新增 `awaitInvalidated()`，Tauri 新增
  `awaitGattInvalidated()`。无需订阅通知即可感知数据库失效。等待超时后可以重试，连接仍有效时可重新发现服务。
- Android 13 及以上支持在订阅稳定后读取同一特征，读取结果与通知各自使用独立的值快照。
  Apple 和 Android 12 仍要求互斥访问。

### 变更

- **桌面协议升级到 11，守护进程和客户端须同步升级。** 取消操作可按 `requestId` 指定目标，
  通知值携带 `subscription`，`gattInvalidated` 标明失效的连接和会话。握手会拒绝旧协议版本。
- GATT 失效接口增加了原生符号，绑定与原生二进制须配套升级。仓库维护者请将 `blehub.local.toml`
  改名为 `blengine.local.toml`，并按新模板将本机环境变量迁移到 `BLENG_` 前缀。

### 修复

- Apple 在适配器丢失后，满足安全条件时可通过更换 CoreBluetooth 管理器恢复。旧管理器回调和迟到通知不会被新操作误认作结果。
- Android 在同一连接上完成待处理的通知清理后才接纳后续原生 I/O，其他连接可以继续工作。
- 发布检查会实际构建打包后的 SwiftPM 目录，并通过隔离的消费项目验证发布包布局。

## [0.2.1] - 2026-12-11

### 新增

- **Flutter 全面支持 SwiftPM（iOS & macOS）**：新增 `ios/flutter_bleng/Package.swift` 与
  `macos/flutter_bleng/Package.swift`（要求 Flutter `>= 3.44.0`），并引入机械生成的 C 符号锚点
  `CBlengFfiAnchor`，确保全部 336 个 Dart FFI 与生命周期回收符号在 iOS 静态链接和 Release
  死代码裁剪（`DEAD_CODE_STRIPPING = YES`）下完整保留，无需 `-force_load` 或 SwiftPM
  `unsafeFlags`。
- **纯 SwiftPM 打包与清单预览**：新增 `just package::flutter-spm-manifest`，与
  `just package::rn-spm-manifest` 一并支持将本地路径改写为指向 GitHub Release 产物
  `BlengFfiNative-<version>.xcframework.zip` 的 `.binaryTarget(url:, checksum:)` 清单。

### 变更

- **React Native 升级至 0.89.0 并切换 SwiftPM**：全仓 RN 包、Quickstart 与正式 iOS 宿主升级至
  React Native `0.89.0`（`@react-native/community-cli-plugin@0.89.0`、
  `@react-native-community/cli@21.1.2`），正式 iOS 宿主迁移至 RN 0.89 SwiftPM 自动链接
  （`BleHubBlengHost.xcodeproj` + `ReactNativeSPM`）。
- **Apple 原生暂存与头文件命名空间收口**：将静态库 XCFramework 头文件与 `module.modulemap`
  归入 `Headers/BlengFfiNative/` 命名空间，根治与 `ReactNativeHeaders.xcframework` 的构建冲突；
  RN 与 Flutter 直接共享 `.work/staged/apple-bleng` 下的同一份 `BlengFfiNative.xcframework`。
- **发布流水线升级**：`tools/packaging/dist.py`、`just/package/mod.just` 与
  `.github/workflows/release.yml` 将 Apple 打包类型由 `podspec` 全面替换为纯 `swiftpm`。

### 移除

- 彻底移除 Flutter 侧 CocoaPods 文件（`ios/flutter_bleng.podspec`、`macos/flutter_bleng.podspec`、
  `Podfile`、`Runner.xcworkspace`）以及 RN 侧 CocoaPods 宿主与工具链（`Podfile`、`Podfile.lock`、
  `Gemfile`、`ios_pod_*.{py,rb}`、`BlengFfi.podspec`、`.work/staged/apple-bleng-react-native`）。
  `integrations/react-native-bleng/BlengReactNative.podspec` 精简为 14 行纯发现占位桩，仅用于满足
  `@react-native-community/cli-config-apple@21.x` 的自动链接探测契约。

## [0.2.0] - 2026-12-10

### 新增

- **提交与推送门禁（`lefthook`）**：新增 `lefthook.yml`，接入并发 `pre-commit`（Rust/Python/Just
  格式、Ruff 检查、Mermaid 校验、版本同步、三端 API 对齐、ABI 冻结清单）与 `pre-push`（全量
  lint + 6 份 ABI 快照校验）。
- **版本单一真源化**：构建脚本与 Gradle 发布坐标（`android_aar.py`、`stage_apple.py`、
  `build.gradle.kts`、宿主 `build.gradle`）改为动态读取仓库根 `VERSION`，并在 CI / Release 流程中
  以 `just package::version-check` 强制拦截版本漂移。

### 变更

- **三端（RN / Tauri / Flutter）API 心智模型统一**：
  - **React Native**：将 `UbrnCentral` 与 `CentralFacade` 扁平化为 `CentralOwner`，无参方法收敛为
    只读属性，公开类型迁至 `src/types/`，`close()` 统一返回 `Promise<void>` 并提供 `isClosed`，
    所有拉取通道新增 `events()` `AsyncIterable`，关闭后拒绝统一投影为 `central.closed` /
    `bridge_failure`。
  - **Tauri**：`DEFAULT_TIMEOUT_MS` 对齐为 `10_000` ms，`adopt_platform` 改名为
    `begin_adopt_platform`，取消方法直接返回 `CancelOutcome`，对齐 `BondProgress` 联合类型、
    `Subscription.cancelEnable()`、`ScanLane.isScanning`、`events()`、`isBlengError`/`isBlengTimeout`
    及默认订阅模式 `platformDefault`。
  - **Flutter**：对齐 `beginAdoptPlatform`、`Subscription.cancelEnable()`、sealed `BlengBondProgress`、
    `central.closed` / `bridge_failure` 与 `10 s` 默认超时。

### 修复

- **Tauri 连接关闭竞态**：修复 `connection_end` 与订阅清理的竞态条件，并稳定 `submission_cap` CI 测试节奏。
- **Pre-push `sccache` 竞争**：在 `lefthook.yml` 的 `pre-push` 中串行化 Rust lint 与 ABI 快照任务。

### 移除

- 彻底清理旧 Nitro 桥残留（`BlengObject`、`FacadeObject`、`BlengCloseResult`、`src/pending.ts`、
  `src/create-central.ts`、`BLEHUB_NITRO_RUNTIME`）及相关文档与测试引用。

## [0.1.1] - 2026-12-08

### 变更

- **三端惯用 API 打磨**：
  - **Flutter (`flutter_bleng`)**：统一异常为 `BlengOperationException`，单次操作收敛为泛型
    `BlengOperation<T>`，引入 Dart 3 sealed 事件类与 `.events()` `Stream`、`Duration` 超时、
    `BlengScanOptions`/`BlengServiceData`，移除冗余的 `BlengCentral.initialize()`。
  - **Tauri (`@blengine/tauri-bleng`)**：错误改为继承标准 `Error` 的 `BlengError`，二进制载荷统一为
    `Uint8Array`，`beginCompanionPresence()` 返回 `CompanionPresenceLane`，新增
    `run(capability, { timeoutMs, signal })`。
  - **React Native (`@blengine/react-native-bleng`)**：二进制载荷统一为 `Uint8Array`，`beginScan()`
    参数改为可选，`watchAdapter`/`watchEnd` 改为同步返回，`shareLane().close()` 自动解绑底层通道。
- **结构化版本同步工具**：新增 `tools/packaging/bump_version.py`（`just package::bump-version`）与
  `just package::version-check`，精确同步自有清单与锁文件而不误改第三方依赖版本。

### 修复

- 修复 RN 宿主 `package-lock.json` 第三方版本号并在 `tools/tests/packaging/test_versions.py` 中增加锁文件守卫。
- 修复干净工作区上的 CI 稳定性问题（空资产表 Clippy 警告、run 窗口 mtime 排序、macOS 专属配方测试守卫及
  Tauri `MockRuntime` macOS 测试）。

## [0.1.0] - 2026-12-07

### 新增

- **首个跨平台正式版本**，基于四层 Rust BLE 架构（`L0 bleng-core` + `bleng-backend-kit`、
  `L1 backends/{apple,android,in-memory}`、`L2 bleng`、`L3 bleng-ffi` + `bleng-wire` +
  `bleng-server`）：
  - **React Native（`@blengine/react-native-bleng`）**：基于 `ubrn` JSI 桥接统一接入 iOS 与 Android。
  - **Flutter（`flutter_bleng`）**：基于 `VIDLG/uniffi-dart` + `hook/build.dart` 直连 `dart:ffi`，覆盖
    Android、iOS 与 macOS。
  - **Tauri 2（`tauri-plugin-bleng` + `@blengine/tauri-bleng`）**：原生 Rust 直连 macOS、iOS 与 Android。
  - **Desktop CLI / Daemon 与 Dashboard**：提供 `bleng-desktop` 命令行/守护进程及共享 React 控制台。
- **CI / Release / Pages 自动化**：接入多平台 GitHub Actions CI、打标自动发布 GitHub Releases
  （npm tarball、Flutter pub 归档、Android Maven AAR、Apple XCFramework、`SHA256SUMS`）及中英双语
  GitHub Pages 主页。
- **全仓中英双语文档**：补齐 52 个目录的英文与简体中文 README、三端 API 文档、Mermaid 架构图及测试指南。
