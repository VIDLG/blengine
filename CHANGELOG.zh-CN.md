# 更新日志

[English](CHANGELOG.md) | 简体中文

本文件记录 BLEngine 的所有重要版本变更，遵循
[Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 与
[语义化版本](https://semver.org/lang/zh-CN/)规范。

> 执行打包发布（`just package::release`）时，会自动从本文件与
> [`CHANGELOG.md`](CHANGELOG.md) 抽取对应版本说明，拼装进 GitHub Release 正文
> （`dist/release/<version>/RELEASE.md`，英文置顶 + 中文折叠块）。

## [0.4.0] - 2026-12-21

### 变更

- **精简五归档 GitHub Release 布局**：发布改为导出五个归档（`react-native-bleng-<version>.tgz`、
  `tauri-bleng-<version>.tgz`、`flutter_bleng-<version>.tar.gz`、`bleng-android-maven-<version>.tar.gz`、
  `BlengFfiNative-<version>.xcframework.zip`）以及 `SHA256SUMS` 与 `release.json`。npm 附件名去掉
  `blengine-` 前缀，各生态包名与坐标保持不变。
- **自包含 Tauri 前端包**：`@blengine/tauri-bleng` 已内含生成的类型（`guest-js/core-types.ts`）。升级时
  请移除单独的 `@blengine/bleng-core` 归档依赖及相关包管理器覆盖配置，并配套使用同版本 Git 标签或
  本地源码中的 `tauri-plugin-bleng`。
- **共享精简移动端原生二进制**：React Native 与 Flutter 共用 Apple XCFramework ZIP 和精简版
  `dev.blengine:bleng` Android AAR。AAR 不再引入 JNA 与 Kotlin 协程依赖；完整 SwiftPM 工程和生成的
  Kotlin 绑定仅供内部测试。
- **切换至 Rust/Embassy 原生 RF 测试夹具**：生产 RF 入口（`tools.rf`、ABI 冻结闭环设备步以及公开
  macOS 桌面/Tauri RF 通道）现显式路由至固定摘要的 Rust/Embassy `nrfix` 原生夹具
  （`--fixture-backend native`），旧版 `zephyr-v2` 仅保留显式 `--reference-only` 历史参考回放。
- **逐平台原生 wheel 准入核验**：`tools/fixture_runtime.py` 支持仓库内按 SHA-256 固定的 `nrfix`
  wheel（含逐平台 `cp312-abi3` 原生 wheel 的操作系统/架构标签与 macOS Mach-O CPU 头校验）。移动端故障
  复验须核对夹具运行时、固件票据、终态与应用回执；旧记录请通过历史清点入口查阅。

### 修复

- 统一修复流测试、移动端、双板、Service Changed 与 PyO3 等原生 RF runner 的 `connected` 事件校验
  （`expect_connected`），兼容并严格校验新版 `nrfix gatt` 携带的 `binding_sha256` 字段。
- 完善原生桌面断链、指示、自定义 ATT 拒绝码与恢复协调的快照串联及空闲清理复核。

## [0.3.0] - 2026-12-15

### 升级须知

- **绑定与原生二进制须配套升级。** GATT 失效接口增加了原生符号。React Native 和 Flutter 发布包的 SwiftPM
  清单已写入 Apple XCFramework 的下载地址和校验值。XCFramework 新增 macOS 12+ 支持（arm64 和 x86_64）。
  Flutter macOS 与 iOS 共用这份静态库。如果增量构建仍打包旧版 `bleng_ffi.framework` 或
  `libbleng_ffi.dylib`，请清理应用构建产物后重建。
- **桌面守护进程与客户端须同步升级。** 协议 11 拒绝旧版握手。要取消指定的连接尝试，请在 `connect` 和
  `cancel` 中传入同一个 `requestId`。通知值新增 `subscription`。收到 `gattInvalidated` 后，请丢弃
  `connection` 和 `session` 对应的旧服务与属性信息。连接本身可能仍然有效。
- **请及时消费扫描结果。** 原生扫描队列的广播积压上限从 256 条降至 64 条，字节上限仍为 256 KiB。
  溢出会结束本次观察。如果原生扫描仍在运行，请先显式停止再重启扫描。

### 新增

- React Native 和 Flutter 新增 `session.awaitInvalidated()`，Tauri 新增 `awaitGattInvalidated(connection, session)`。
  无需订阅通知即可感知 GATT 数据库失效。等待超时后可在原会话上重试。数据库失效后，若连接仍有效，请重新发现服务并显式恢复订阅。
  使用自定义 Tauri 权限清单时，请为该调用添加 `bleng:allow-gatt-invalidated`，默认和只读权限集已包含它。
- Android 13+ 支持在订阅稳定后读取同一特征。Apple 和 Android API 31–32 仍要求互斥访问。
  所有平台在启停通知期间都拒绝读取同一特征，写入可以排队。

### 变更

- Android `reportDelayMs` 从最高 5,000 毫秒放宽至完整的 32 位无符号整数范围。
  Tauri 限时扫描从引擎确认启动时开始计时，推迟调用 `waitUntilStarted()` 不再延长扫描。
- React Native 和 Tauri 在调用原生层前校验扫描参数中的数值。React Native 还会在转换前校验 MTU。
  Flutter 要求超时值为整毫秒，传入 1.5 毫秒等非整毫秒的时长会返回 `invalid_timeout`。

### 修复

- Apple 在适配器丢失后可在安全条件满足时更换 CoreBluetooth 管理器。应用需要重新获取外设、连接并订阅。
  系统持续持有旧管理器时，可能需要新建 owner。
- 为防止迟到通知被当作读取结果，Apple 平台停用通知后仍会拒绝读取同一原生特征对象。
  若重新发现仍返回该对象，请重新连接后再发现服务。
- 蓝牙开启时，Android 分别处理扫描权限和连接权限丢失事件。通知清理只阻塞受影响连接的后续原生 I/O。
- 同一扫描或通知游标上的重叠拉取会报告 `delivery.pull_busy`，已有拉取保持有效。
  暂停 Flutter 事件流时会暂停新拉取和空闲超时重试。

### 维护者须知

- 将 `blehub.local.toml` 改名为 `blengine.local.toml`，按模板迁移到 `BLENG_` 环境变量并为每块 DK 指定配置。
  RF 测试改用锁定版本的 `nrftest` 直连 BTP 运行时，移除了对 AutoPTS 和 `socat` 的依赖。
- 新增维护者指南，以一次 GATT 读取串起引擎各层。三端接入共用接口行为测试。
  发布检查会实际构建打包后的 SwiftPM 目录，并通过隔离的消费项目验证最终 npm 发布包。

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
