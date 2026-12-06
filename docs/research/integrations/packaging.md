# 包的形态、分层产物与打包布局（2026-12-06 对齐四层架构）

## 0. 前提

- 发布物是**跨平台包**，不是 App（`PLAN.md` §1.6）；**第一步不提供独立原生 Swift / Kotlin SDK**（对齐 `btleplug` 等纯跨平台 Rust BLE 生态），只交付 RN 与 Tauri 跨平台插件及 RN 所需的预编译原生二进制；发布到公共源前仍需 ABI 冻结 + 独立评审。
- 本文统一定义五件事：**产物分层边界、每个包里必须有什么、元生成物与 `.work/` 缓存怎么治理、原生二进制通道与 `dist/` 如何组织、以及社区发布最佳实践的对齐路径**。
- 原生渠道取舍与尺寸记录见 [`native-package-channels.md`](native-package-channels.md)，对外坐标系命名见 [`package-naming.md`](package-naming.md)。

## 1. 产物生成与打包的五层模型

BLEngine 的所有构建与发布产出严格按职责划分为五层，上下单向依赖，不混用目录：

```mermaid
flowchart TD
    L0["L0 元生成层 (ts-rs / ubrn / uniffi-bindgen / Tauri ACL)"]
    L1["L1 原生 Staging 层 (.work/staged/: dev.blengine:bleng AAR + BlengFfi XCFramework)"]
    L2["L2 可交付包层 (dist/: 3 npm tarballs + 1 maven repo + 1 podspec tree)"]
    L3["L3 Release 导出层 (dist/release/: SHA256SUMS + release.json + RELEASE.md)"]
    L4["L4 插件与内部 UI (tauri-plugin-bleng Cargo + android/ + dashboard 缓存)"]

    L0 --> L1
    L0 --> L2
    L1 --> L2
    L2 --> L3
    L0 --> L4
```

| 层级 | 产出物 | 生成 / 校验入口 | 是否入 git | 是否入 `dist/` |
|---|---|---|---|---|
| **L0 元生成层** | `crates/bleng-core/ts/index.ts`、`crates/bleng-wire/ts/index.ts`（`ts-rs`）<br>`integrations/react-native-bleng/{src/generated,cpp/generated,cpp/includes}` + `SHA256SUMS`（`ubrn`）<br>`api-snapshots/bleng-{core-,}{rust,kotlin,swift}.txt`（`uniffi-bindgen`）<br>Tauri 插件 ACL（`build.rs` 读 `commands.txt` 编译期生成） | `just binding::ts-generate` / `ts-check`<br>`just react-native::ubrn-generate` / `ubrn-generated-check`<br>`just binding::snapshot-check` & `freeze-inventory-check`<br>`just tauri::plugin-check` | **是**（除编译期 ACL 外），消费者不跑生成器 | 生成物随各自包进入（`bleng-wire` 除外） |
| **L1 原生 Staging 层** | `.work/staged/android-bleng-maven`（`dev.blengine:bleng` 单 AAR，打包描述在 `crates/bleng-ffi/android/`）<br>`.work/staged/apple-bleng`（`BlengFfi` SwiftPM + `BlengFfiNative.xcframework`，打包清单在 `crates/bleng-ffi/apple/Package.swift`）<br>`.work/staged/apple-bleng-react-native`（加 `BlengFfi.podspec` + RN SPM symlink） | `just ffi::android-bleng-build`（[android_aar.py](../../../tools/packaging/android_aar.py)）<br>`just ffi::apple-bleng-package`（[apple_uniffi.py](../../../tools/packaging/apple_uniffi.py)）<br>`just react-native::stage-apple-bleng`（[stage_apple.py](../../../tools/react_native/stage_apple.py)） | **否**（本机可删缓存） | 经 `package::maven` / `package::apple` 转成 L2 包 |
| **L2 可交付包层** | `dist/@blengine/bleng-core/<v>/`（`kind: npm`）<br>`dist/@blengine/react-native-bleng/<v>/`（`kind: npm`）<br>`dist/@blengine/tauri-bleng/<v>/`（`kind: npm`）<br>`dist/bleng-android/<v>/repo/`（`kind: maven`）<br>`dist/bleng-apple/<v>/pods/BlengFfi/`（`kind: podspec`） | `just package::all` / `maven` / `apple`<br>`just package::verify` / `stale` / `stale-strict` / `smoke` / `gate` | **否**（`**/dist/` 忽略，可随时确定性重建） | **是** |
| **L3 Release 导出层** | `dist/release/<v>/`（3 个 `.tgz` + 2 个确定性 `.tar.gz` + SwiftPM 专用 `BlengFfiNative-<v>.xcframework.zip` + `release.json` + `SHA256SUMS` + `RELEASE.md`） | `just package::release`<br>`just package::rn-spm-manifest` | **否** | 位于 `dist/release/` |
| **L4 插件与内部构建** | `integrations/tauri-plugin-bleng`（独立 Cargo workspace + `android/` Gradle 子工程）<br>`frontends/dashboard/dist`、`examples/tauri-quickstart/ui/dist` | `just tauri::gate`<br>`just desktop::web` / `quickstart-ui`（`tools/desktop/assets.py` 内容指纹） | 插件源码入 git；UI `dist/` 不入 git | **否**（冻结后插件 Rust 侧走 `crates.io`，UI 仅为内嵌样例缓存） |

