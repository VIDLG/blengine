# Apple 与 Android 原生包的交付渠道

本文记录 RN 与 Flutter 如何共用 Apple XCFramework 和 Android AAR。按 [PLAN.md](../../../.plan/PLAN.md) §1.6，`.work/staged/` 只缓存本机构建输入，集成方通过 SwiftPM 和 Maven 解析、校验原生依赖。

已发布的 `v0.3.0` 附件保持原样。从下一次 GitHub Release 起，六个公开归档中，五个 SDK 归档包含两个共享原生依赖：`BlengFfiNative-<v>.xcframework.zip` 和 `bleng-android-maven-<v>.tar.gz`。第六个归档 `bleng-desktop-<v>-macos-arm64.tar.gz` 是[独立 CLI](../../../apps/bleng-cli/README.zh-CN.md)，不参与 SDK 装配。包标识不变，不提供独立 Swift/Kotlin SDK。完整附件清单见[打包布局](packaging.md) §3。

## 1. 原生依赖与测试输入

| 事实 | 证据 |
|---|---|
| Apple 共用一个静态 `BlengFfiNative.xcframework`，包含 iOS 真机（arm64）、iOS Simulator（arm64、x86_64）和 macOS 12+（arm64、x86_64）三个切片。另有两个供原生测试使用的生成 Swift 封装（`bleng_core.swift`、`bleng_ffi.swift`） | [打包脚本](../../../tools/packaging/apple_uniffi.py) 与 [SwiftPM 清单](../../../crates/bleng-ffi/apple/Package.swift) |
| [Apple 后端](../../../backends/apple/) 在 Rust 中通过 `objc2` 调用 CoreBluetooth。完整 `BlengFfi` SwiftPM 工程保留在 `dist/` 中，仅供本地和 CI 测试。RN 与 Flutter 直接引用二进制目标 `BlengFfiNative` | `dist/bleng-apple/<version>/swiftpm/BlengFfi/` |
| RN iOS 和 Flutter iOS、macOS 通过 SwiftPM 链接上述静态库。Flutter 两端均由生成的 `CBlengFfiAnchor` 保留符号，`libbleng_ffi.dylib` 仅供显式指定的独立测试使用。头文件和 `module.modulemap` 位于 `Headers/BlengFfiNative/`，避免与 `ReactNativeHeaders.xcframework` 冲突。RN 的 podspec 仅供 CLI 发现 | [RN](../../../integrations/react-native-bleng/Package.swift)、[Flutter iOS](../../../integrations/flutter-bleng/ios/flutter_bleng/Package.swift)、[Flutter macOS](../../../integrations/flutter-bleng/macos/flutter_bleng/Package.swift) |
| `dev.blengine:bleng:<v>` 精简 AAR 含 `arm64-v8a` 和 `x86_64` 的 `libbleng_ffi.so`、`backends/android/java` 的 Java 接缝 `BlengSeam` 和 `CompanionDeviceService`、`crates/bleng-ffi/java` 的 `CentralLifetime`。生成的 Kotlin 绑定与 JNA 仅供内部测试 | [AAR 构建配置](../../../crates/bleng-ffi/android/bindings/build.gradle.kts) |
| RN 与 Flutter 的 Android 模块均声明 `implementation "dev.blengine:bleng:$blengVersion"`。RN 另从 AAR 提取 `jni/` 给 CMake 链接 | [RN](../../../integrations/react-native-bleng/android/build.gradle)、[Flutter](../../../integrations/flutter-bleng/android/build.gradle) |
| Tauri 在 macOS、iOS 和 Android 上直接装配 Rust 后端。Android 子工程依次查找显式指定的 Java 源码目录、插件内的源码和仓库的 `backends/android/java`。找不到接缝时构建失败，禁止回退到含 `libbleng_ffi.so` 的 AAR | [插件构建脚本](../../../integrations/tauri-plugin-bleng/build.rs)、[Android 子工程](../../../integrations/tauri-plugin-bleng/android/build.gradle.kts) |

## 2. 判据

