# 包的形态、构建阶段与打包布局

## 0. 前提

- 按 [PLAN.md](../../../.plan/PLAN.md) §1.6，已发布的 `v0.3.0` 附件保持原样。本工作树的布局从下一次 GitHub Release 起生效，包标识不变。正式附件为六个归档及 `release.json`、`SHA256SUMS`。前五个是 SDK 归档（RN、Tauri guest、Flutter 及 RN 与 Flutter 共用的两个原生归档）；第六个是独立的 macOS arm64 CLI。样例、测试宿主和独立 Swift/Kotlin SDK 均不发布。
- 原生渠道取舍与尺寸记录见 [`native-package-channels.md`](native-package-channels.md)，对外坐标系命名见 [`package-naming.md`](package-naming.md)。
- 发版要求、验证门禁与命令顺序见 [§6 发版要求与流程](#6-发版要求与流程)。

## 1. 产物生成与打包的五个阶段

本文的 `L0` 至 `L4` 仅标记打包阶段。`L4` 中的 Dashboard 构建结果也是 CLI 的嵌入资源。Rust 运行时的四层架构另按 `L0` 至 `L3` 划分。

```mermaid
flowchart TD
    L0["L0 生成绑定与 ACL (ts-rs / ubrn / uniffi-dart / uniffi-bindgen / Tauri ACL)"]
    L1["L1 暂存原生构建输入 (.work/staged/ 下的 dev.blengine:bleng AAR 与 BlengFfiNative.xcframework)"]
    L2["L2 打包 (dist/ 下的 npm、pub、Maven、SwiftPM 和 CLI)"]
    L3["L3 导出发布附件 (dist/release/)"]
    L4["L4 插件与内部 UI (tauri-plugin-bleng Cargo + android/ + dashboard 缓存)"]

    L0 --> L1
    L0 --> L2
    L1 --> L2
    L2 --> L3
    L0 --> L4
    L4 -->|Dashboard| L2
```

| 打包阶段 | 产出物 | 生成 / 校验入口 | 是否入 git | 是否入 `dist/` |
|---|---|---|---|---|
| **L0 生成绑定与 ACL** | `crates/bleng-core/ts/index.ts`、`crates/bleng-wire/ts/index.ts`（`ts-rs`）<br>`integrations/react-native-bleng/{src/generated,cpp/generated,cpp/includes}` + `SHA256SUMS`（`ubrn`）<br>`integrations/flutter-bleng/lib/src/generated/` 和两端的 `CBlengFfiAnchor`<br>`api-snapshots/bleng-{core-,}{rust,kotlin,swift}.txt`（`uniffi-bindgen`）<br>Tauri 插件 ACL（`build.rs` 读 `commands.txt` 编译期生成） | `just binding::ts-generate` / `ts-check`<br>`just react-native::ubrn-generate` / `ubrn-generated-check`<br>`just flutter::generated-check`<br>`just binding::snapshot-check` & `freeze-inventory-check`<br>`just tauri::plugin-check` | **是**（除编译期 ACL 外），消费者不跑生成器 | 框架绑定与 Tauri guest 所需的生成类型随包进入，core 和 wire 的 TS 工程及 API 快照留在仓库内 |
| **L1 暂存原生构建输入** | `.work/staged/android-bleng-maven`（`dev.blengine:bleng` 单 AAR，打包描述在 `crates/bleng-ffi/android/`）<br>`.work/staged/apple-bleng`（`BlengFfi` SwiftPM + `BlengFfiNative.xcframework`，打包清单在 `crates/bleng-ffi/apple/Package.swift`） | `just ffi::android-bleng-build`（[android_aar.py](../../../tools/packaging/android_aar.py)）<br>`just ffi::apple-bleng-package`（[apple_uniffi.py](../../../tools/packaging/apple_uniffi.py)）<br>`just react-native::stage-apple-bleng`（[stage_apple.py](../../../tools/react_native/stage_apple.py)） | **否**（本机可删缓存） | 经 `package::maven` / `package::apple` 转成 L2 包 |
| **L2 打包** | RN 和 Tauri guest 两个 npm 包、一个 Flutter pub 包、本地 Maven 仓库、供测试的完整 SwiftPM 工程和 macOS arm64 CLI 归档。完整路径见 §3 | `just package::all` / `maven` / `apple` / `desktop-cli`<br>`just package::verify` / `stale` / `stale-strict` / `smoke` / `gate` | **否**（`**/dist/` 忽略，可随时确定性重建） | **是** |
| **L3 导出发布附件** | `dist/release/<v>/` 包含 §3 所列六个归档、索引、校验和与发布正文 | `just package::release` | **否** | 位于 `dist/release/` |
| **L4 插件与内部构建** | `integrations/tauri-plugin-bleng`（独立 Cargo workspace + `android/` Gradle 子工程）<br>`frontends/dashboard/dist`、`examples/tauri-quickstart/ui/dist` | `just tauri::gate`<br>`just desktop::web` / `just tauri::quickstart-ui`（`tools/desktop/assets.py` 内容指纹） | 仅插件源码入 git，UI 构建目录忽略 | **否**（Rust 插件发布仍需评审） |

### 1.1 Swift / Kotlin UniFFI 绑定的用途

`backends/apple` 通过 `objc2` 调用 CoreBluetooth。`backends/android` 在 Rust 中处理 BLE 状态与逻辑，通过 `BlengSeam.java` 和 `CompanionDeviceService.java` 接入 Android。

| 消费场景 | 是否调用 Swift / Kotlin UniFFI 绑定？ | 实际链接物 |
|---|---|---|
| **Tauri（macOS / iOS / Android）** | **不用** | 插件依赖 `bleng` 和 `bleng-core`，通过 `init(BackendChoice)` 直接装配 Rust 后端。Android 子工程从源码编译 Java 接缝，不链接 UniFFI 镜像。 |
| **React Native（`ubrn` JSI）** | **生产运行时不用** | `ubrn` 生成的 C++ JSI 绑定直接调用 `bleng-ffi` 的 C ABI。iOS 通过 `NativeBlengBridge.mm` 安装桥接并静态链接 `BlengFfiNative`，Android 通过 JNI 桥接并链接 AAR 中的 `libbleng_ffi.so`。 |
| **Flutter（Dart FFI）** | **生产运行时不用** | Android 使用 AAR 中的 `.so`。iOS 和 macOS 12+（arm64、x86_64）通过 SwiftPM 静态链接同一个 `BlengFfiNative.xcframework`，两端均用生成的 `CBlengFfiAnchor` 保留符号。`libbleng_ffi.dylib` 仅供显式指定的独立测试使用。 |
| **内部原生测试** | **需要** | Swift 测试从完整 SwiftPM 工程导入 `BlengFfi`。生成的 Kotlin 绑定和 JNA 仅供内部测试，均不随 AAR 分发。 |

RN 与 Flutter 共用预编译二进制，集成方无需安装 Rust 或 NDK。精简的 `dev.blengine:bleng` AAR 包含 Java 接缝、生命周期支持和 `libbleng_ffi.so`。`api-snapshots/` 中的六份快照用于评审 Rust、Kotlin 与 Swift 的 API 变化，ABI 尚未冻结。

> 内部 Kotlin 绑定的命名仍有历史差异。快照使用的 `uniffi.toml` 将 core 包命名为 `dev.bleng_core.ffi`，Android 测试使用的 `crates/bleng-ffi/android/uniffi.bleng.android.toml` 则指定 `dev.bleng_core` 和 `dev.bleng_ffi`。调整包名须经 Phase 5 ABI 评审，不可静默刷新快照。

## 2. 「自包含」与 `files` 白名单

以 RN 包为例，消费方需要能编译桥接代码并解析原生依赖。

| 层 | 内容 | 当前状态 |
|---|---|---|
| **可编译自包含** | JS/TS API、TypeScript spec、生成的 `cpp/` + `src/generated/` ubrn glue、iOS ObjC++ 桥（`ios/`）+ `Package.swift`、Android 源码/CMake/Gradle 脚本、文档 | **已用 `files` 白名单 + `tools/packaging/dist.py` 双重守卫** |
| **原生依赖可解析** | iOS 通过 SwiftPM 引用 `BlengFfiNative`，Android 通过 Maven 引用 `dev.blengine:bleng` AAR | 本地构建用暂存产物，发布附件见 §3 |

1. 每个 npm 包用 `files` 白名单排除维护者工具与缓存（例如 `integrations/react-native-bleng` 的 `scripts/`、`ubrn.config.yaml`、`ubrn.uniffi.toml`、`site/`、`android/.cxx`、`android/.gradle`、`apple/` symlink 均在白名单之外）。[RN 白名单](../../../integrations/react-native-bleng/package.json) 中的 `BlengReactNative.podspec` 仅供 CLI 自动链接发现，iOS 构建使用 SwiftPM。
2. `tools/packaging/dist.py` 解包后检查构建文件（`Package.swift` / `.gradle` / `.kts` / `.json` / `.pom` / `.module` / `CMakeLists.txt`），拒绝指向开发机或仓库的路径。检查范围包括 `/Users/`、`/home/`、`/private/var/folders/`、`C:\Users\`、`.work/`、`/../../`。
3. 打包 `maven` / `swiftpm` 时自动过滤 `.DS_Store`、`__MACOSX`、`.AppleDouble`、`.swiftpm`、`.build`、`build`，以及内部 staging 指纹/标记（`.bleng-fingerprint.json`、`*.flavor`）。
4. `@blengine/bleng-core` 是 wire 与 dashboard 共用的内部 TS 源码。`@blengine/bleng-wire` 定义守护进程与 dashboard 间的协议。两个内部包都没有单独的打包任务。`pixi run just binding::shared-js-update` 从 `crates/bleng-core/ts/index.ts` 生成 `integrations/tauri-plugin-bleng/guest-js/core-types.ts`，由 `binding::shared-js-check` 检查。`@blengine/tauri-bleng` 随包携带该文件，无 core 传递依赖。

## 3. `dist/` 输出目录与交付物清单

`<version>` 与 `<v>` 都取自根目录 `VERSION`，不含 Git 标签前缀 `v`。开发用 `.tgz` 在 `dist/@blengine/<name>/<version>/` 保留 pnpm 原生的 `blengine-` 前缀。发布导出时只去掉文件名前缀，包名仍含 `@blengine/`。

```text
dist/
  @blengine/react-native-bleng/<version>/  # kind: npm（RN ubrn JSI 桥，不含原生大二进制）
    blengine-react-native-bleng-<version>.tgz
    manifest.json
  @blengine/tauri-bleng/<version>/         # kind: npm（Tauri guest 与生成类型）
    blengine-tauri-bleng-<version>.tgz
    manifest.json
  flutter_bleng/<version>/                  # kind: pub（Flutter Dart FFI 插件）
    flutter_bleng-<version>.tar.gz
    manifest.json
  bleng-android/<version>/                 # kind: maven（本地 Maven 仓库，单坐标 dev.blengine:bleng）
    repo/dev/blengine/bleng/<version>/…
    manifest.json
  bleng-apple/<version>/                   # 完整 SwiftPM 工程，仅供本地和 CI 测试
    swiftpm/BlengFfi/
    manifest.json
  bleng-desktop/<version>/                # kind: cli（独立 macOS arm64 可执行程序）
    bleng-desktop-<v>-macos-arm64.tar.gz
    manifest.json
  release/<version>/
    react-native-bleng-<v>.tgz
    tauri-bleng-<v>.tgz
    flutter_bleng-<v>.tar.gz
    bleng-android-maven-<v>.tar.gz
    BlengFfiNative-<v>.xcframework.zip
    bleng-desktop-<v>-macos-arm64.tar.gz
    SHA256SUMS
    release.json
    RELEASE.md                             # GitHub Release 正文，不作为附件上传
```

[`apps/bleng-cli`](../../../apps/bleng-cli/README.zh-CN.md#下载与运行) 的 Cargo 包 `bleng-desktop-cli` 生成唯一的 `bleng-desktop`。第六个归档不是临时 Actions 产物，也不是 SDK 依赖。解压目录 `bleng-desktop-<v>-macos-arm64/` 只含该可执行文件、`README.md`、`LICENSE` 和 `manifest.json`。程序内嵌 Dashboard 和 MCP，未做分发签名或公证。用同次发布的 `SHA256SUMS` 和 `shasum -a 256` 校验归档后再解压。`release.json` 列出六个归档，`SHA256SUMS` 覆盖这些归档和 `release.json`。

`bleng-apple` 完整工程保留在 `dist/` 中。Apple 原生 SDK 附件只有 XCFramework ZIP。Android 集成方解压 Maven 仓库归档后，将 Gradle 指向仓库根目录即可解析 `dev.blengine:bleng`。

Tauri 归档只含 guest。宿主还需从同版本 Git 标签或对应源码路径引入 [`tauri-plugin-bleng`](../../../integrations/tauri-plugin-bleng/README.zh-CN.md)，注册插件并授予所需的 Tauri ACL 权限。Apple 启用 `apple-backend`，Android 目标自动链接后端。Tauri 不使用移动端 UniFFI 二进制。

| 作用 | 位置 / 命令 |
|---|---|
| 打包 RN、Tauri guest 与 Flutter | `just package::all`（`package::rn` / `package::tauri-guest` / `package::flutter`） |
| 打包 Android Maven 本地仓 | `just package::maven` 读取 `.work/staged/android-bleng-maven` |
| 打包供本地与 CI 测试的 Apple SwiftPM 树 | `just package::apple` 读取 `.work/staged/apple-bleng` |
| 在 macOS arm64 构建并打包标准 CLI | 准备好 Dashboard 依赖后执行 `pixi run just desktop::cli-release`，再执行 `pixi run just package::desktop-cli` |
| 导出完整 GitHub Release 附件集 | 六项输入齐备后执行 `just package::release`；`package::all` 不构建 CLI |
| 预览发布态 RN / Flutter `Package.swift`（`url:` + `checksum:`） | `just package::rn-spm-manifest` / `just package::flutter-spm-manifest` |
| 离线自洽校验（包 + Release） | `just package::verify` / `just package::gate`（已挂进 `just verify`） |
| 内容级新鲜度判定（不写 `dist/`） | `just package::stale` / `just package::stale-strict` |
| 产物级下游安装 + `tsc` + `jest` | `just package::smoke`（[tests/consumers/packaged/](../../../tests/consumers/packaged/README.md)） |
| 打包工具与边界/版本单测 | `just package::test`（[tools/tests/packaging/](../../../tools/tests/packaging/)） |
| CI 干净环境自动验证 | [Linux 打包](../../../.github/workflows/packages.yml)、[托管 macOS 软件检查与无签名 Apple 打包](../../../.github/workflows/ci.yml)、[发布工作流](../../../.github/workflows/release.yml) |

### 3.1 「换一台机器也能用」的证明（`package::smoke`）

`just package::smoke` 先运行 `package::all`，再由[消费检查脚本](../../../tools/packaging/release_smoke.py) 在临时目录中为 `tests/consumers/packaged/` 安装 RN 与 Tauri guest 两个开发用 `.tgz`，执行 `tsc --noEmit` 和 `jest --runInBand`。检查不依赖仓库源码别名、Jest 映射或 core 包覆盖规则。它不覆盖 Flutter、Tauri Rust 插件或原生二进制装配。

- `just package::apple-smoke` 将已打包的 `BlengFfi` 拷贝至仓库外，使用独立的 Xcode 缓存做 iOS Simulator 和 macOS 无签名构建。CI 和发布工作流均在 `macos-latest` 上执行此项。开发签名、真机和 RF 门禁由[私有受管 Mac 本地执行](../../testing/apple.zh-CN.md)。`BlengFfiModules` 由打包器按同一组件清单生成，转引 `Headers/BlengFfiNative/` 中的头文件，避免依赖宿主手加搜索路径。
- `package::desktop-cli` 对受信任的本机构建检查 macOS arm64、CoreBluetooth 链接、版本、MCP 帮助与 fake 握手。标准构建不含实验室参数；启用 `lab` 的开发构建不得用于发布。[打包器](../../../tools/packaging/desktop_cli.py) 校验归档时只读取内容并核对成员、权限、摘要和元数据，不运行下载的程序。
- `just package::release` 先生成唯一的 `BlengFfiNative-<v>.xcframework.zip`，再将该 ZIP 的 URL 和 SHA-256 写入 RN iOS、Flutter iOS 和 Flutter macOS 三份发布清单。开发用原包保留本地路径。`just package::verify` 同时核对包内引用与发布索引。`just package::release-smoke` 在仓库外安装最终导出的 RN 与 Tauri guest 两个 npm 包并运行类型和行为测试。默认离线，冷缓存可显式用 `--allow-registry` 补齐第三方依赖。

### 3.2 内容级新鲜度（`package::stale`）

`stale` 按 `manifest.json` 记录的输入路径在临时目录重打包，逐文件比对 SHA-256，不依赖时间戳，也不写入 `dist/`。

- 重打产物与现有内容逐字节一致时返回 `fresh`（退出 0）。
- 内容变化或存在旧版本残留导出时返回 `stale`（退出 1）。
- 缺少记录的 `.work/staged/` 输入时返回 `unverifiable`（默认退出 0，`--strict` 退出 1）。
- 尚未导出 `release/` 时返回 `absent`（退出 0）。

## 4. 对齐社区最佳实践（Tauri v2 & React Native）

| 生态 | 社区官方标准形态 | BLEngine 当前状态与发布前收口项 |
|---|---|---|
| **Tauri v2 插件** | 1. Rust 侧 `tauri-plugin-<name>` 发到 **crates.io**（`build.rs` 经 `tauri_plugin::Builder::new(&commands).android_path("android").build()` 自动把 `android/` Gradle 子工程和 ACL 权限表随 crate 分发）。<br>2. JS 侧 `@scope/plugin-<name>` 发到 **npm**，通常发布编译后的 `dist/`（ESM + `.d.ts`）。 | 1. [Rust 插件](../../../integrations/tauri-plugin-bleng/Cargo.toml) 通过 `build.rs` 注册 `android/` 并根据 `commands.txt` 生成 ACL。[Android 子工程](../../../integrations/tauri-plugin-bleng/android/build.gradle.kts) 缺少 Java 接缝源码时会中止构建。<br>2. 冻结前维持 `publish = false`（按 git tag/path 消费）。发布到 crates.io 前需把内部 `crates/*` 与 `backends/*` 依赖补齐版本坐标。<br>3. JS 侧 `@blengine/tauri-bleng` 当前在 `dist/` 中以 TS 源码形式分发（由消费方打包器转译）。正式发 npm 前建议增加编译步骤输出 ESM + `.d.ts`。 |
| **React Native 原生/Rust 插件（`ubrn`）** | 1. **npm 包**携带 TS API + 生成的 `cpp/` JSI glue + `ios/` ObjC++ 桥 + `android/` Gradle/CMake 脚本 + `Package.swift`（RN 0.89+ SwiftPM autolinking），**不携带源码 Rust 工具链依赖**。<br>2. Android 通过 Maven 坐标 `dev.blengine:bleng` 解析预编译 AAR，iOS 通过 SwiftPM `.binaryTarget(url:, checksum:)` 引用 GitHub Release 上的 `.xcframework.zip`。 | 1. npm `files` 已干净收口（无缓存、无维护者脚本、无二进制），已补齐 `types` / `sideEffects` / `repository` 社区标准字段。`android/build.gradle` 自动从 `dev.blengine:bleng` AAR 解出 `jni/` 给 CMake 链接。<br>2. 发布清单与校验和的生成和核对见 §3.1。 |

## 5. `.work/` 本地缓存治理规则

`.work/` 是 Git 忽略的本机工作缓存。[tools/clean_work.py](../../../tools/clean_work.py) 用 `ACTIVE_WORK_DIRS`、`ACTIVE_WORK_FILES` 和 `POLICY` 管理顶层目录、文件与回收策略。

- `just dev::work-clean` 自动回收超过保留窗口的设备 run、已退役的 `.work/staged/*` 目录以及 `.work/cargo-target/` 内已退役旧 crate 目标目录。
- `just dev::work-audit` 列出未登记的顶层目录与散落文件，`just dev::work-clean --include-orphans` 回收孤儿目录与散落文件。默认保护文档引用的证据目录。
- 新增 `tools/` 或 `just/` 入口不得直接向 `.work/` 顶层写散落 `.log`/`.json`/`.txt`（日志一律进 `.work/logs/`，新目录必须在 `ACTIVE_WORK_DIRS` 登记并声明回收策略）。

## 6. 发版要求与流程

本节是维护者的发版 runbook。自动化门禁以 [`release.yml`](../../../.github/workflows/release.yml)
与 [`just/package/mod.just`](../../../just/package/mod.just) 为准；两者变化时同步更新本节，不另建第二套清单。

### 6.1 版本语义

- 根目录 `VERSION` 是唯一版本来源（MIT）；只通过 `package::bump-version` 同步拥有的
  manifest、lockfile 与双语 README，不手改各文件版本。
- 0.x 版本：新增用户可见能力或 breaking change 升 minor（如 `0.5.0` 的连接 PHY API）；
  修复、安全加固与内部重构升 patch（如 `0.5.1`、`0.5.2`）。
- 发版不等于 ABI 冻结。npm、pub.dev、crates.io、Maven Central 等公共注册中心发布仍须先完成
  [PLAN](../../../.plan/PLAN.md) §1.3 / Phase 5 ABI freeze 与独立评审；GitHub Release 只上传发布附件。

### 6.2 前置条件

- 待发变更全部提交，工作区干净；不包含 `*.local.toml`、`.work/`、原始设备标识、凭证或私有日志。
- `CHANGELOG.md` 与 `CHANGELOG.zh-CN.md` 都已写入 `<version>` 节，日期、分类与条目一致，
  并保留 `[Unreleased]` 空节。
- Git tag 必须等于 `v<VERSION>`（例如 `0.5.3` ↔ `v0.5.3`）。
- `pixi run just package::version-check` 与 `pixi run just package::changelog-check` 通过。
- 按变更范围完成 6.3 的验证门禁；若改了真机/RF 相关代码，需在同一候选上取得新的真机 RF 证据。

### 6.3 验证门禁

最低本地门槛：

- `pixi run just verify`（check、lint、test::all、Tauri plugin-test/lint、desktop web/tool
  tests、facade contract、shared-js/ts/snapshot/freeze 检查、`package::version-check`、
  `package::gate`）。
- `pixi run just test::tools`；工具链或外设相关变更加 `pixi run just test::tools-fixture`。
- Markdown 变更执行 `pixi run just docs-check-mermaid`。
- 打包验证：`package::all` + `package::smoke`；发布候选需备齐原生包，并在 macOS arm64 执行 `desktop::cli-release`、`package::desktop-cli`，再执行 `package::release`、
  `package::verify`、`package::release-smoke`。原生暂存与审计：`ffi::android-bleng-build`、
  `package::maven` 与 `ffi::apple-bleng-package`、`package::apple`、`package::apple-smoke`。
- 真机/RF：按 [移动端场景](../../testing/mobile-scene-lanes.zh-CN.md) 与各平台指南，
  在当前对话授权下使用指定设备、候选产物与新租约。发布候选需在同一候选上完成受影响范围的
  真机 RF：移动端按六宿主（RN/Flutter/Tauri × iOS/Android）`--tier full`；`--tier gate`
  用于合并前，`--tier quick` 只是开发循环；Apple backend 另行执行
  [`rf::rust-apple`](../../testing/README.zh-CN.md) 的实机场景。bonding、长期长测与平台
  异常恢复等需要人工系统授权的项单独执行。模拟器、fake backend、旧报告与合成测试都不是 RF
  证据；报告归档在 `docs/testing/reports/`，不替代门禁。

Release 工作流的 `validate` 任务会再次检查 tag 与 `VERSION` 一致、`tools.fixture_runtime`、
`tools.abi.shared_js check`、生成物 `SHA256SUMS`、`tools.tests.packaging.test_versions` 与
`tools.tests.abi.test_api_parity`；随后构建并审计 Android AAR 与 Apple XCFramework/SwiftPM，
在 macOS arm64 上构建、测试并打包 CLI。完整导出后，将 CLI 归档的 SHA-256 与 macOS 任务记录的摘要比对，再核验 `SHA256SUMS`。上传六个归档、`release.json` 和 `SHA256SUMS`，`RELEASE.md` 仅用作 GitHub Release 正文。

### 6.4 命令顺序

1. `pixi run just package::changelog-draft <version>`
2. 填写并同步 `CHANGELOG.md` / `CHANGELOG.zh-CN.md` 的 `<version>` 节。
3. `pixi run just package::bump-version <version>`
4. `pixi run just package::version-check`、`pixi run just package::changelog-check`
5. `pixi run just verify` 以及 6.3 中受影响的打包/RF 门禁。
6. 提交变更，创建 `v<version>` tag 并推送触发 Release 工作流；也可用工作流的
   `workflow_dispatch` 指向已有 tag。
7. 核对 GitHub Release 正文和八个附件：五个 SDK 归档、一个 CLI 归档、`release.json`、`SHA256SUMS`。

本地 `package::release` 只导出 `dist/release/<version>/`，不代表已发布；上传由 Release 工作流完成。

### 6.5 失败处理

- 不重写已发布 tag 或已发布版本的 CHANGELOG；修复后发新版本。
- 门禁失败时修复根因并重跑受影响门禁；不得通过 `snapshot-update`、修改历史报告或放宽判据制造绿灯。

## 7. 明确推迟的决定

- 按 2026-12-06 的决定，第一步仅将生成的 Swift 和 Kotlin 封装用于内部原生测试和 ABI 评审。
- npm、pub.dev、crates.io 和 Maven Central 的公开发布均需 ABI 冻结和独立评审。本地 `dist/` 导出与 GitHub Release 上传是两个步骤。发布工作流使用 tag 选择构建对象并校验版本。生产发布的保护规则和审批状态需另行核实。
- Windows / Linux 桌面包按 `PLAN.md` 延后，不提前构造空包线。