### 1.1 纯 Rust 后端（`objc2` + `jni`）之后，为什么还保留 Swift / Kotlin UniFFI 绑定？

2026-12-05 架构收敛后，**平台后端实现已 100% 是纯 Rust**：

- **Apple（`backends/apple`）**：直接用 `objc2` 调用 CoreBluetooth；历史上的 15 个 Swift 后端文件（`BleHubApple`）与 `apple-host` 启动器已全部删除。
- **Android（`backends/android`）**：全部 BLE 状态与逻辑在 Rust 中，仅保留一层机械的 Java 转发接缝 `BlengSeam.java` + 平台必需的 `CompanionDeviceService.java`；历史上的 Kotlin 后端（`blehub-android`）已全部删除。

各集成侧对 UniFFI 生成绑定的真实依赖如下：

| 消费场景 | 是否调用 Swift / Kotlin UniFFI 绑定？ | 实际链接物 |
|---|---|---|
| **Tauri（macOS / iOS / Android）** | **完全不用**（甚至不走 UniFFI） | 直接在 Rust 里编译 `bleng` + `bleng-backend-{apple,android}`；Android 仅通过插件 `android/` 打包 `BlengSeam.java` |
| **React Native（`ubrn` JSI）** | **生产运行时不用** | `ubrn` 生成 C++ JSI 绑定，直接调 `libbleng_ffi.a` / `libbleng_ffi.so` 导出的 C-ABI 符号；Android 侧只用 AAR 里的 `BlengSeam` + `CentralLifetime` + `.so`，iOS 侧用 `NativeBlengBridge.mm` 调 C 符号 |
| **原生 Swift / Kotlin SDK 消费者 & 原生集成测试** | **需要** | Swift 侧 `import BlengFfi`（仅 2 个生成的 `.swift` 文件 + `BlengFfiNative.xcframework`）；Kotlin 侧 `dev.bleng_core` / `dev.bleng_ffi`（仅 2 个生成的 `.kt` 文件，打进 `dev.blengine:bleng` AAR）；6 份 `api-snapshots/` 负责冻结 Rust/Kotlin/Swift 三语言 ABI |

因此：`.work/staged/apple-bleng` 与 `.work/staged/android-bleng-maven` 仍然必要，因为**RN 消费方与原生 Swift/Kotlin 消费方都不应在本机装 Rust 工具链来编译 `libbleng_ffi.{a,so}`**；但其中的 Swift/Kotlin 代码已经瘦身到**纯粹的 UniFFI 薄封装（各 2 个生成文件）**，不再包含任何手写 BLE 平台逻辑。

> [!TIP]
> **关于 `.work/staged/` 与“如果只交付 RN + Tauri（不再提供独立原生 Swift / Kotlin SDK）”的进一步收敛空间：**
> 1. `.work/staged/` 本质上是**本机交叉编译缓存**（与 `target/`、`build/` 同级），不是交付目录；旧的重构残留（7 个已退役的 `blehub*` / `apple-production*` 目录）已纳入 `tools/clean_work.py` 自动回收。
> 2. 若后续修订 `PLAN.md` 明确**只交付 RN 插件 + Tauri 插件、不再对外提供独立原生 Swift / Kotlin SDK**：
>    - **Tauri**：完全不需要 `.xcframework` 与 Maven AAR（Android 的 `BlengSeam.java` 直接随 crate 的 `android/` 目录打包）。
>    - **RN**：仍需要预编译二进制（免去下游装 Rust/NDK），但可裁掉 `uniffi-bindgen` 的 `.swift` / `.kt` 封装层与 `BlengFfi` 外层 Pod，改为 Apple 仅交付 `BlengFfiNative-<v>.xcframework.zip`（由 `BlengReactNative.podspec` + SwiftPM `Package.swift` 直接消费），Android 仅交付极简二进制 + Java seam AAR（去掉 `jna` / `kotlinx-coroutines-core` 依赖），体积与层次都会更薄。