1. Apple 端统一使用 SwiftPM，Android 端通过 Gradle 解析 Maven 坐标。
2. 本地包通过 `manifest.json` 记录输入和产物。公开附件按 `release.json` 核对版本与文件名，按 `SHA256SUMS` 校验内容。
3. `tools/tests/packaging/test_versions.py` 按根目录的 `VERSION` 校验 npm、pub、Gradle 和 Cargo 版本。
4. [暂存脚本](../../../tools/react_native/stage_apple.py) 从 `.work/staged/apple-bleng/BlengFfiNative.xcframework` 为 RN iOS、Flutter iOS 和 Flutter macOS 准备同一份二进制。

## 3. 选项与取舍

### Apple

| 选项 | 集成方成本 | 优点 | 代价 |
|---|---|---|---|
| **A. 在 GitHub Release 托管 `BlengFfiNative-<v>.xcframework.zip`**（**已采用**） | SwiftPM `.binaryTarget(url:, checksum:)` 自动解析 | RN 和 Flutter 三份发布清单锁定同一 ZIP 与校验和，npm / pub 包不内嵌二进制 | `just package::release` 将三份清单中的本地路径改为 ZIP 的 URL 和校验和 |
| **B. 把 XCFramework 直接 vendored 进 npm tarball** | 零额外配置 | 单一 tarball | 每次改一行 TS 都要随 npm 包重发全部切片 |
| **C. 在 `Package.swift` 中使用本地路径 `apple/BlengFfiNative.xcframework`** | 依赖本仓库 checkout | 开发期零托管成本 | 仅限仓库内开发/测试，不是可跨机器交付物 |

### Android

| 选项 | 集成方成本 | 优点 | 代价 |
|---|---|---|---|
| **E. 发布到 Maven 仓库（Maven Central / GitHub Packages）**（待评审） | 配一条 `maven { url }` | RN 与 Flutter 可沿用同一坐标 | 需先冻结 ABI 并单独评审发布 |
| **F. 本地 Maven 仓 `dist/bleng-android/<v>/repo/` 与发布附件 `bleng-android-maven-<v>.tar.gz`**（采用） | 解压后将 Gradle 指向 Maven 仓库根目录 | RN 与 Flutter 通过 `dev.blengine:bleng` 解析同一个 AAR 和版本元数据 | 需先解压或镜像到内部私服 |
| **G. 把 AAR 塞进 npm 的 `android/libs/`** | 无 | 单一 tarball | `files()` 绕过 Maven 版本元数据，难以核对两端使用的原生版本 |

### Rust / Tauri 插件

- `tauri-bleng-<v>.tgz` 只提供 `@blengine/tauri-bleng` guest，内含生成类型。完整接入还需从同版本 Git 标签或本地路径引入 [`tauri-plugin-bleng`](../../../integrations/tauri-plugin-bleng/Cargo.toml)，选定后端（Apple 启用 `apple-backend`，Android 自动链接）并授予所需的 Tauri ACL 权限。插件不使用移动端 UniFFI 二进制。
- **冻结后**，Rust 插件与 JS guest 在 crates.io 和 npm 的双源发布仍需独立评审。

## 4. `dist/` 当前交付形态

`package::all` 生成 RN、Tauri guest 两个 npm 包和 `flutter_bleng`。`package::maven` 与 `package::apple` 分别准备 `bleng-android` 仓库和 `bleng-apple` 测试工程。`package::release` 从后者只导出 XCFramework ZIP。

> **历史测量**　`0.0.1` 的 `@blengine/bleng-core`、`@blengine/react-native-bleng` 和 `@blengine/tauri-bleng` 分别约为 4.3 KB、201 KB 和 8.9 KB，`dev.blengine:bleng:0.0.1` AAR 约为 3.3 MB。

## 5. 明确不做

- 不把 XCFramework 内嵌到 npm 或 pub 包。旧版纯 iOS 双切片约 77 MB，曾裁掉约 52 MB 的 macOS 切片。这两项历史测量不能用于估算当前包大小。
- 不把 AAR 塞进 `android/libs/` 绕过 Maven 元数据。
- 不在 ABI 冻结与独立评审前发布任何公共注册中心（npm / pub.dev / crates.io / Maven Central）。
- 不为推迟中的 Windows / Linux 桌面提前造空包线。
