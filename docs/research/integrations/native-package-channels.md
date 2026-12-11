# 原生件怎么交付：形态选项与推荐（2026-12-06 对齐四层架构）

本文回答 [`packaging.md`](packaging.md) 中的原生件渠道决策：**Apple 的 XCFramework 与 Android 的 AAR 以什么「包」的形态交给集成方**。

前提不变：发布物是**包**，不是裸 artifact（`PLAN.md` §1.6）。`.work/staged/*` 是本机可删缓存；交付物必须是生态工具可解析、可校验、可复现的包。

## 1. 当前事实（四层架构收敛后，已核实）

| 事实 | 证据 |
|---|---|
| Apple 原生产物收敛为**单个**纯 iOS 静态库 XCFramework（`BlengFfiNative.xcframework`，2 个 iOS slice：`ios-arm64`、`ios-arm64_x86_64-simulator`，已裁掉未使用的 52 MB `macos` slice，合计 ~77 MB）+ 2 个供 RN 原生测试使用的生成 Swift 封装（`bleng_core.swift`、`bleng_ffi.swift`） | `.work/staged/apple-bleng/`（由 `just ffi::apple-bleng-package` 生成） |
| Apple 后端已完全是纯 Rust（`backends/apple`，`objc2`），历史上的 15 个 Swift 后端文件（`BleHubApple`）已删除，因此 Apple 侧**只有一个 SwiftPM 包 `BlengFfi`** | `crates/bleng-ffi/apple/Package.swift`、`dist/bleng-apple/<v>/swiftpm/BlengFfi/` |
| RN 与 Flutter iOS 均采用纯 **SwiftPM**（RN：`integrations/react-native-bleng/Package.swift` + `swiftpmConfig`；Flutter：`integrations/flutter-bleng/ios/flutter_bleng/Package.swift` + `CBlengFfiAnchor` + `macos/flutter_bleng/Package.swift`）；本地由 `stage_apple.py` 暂存 `BlengFfiNative.xcframework`（不入 npm/pub；头文件与 `module.modulemap` 命名空间化在 `Headers/BlengFfiNative/` 下，避免与 `ReactNativeHeaders.xcframework` 冲突）；CocoaPods（`*.podspec` / `Podfile`）已全仓移除 | `integrations/react-native-bleng/Package.swift`、`integrations/flutter-bleng/{ios,macos}/flutter_bleng/Package.swift` |
| Android 原生产物收敛为**单个** Maven 坐标 **`dev.blengine:bleng:0.0.1`**（~3.3 MB AAR，含 `arm64-v8a`/`x86_64` `libbleng_ffi.so`、Rust 后端 Java seam `BlengSeam` + `CompanionDeviceService` + `CentralLifetime`、以及 2 个生成的 Kotlin UniFFI 封装文件） | `.work/staged/android-bleng-maven/`、`dist/bleng-android/0.0.1/repo/` |
| RN Android 模块通过 `implementation "dev.blengine:bleng:$blengVersion"` 消费该 AAR，并用 resolve-only configuration 提取 `jni/` 给 CMake 链接 | `integrations/react-native-bleng/android/build.gradle` |
| Tauri 插件（`integrations/tauri-plugin-bleng`）在 macOS/iOS 直接 Rust 编译 `backends/apple`，不走 UniFFI；Android 侧通过 `build.rs` 的 `.android_path("android")` 附带插件 Kotlin 子工程，在仓库内直接编译 `backends/android/java`，独立消费时可回退至 `dev.blengine:bleng:$blengVersion` | `integrations/tauri-plugin-bleng/build.rs`、`android/build.gradle.kts` |

## 2. 判据

一个原生依赖「可解析」必须同时满足：

1. **生态工具能装**：Apple 侧统一使用 SwiftPM（RN 0.89+ / Flutter 3.44+ 默认通道），Android 用 Gradle/Maven。
2. **离线可复现**：固定版本 + 内容哈希（`manifest.json` + `SHA256SUMS`），不依赖开发机 `.work/`。
3. **单一版本源**：仓库根 `VERSION` 为唯一真源，`tools/tests/packaging/test_versions.py` 跨 npm / pub / Gradle / Cargo 强制对齐。
4. **内容集唯一**：RN 与 Flutter 共享同一份 `.work/staged/apple-bleng/BlengFfiNative.xcframework` 及 GitHub Release `BlengFfiNative-<v>.xcframework.zip`，不再维护第二套 CocoaPods manifest。