> [!NOTE]
> `uniffi.toml`（供 `just binding::kotlin` 与 `api-snapshots` 使用）与 `crates/bleng-ffi/android/uniffi.bleng.android.toml`（供 AAR 构建使用）当前的 Kotlin `package_name` 存在历史差异（前者 `dev.bleng_core.ffi` / `uniffi.bleng_ffi`，后者 `dev.bleng_core` / `dev.bleng_ffi`）。由于对齐涉及已评审的 `api-snapshots/`，应作为 Phase 5 ABI 冻结评审的一部分统一拍板，不可静默刷新快照。

## 2. 「自包含」与 `files` 白名单

一个可交付包必须满足两层契约：

| 层 | 内容 | 当前状态 |
|---|---|---|
| **可编译自包含** | JS/TS API、TypeScript spec、生成的 `cpp/` + `src/generated/` ubrn glue、iOS ObjC++ 桥（`ios/`）+ `BlengReactNative.podspec` + `Package.swift`、Android 源码/CMake/Gradle 脚本、文档 | **已用 `files` 白名单 + `tools/packaging/dist.py` 双重守卫** |
| **原生依赖可解析** | Apple：`BlengFfi`（`BlengFfiNative.xcframework` + SwiftPM/Pod）；Android：`dev.blengine:bleng` AAR | 按**名字/坐标**引用，开发期由 `dist/` 提供，托管走 GitHub Release（§5） |

硬性规则：

1. **工作树 ≠ 包**：`pnpm pack` 不读 `.gitignore`，因此每个 npm 包必须声明 `files` 白名单，且**绝不打入维护者工具与缓存**（例如 `integrations/react-native-bleng` 的 `scripts/`、`ubrn.config.yaml`、`ubrn.uniffi.toml`、`site/`、`android/.cxx`、`android/.gradle`、`apple/` symlink 均在白名单之外）。实测 `@blengine/react-native-bleng` 保持在 ~200 KB / 84 条目。
2. **包里不得出现开发机绝对路径或 checkout 相对路径**：`tools/packaging/dist.py` 解包后对构建相关文件（`.podspec` / `.gradle` / `.kts` / `.json` / `.pom` / `.module` / `CMakeLists.txt`）扫描 `/Users/`、`/home/`、`/private/var/folders/`、`C:\Users\`、`.work/`、`/../../`。
3. **不带入宿主与内部 staging 元数据**：打包 `maven` / `podspec` 时自动过滤 `.DS_Store`、`__MACOSX`、`.AppleDouble`、`.swiftpm`、`.build`、`build`，以及内部 staging 指纹/标记（`.bleng-fingerprint.json`、`*.flavor`）。
4. **`@blengine/bleng-wire` 的边界**：`crates/bleng-wire/ts` 是桌面守护进程（`bleng-server` / `bleng-desktop`）与 `frontends/dashboard` 之间的内部线协议包，由 `tools/tests/packaging/test_versions.py` 守护版本与 MIT 协议，但**不进入 `dist/`**（避免把样例守护进程协议误当成对外 SDK 承诺）。

## 3. 输出目录：`dist/` 与交付物清单

```text
dist/
  @blengine/bleng-core/<version>/          # kind: npm（ts-rs 生成的共享模型与错误类型）
    blengine-bleng-core-<version>.tgz
    manifest.json
  @blengine/react-native-bleng/<version>/  # kind: npm（RN ubrn JSI 桥，不含原生大二进制）
    blengine-react-native-bleng-<version>.tgz
    manifest.json
  @blengine/tauri-bleng/<version>/         # kind: npm（Tauri guest-js，按包名依赖 @blengine/bleng-core）
    blengine-tauri-bleng-<version>.tgz
    manifest.json
  bleng-android/<version>/                 # kind: maven（本地 Maven 仓库，单坐标 dev.blengine:bleng）
    repo/dev/blengine/bleng/<version>/…
    manifest.json
  bleng-apple/<version>/                   # kind: podspec（单 pod BlengFfi + XCFramework + Package.swift）
    pods/BlengFfi/
    manifest.json
  release/<version>/                       # GitHub Release 扁平附件集
    SHA256SUMS  RELEASE.md  release.json  <3 个 .tgz + 2 个 .tar.gz + BlengFfiNative-<v>.xcframework.zip>
```

核心脚本与 recipe：

| 作用 | 位置 / 命令 |
|---|---|
| 打包三条 npm 线 | `just package::all`（`package::core` / `rn` / `tauri-guest`） |
| 打包 Android Maven 本地仓 | `just package::maven`（源：`.work/staged/android-bleng-maven`） |
| 打包 Apple Pod / SwiftPM 树 | `just package::apple`（源：`.work/staged/apple-bleng-react-native`） |
| 导出 GitHub Release 附件集（含 SwiftPM `.xcframework.zip`） | `just package::release` |
| 预览发布态 RN `Package.swift`（`url:` + `checksum:`） | `just package::rn-spm-manifest v0.0.1` |
| 离线自洽校验（包 + Release） | `just package::verify` / `just package::gate`（已挂进 `just verify`） |
| 内容级新鲜度判定（不写 `dist/`） | `just package::stale` / `just package::stale-strict` |
| 产物级下游安装 + `tsc` + `jest` | `just package::smoke`（[tests/consumers/packaged/](../../../tests/consumers/packaged/README.md)） |
| 打包工具与边界/版本单测 | `just package::test`（[tools/tests/packaging/](../../../tools/tests/packaging/)） |
| CI 干净环境自动验证 | [`.github/workflows/packages.yml`](../../../.github/workflows/packages.yml) |

### 3.1 「换一台机器也能用」的证明（`package::smoke`）

`tests/consumers/packaged/` 只通过 `file:../../../dist/<name>/<version>/<tarball>` 消费三条 npm 包，没有 `tsconfig` `paths`/`baseUrl` 别名也没有 Jest `@blengine` 映射，并通过 `pnpm-workspace.yaml` 的 `overrides` 解析 `@blengine/tauri-bleng -> @blengine/bleng-core` 传递依赖。`just package::smoke` 按顺序执行：重打包 → `pnpm install --ignore-scripts --prefer-offline --force` → `tsc --noEmit` → `jest --runInBand`。

### 3.2 内容级新鲜度（`package::stale`）

每个 `manifest.json` 记录了构建输入路径。`stale` 将当前输入重打到临时目录并逐文件比对 sha256（不信任时间戳，不写 `dist/`）：

- `fresh`（退出 0）：重打产物与已发布 payload 逐字节一致。
- `stale`（退出 1）：内容变化或存在旧版本残留导出。
- `unverifiable`（默认退出 0，`--strict` 退出 1）：记录的 `.work/staged/` 输入不存在（如干净 CI runner）。
- `absent`（仅 `release/`，退出 0）：尚未导出过。

## 4. 对齐社区最佳实践（Tauri v2 & React Native）

| 生态 | 社区官方标准形态 | BLEngine 当前状态与发布前收口项 |
|---|---|---|
| **Tauri v2 插件** | **双源协同发布**：<br>1. Rust 侧 `tauri-plugin-<name>` 发到 **crates.io**（`build.rs` 经 `tauri_plugin::Builder::new(&commands).android_path("android").build()` 自动把 `android/` Gradle 子工程和 ACL 权限表随 crate 分发）。<br>2. JS 侧 `@scope/plugin-<name>` 发到 **npm**，通常发布编译后的 `dist/`（ESM + `.d.ts`）。 | 1. Rust 侧 [integrations/tauri-plugin-bleng](../../../integrations/tauri-plugin-bleng/Cargo.toml) 已采用标准 `build.rs` + `.android_path("android")` + `commands.txt` ACL；且 `android/build.gradle.kts` 已支持独立消费时回退到 `dev.blengine:bleng:$blengVersion`。<br>2. 冻结前维持 `publish = false`（按 git tag/path 消费）；发布到 crates.io 前需把内部 `crates/*` 与 `backends/*` 依赖补齐版本坐标。<br>3. JS 侧 `@blengine/tauri-bleng` 当前在 `dist/` 中以 TS 源码形式分发（由消费方打包器转译）；正式发 npm 前建议增加编译步骤输出 ESM + `.d.ts`。 |
| **React Native 原生/Rust 插件（`ubrn`）** | 1. **npm 包**携带 TS API + 生成的 `cpp/` JSI glue + `ios/` ObjC++ 桥 + `android/` Gradle/CMake 脚本 + `podspec` + `Package.swift`（RN 0.88+ SwiftPM autolinking），**不携带源码 Rust 工具链依赖**。<br>2. **原生二进制预编译分发**：大体积 Apple XCFramework 与 npm 解耦：Android 走 Maven 坐标（`dev.blengine:bleng`），iOS CocoaPods 走 podspec，SwiftPM 走 `.binaryTarget(url:, checksum:)` 指向 GitHub Release `.xcframework.zip`。 | 1. npm `files` 已干净收口（无缓存、无维护者脚本、无二进制），已补齐 `types` / `sideEffects` / `repository` 社区标准字段；`android/build.gradle` 自动从 `dev.blengine:bleng` AAR 解出 `jni/` 给 CMake 链接。<br>2. `just package::release` 已自动产出确定性的 `BlengFfiNative-<v>.xcframework.zip` 并将其 SwiftPM checksum 写入 `release.json`、`SHA256SUMS` 与 `RELEASE.md`。<br>3. `just package::rn-spm-manifest v<version>`（`tools/packaging/dist.py spm-release`）可直接把本地 symlink 版 `Package.swift` 无副作用改写为指向 GitHub Release 的 `url:` + `checksum:` 发布态 manifest。 |

## 5. `.work/` 本地缓存治理规则

`.work/` 是本机工作缓存（全目录已被 `.gitignore` 忽略），由 [tools/clean_work.py](../../../tools/clean_work.py) 统一治理，不再允许散落临时文件或无人认领的顶层目录：

- **白名单活跃根目录**（`ACTIVE_WORK_DIRS`）：构建/工具链缓存（`cargo-target`、`ubrn-port`、`staged`、`android-bleng`、`bleng-ffi-apple`、`api-snapshot-generated`、`tools`、`toolchains`、`quickstart-typecheck`）、运行态/租约/日志（`logs`、`peripheral`、`android-radio-leases`、`ios-radio-leases`、`desktop-scenes`、`desktop-radio`、`apple-coordination-a`、`apple-pair`、`tauri-apple-pair`、`react-native-bleng-ios-consumer`、`apple-bleng-ios-consumer`、`apple-bleng-consumer`、`sniffer`）、以及按窗口保留的设备序列目录（`android-native-sequence`、`ios-native-sequence`、`rn-managed`、`rn-engine-reload`、`android-scene-driver`、`ios-scene-driver`、`react-native-{android,ios}-artifact-consumer`）。
- **默认回收**：`just work-clean` 自动回收超过保留窗口的设备 run、已退役的 `.work/staged/*` 目录以及 `.work/cargo-target/` 内已退役旧 crate 目标目录。
- **孤儿审计与清理**：`just work-audit` 列出所有白名单外的顶层目录与散落文件；`just work-clean-orphans` 一键回收孤儿目录与散落文件（默认仍保护被 `docs/testing/reports/` 引用的证据目录；需要彻底回收历史报告已引用的旧设备 run 时可显式传 `--no-protect-cited`）。
- **工具写入红线**：新增 `tools/` 或 `just/` 入口不得直接向 `.work/` 顶层写散落 `.log`/`.json`/`.txt`（日志一律进 `.work/logs/`，新目录必须在 `ACTIVE_WORK_DIRS` 登记并声明回收策略）。

## 6. 明确推迟的决定

- **独立原生 Swift / Kotlin SDK**：2026-12-06 用户确认第一步不做独立原生 SDK 交付，聚焦 RN + Tauri 跨平台插件；当前保留的 UniFFI Swift/Kotlin 封装仅作内部 FFI 守卫。
- **公共源发布**：npm、crates.io、Maven Central、CocoaPods trunk 均在 ABI 冻结 + 独立评审之后开启；此前统一以本地 `dist/` + 人工上传 GitHub Release 为准。
- **Windows / Linux 桌面包形态**：随 `PLAN.md` 延后，不提前构造空包线。