## 3. 选项与取舍

### Apple

| 选项 | 集成方成本 | 优点 | 代价 |
|---|---|---|---|
| **A. 单 SwiftPM 包 `BlengFfi`（XCFramework + `Package.swift`）+ `BlengFfiNative-<v>.xcframework.zip` 托管在 GitHub Release**（**已采用**） | SwiftPM `.binaryTarget(url:, checksum:)` 自动解析 | 二进制不污染 npm / pub（~77 MB 与 JS/Dart 包解耦）；RN 与 Flutter 共用一份二进制产物 | 发布态 `Package.swift` 需将本地 path 改写为 `url:` + `checksum:`（已有 `just package::{rn,flutter}-spm-manifest`） |
| **B. 把 XCFramework 直接 vendored 进 npm tarball** | 零额外配置 | 单一 tarball | npm 包暴涨至 ~77 MB，每次改一行 TS 都要重发二进制 |
| **C. 继续 `:path` 指向本仓库 `.work/staged/`** | 依赖本仓库 checkout | 开发期零托管成本 | 仅限仓库内开发/测试，不是可跨机器交付物 |

### Android

| 选项 | 集成方成本 | 优点 | 代价 |
|---|---|---|---|
| **E. 发布到 Maven 仓库（Maven Central / GitHub Packages）**（**冻结后终局**） | 配一条 `maven { url }` | 坐标与传递依赖（JNA / Coroutines）完全标准；RN 与独立消费的 Tauri Android 插件复用同一坐标 | 需要注册中心凭据与 ABI 冻结评审 |
| **F. `dist/bleng-android/<v>/repo/` 本地 Maven 仓 + GitHub Release `.tar.gz`**（**冻结前已采用**） | 解压后配 `maven { url = uri(...) }` | 离线可复现、坐标就是终局坐标 `dev.blengine:bleng`，切到 E 时集成方不改依赖声明 | 需先解压或镜像到内部私服 |
| **G. 把 AAR 塞进 npm 的 `android/libs/`** | 无 | 单一 tarball | `files()` 不传递 `jna` / `coroutines` 依赖，版本关系隐蔽 |

### Rust / Tauri 插件

- **冻结前**：`crates/*`、`backends/*` 与 `integrations/tauri-plugin-bleng` 均为 `publish = false`，通过 git tag / workspace path 消费；JS guest 层 `@blengine/tauri-bleng` 已走 `dist/` npm 线。
- **冻结后终局（对齐 Tauri v2 社区标准）**：`tauri-plugin-bleng`（含 `android/` 子工程与 ACL）发布到 **crates.io**，`@blengine/tauri-bleng`（编译后的 ESM + `.d.ts`）发布到 **npm**，消费方执行 `cargo add tauri-plugin-bleng` + `pnpm add @blengine/tauri-bleng` 即可完成桌面 + 移动集成。

## 4. `dist/` 当前交付形态

```text
dist/
  @blengine/bleng-core/0.0.1/              kind: npm     (~4.3 KB)
  @blengine/react-native-bleng/0.0.1/      kind: npm     (~201 KB, 无二进制)
  @blengine/tauri-bleng/0.0.1/             kind: npm     (~8.9 KB)
  bleng-android/0.0.1/repo/                kind: maven   (~3.3 MB, 单坐标 dev.blengine:bleng)
  bleng-apple/<v>/swiftpm/BlengFfi/        kind: swiftpm (~77 MB, 纯 iOS 2-slice XCFramework + Package.swift)
  release/<v>/                             GitHub Release 附件集（含 BlengFfiNative-<v>.xcframework.zip + SHA256SUMS + release.json + RELEASE.md）
```

## 5. 明确不做

- 不把 ~77 MB XCFramework vendored 进 npm tarball。
- 不把 AAR 塞进 `android/libs/` 破坏 Gradle 传递依赖。
- 不在 ABI 冻结与独立评审前发布任何公共注册中心（npm / pub.dev / crates.io / Maven Central）。
- 不为推迟中的 Windows / Linux 桌面提前造空包线。
