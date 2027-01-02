# 对外坐标系命名

§0 列出 BLEngine 当前使用的包名和标识。§1–§3 保留 2026-11-29 坐标迁移时的名称与决策。

## 0. 包标识与发布文件名

已发布的 `v0.3.0` 附件保持原样。从下一次 GitHub Release 起，包标识不变，公开附件为以下六个归档（五个 SDK、一个独立 CLI）及 `SHA256SUMS`、`release.json`。`<v>` 是根目录 [`VERSION`](../../../VERSION) 中的版本号，不含 Git 标签前缀 `v`。

| 包标识或目标 | 公开归档 | 内容 |
|---|---|---|
| `@blengine/react-native` | `bleng-react-native-<v>.tgz` | React Native 双端桥接与生成绑定 |
| `@blengine/tauri` | `bleng-tauri-<v>.tgz` | Tauri guest，自带生成类型，无 `@blengine/bleng-core` 传递依赖 |
| [`flutter_bleng`](../../../integrations/flutter-bleng/pubspec.yaml) | `flutter_bleng-<v>.tar.gz` | Flutter 插件（`publish_to: none`），iOS 和 macOS 的 SwiftPM 产品名为 `flutter-bleng` |
| `dev.blengine:bleng` | `bleng-android-maven-<v>.tar.gz` | RN 和 Flutter 共用的 Maven 仓库。精简 AAR 含 `libbleng_ffi.so`、Java 接缝与生命周期支持 |
| `BlengFfiNative` | `BlengFfiNative-<v>.xcframework.zip` | RN 和 Flutter 的 SwiftPM 清单直接引用的静态二进制目标 |
| [`bleng-desktop`](../../../apps/bleng-cli/README.zh-CN.md) | `bleng-desktop-<v>-macos-arm64.tar.gz` | Cargo 包 `bleng-desktop-cli` 的唯一可执行文件，含 Dashboard 与 MCP，无分发签名或公证 |

`package::all` 只打包表中前三项。开发包沿用包名建目录，`dist/@blengine/<name>/<version>/` 下保留 pnpm 原生文件名 `blengine-react-native-<v>.tgz` 和 `blengine-tauri-<v>.tgz`，发布导出时统一为 `<产品>-<平台>-<v>.tgz`（`bleng-react-native-<v>.tgz` 和 `bleng-tauri-<v>.tgz`）。原生目录沿用 `dist/bleng-android/<version>/` 与 `dist/bleng-apple/<version>/`。CLI 由 `package::desktop-cli` 打包到 `dist/bleng-desktop/<version>/`。详见[打包布局](packaging.md)。

| 用途 | 名称与使用范围 |
|---|---|
| 内部 TS 源码 | `@blengine/bleng-core` 供 wire 与 dashboard 共享，`@blengine/bleng-wire` 定义守护进程线协议。两者均不单独打包 |
| RN 适配器 | iOS SwiftPM 包名为 [`BlengReactNative`](../../../integrations/react-native-bleng/Package.swift)，`BlengReactNative.podspec` 仅供 CLI 自动链接发现。Android 使用 `dev.blengine.reactnative` 和 `dev.blengine.reactnative.bridge` |
| Apple 测试工程 | [`BlengFfi`](../../../crates/bleng-ffi/apple/Package.swift) 含生成的 Swift 封装。完整 SwiftPM 工程仅供本地和 CI 测试 |
| Android Java 接缝 | `dev.blengine.bleng.rust`。生成的 Kotlin 绑定与 JNA 仅供内部测试 |
| Tauri Rust 插件与 Android 子工程 | `tauri-plugin-bleng`（`publish = false`），Android Gradle namespace 为 `dev.blengine.bleng`。宿主从匹配的 Git 标签或源码路径引入插件，按平台选择后端并配置 ACL |
| App / bundle 身份 | `dev.blengine.<role>`（测试宿主、取证 App、Tauri 应用、桌面 launchd job，见 §3.2） |
| 版本与许可证 | `tools/tests/packaging/test_versions.py` 校验版本与 MIT 许可证 |

> 历史背景（2026-11-29 迁移记录，保留供审计）：下方 §1–§3 记录了最初从 `dev.blehub` 迁到 `dev.blengine` 时的分析与边界取舍；其中提到的 `blehub-*`、`BleHubApple`、`platforms/*` 均已在 2026-12-05 重构中进一步收敛为上述单层命名。

## 1. 已执行的改动（坐标层）

| 文件 | 改动 |
|---|---|
| `platforms/android/java` + `tests/ffi/runtime/android-bleng/bindings/build.gradle.kts` | 唯一的 Android 后端源与 `groupId`（`bleng`）；Kotlin 后端（当时在 `platforms/android`）已于 2026-11-30 退役，该路径自 2026-12-03 起由 Rust 后端使用 |
| `tests/ffi/runtime/android/bindings/build.gradle.kts` | `groupId`（`blehub-uniffi`） |
| `tools/packaging/android_aar.py` | `ARTIFACT_PATH`（`dev/blengine/bleng/…`） |
| `integrations/react-native-bleng/android/build.gradle` | 一条 `api`（`dev.blengine:bleng`） |
| `tests/consumers/android/bleng/app/build.gradle.kts` | 依赖 + 断言 group + `includeModule` 过滤 + staged AAR 路径 |
| `integrations/tauri-plugin-bleng/android/build.gradle.kts` | 平台半随插件分发（`build.rs` 的 `.android_path("android")` → 消费方 `tauri-build` 接成 Gradle 子工程），无独立 ARTIFACT 依赖；旧 `tools/tauri_mobile/android_owner_bootstrap.py` 已于 2026-12-01 删除 |
| `tools/packaging/dist.py` / `just/package/mod.just` / `tools/tests/packaging/test_dist_consumer.py` | 默认包名 `bleng-android`、manifest 的 `group`、守卫的 group 前缀 |
| `integrations/react-native-bleng/nitro.json`（已删除，2026-12-03） | `iosModuleName`/`androidCxxLibName` → `BlengReactNative`，`cxxNamespace`/`androidNamespace` → `blengreactnative` |
| `integrations/react-native-bleng/BlengReactNative.podspec`（原 `BleHubReactNativeBleng.podspec`） | `spec.name`；旧的 `load "nitrogen/generated/ios/…"` 已随 Nitro 删除 |
| RN Android Kotlin 包 | `dev.blengine.reactnative`（autolinking 入口）与 `dev.blengine.reactnative.bridge`（codegen 模块）；旧的 `com.margelo.nitro.blengreactnative` 与 Android Nitro 层已于 2026-12-03 删除 |
| `tools/packaging/apple_uniffi.py` / `tools/react_native/stage_apple.py` | 包装模块 `BlengFfi` + `BlengFfiNative.xcframework` |
| RN/Tauri/HIL/consumer 的 Swift 源 | `import BleHubUniFfi` |
| `crates/bleng-host/build.rs` | 检查 `BleHubUniFfiNative.xcframework` |
| 文档 | `packaging.md`、`native-package-channels.md`、RN/quickstart README、workbench `APP.md`、tauri mobile bootstrap |
| App 身份（宿主 / 探针 / tauri / 桌面 job） | 统一到 `dev.blengine.<role>`；Kotlin 源码目录随包名移动，JNI 符号改为 `Java_dev_blengine_workbench_*` |

重新 stage 与验证：

```
pixi run just ffi::android-bleng-build       # bleng（含 artifact-only consumer）
pixi run just package::maven                 # → dist/bleng-android/0.0.1/repo/
pixi run just package::verify                # dist_packages=5 verified=5
pixi run just ffi::apple-bleng-package       # BlengFfi + BlengFfiNative.xcframework
pixi run just react-native::stage-apple-bleng
pixi run just react-native::formal-host-android-build
pixi run just react-native::formal-host-ios-build
```

`just package::maven`（`python -m tools.packaging.dist maven`）新增一条硬校验：**staged 坐标的 group 必须等于 manifest 的 `group`**。
否则一次"改了 group 但没重建 staging"会静默产出旧坐标，而现在它会直接失败并要求重建 staging。

## 2. 名字分层的理由（与已完成的“未执行项”）

### 2.1 一个真实缺陷：Swift 兼容头不在消费者的搜索路径里（历史）

> 本节记录的是 Nitro 时代的问题；2026-12-03 起 iOS 桥为 ObjC++ + 生成的 C++，不再生成 Swift
> 兼容头。保留是因为它说明“C++ 消费者搜索路径”这一类打包缺陷。

Nitro 生成的 C++ umbrella 会 `#include "<Module>-Swift.h"`。Xcode 26 把那个头放在
`$(PODS_CONFIGURATION_BUILD_DIR)/<Pod>/Swift Compatibility Header/`，而 CocoaPods 只把它加进**本 pod
自己**的编译搜索路径，不会给**消费该 umbrella 的目标**（我们的 native test harness）——所以改名后
harness 首次真正编译就报 `autogenerated Swift header cannot be found`。修法在 podspec：
`spec.user_target_xcconfig` 把 pod 根与 `Swift Compatibility Header/` 两条路径导出（兼容旧工具链）。
这不是改名的副作用，而是**任何 C++ 消费者**都会撞上的打包缺陷；之前只是没被编译到。

### 2.2 Kotlin 包名：这是引擎身份，不是要统一的坐标

`dev.blehub.*`（`uniffi.toml` 的 `package_name`、生成且 reviewed 的 binding 包、Rust Android 后端的
Java seam `dev.blengine.blehub.rust`）描述的是**引擎库自己的包**。若把生成 binding 的包名改成
`dev.blengine.*`，就与 `BleHubApple` 这个引擎后端 pod 失去对称，且要动 reviewed 的生成 binding 与
api-snapshots。所以**不改**，并在这一层显式声明 "engine word = code identity"。

## 3. 两个已评审的「理想解」

### 3.1 UniFFI 包装模块：按**交集**命名，flavor 是数据不是名字

两个 flavor（engine-only = `blehub-uniffi`；combined = `bleng-ffi`）必须共享**同一个模块名**，因为
`BleHubApple` 的源码按名字 `import` 它、而同一份源码要用两个 flavor 各编一次。engine-only flavor 自
2026-12-03 起是 ABI/HIL fixture，不发布；发布的是 combined flavor。因此名字必须对**两个 flavor
都成立**：交集是 `blehub`，所以模块叫 `BleHubUniFfi`；flavor 写在包目录名（`apple-production` /
`apple-bleng`）与 `.flavor` 标记里，由 `tools/react_native/stage_apple.py` 读取。

被否决的两个方案：

1. **按 flavor 分名 + `#if canImport(...)`**：每个导入点都写条件编译，flavor 差异渗进源码；
2. **生成一个 façade target**（`@_exported import <flavored module>`）让消费者只 `import BLEngine`：能成立，
   但多一个生成 target、依赖下划线特性，换来的只是"名字能反映 flavor"。如果将来确实需要 flavor 诚实的
   模块名，这是正确机制（而不是条件编译）。

### 3.2 测试宿主身份：用组织前缀，一次定完，然后**连同新证据**一起改

**已于 2026-11-29 执行。** 样例 App 的 bundle/application id 原先混用引擎词（`com.blehubblenghost`、
`dev.blehub.fixture.peripheral`、取证用的 `dev.blehub.formal`、tauri 的 `dev.bleng.workbench`），现在统一到
`dev.blengine.<role>`：

| 宿主 / 应用 | 已执行的身份 |
|---|---|
| RN Android host app | `dev.blengine.reactnative.host`（Kotlin 包、`applicationId`、`testComponent` 同源） |
| RN iOS host app | 模拟器/本地构建 `dev.blengine.reactnative.host`；**设备** bundle 仍由通配 profile 派生为 `<team>.bleng-rn-host`，不是本仓库能单方面改的坐标 |
| Peripheral APK | `dev.blengine.fixture.peripheral`（Kotlin 包与 `namespace` 同步） |
| Android artifact consumers | `dev.blengine.consumer.bleng[.test]` / `dev.blengine.consumer.blehub[.test]`（测试类包随 `applicationId`） |
| Apple probes / consumers | `dev.blengine.bleng-apple-*`、`dev.blengine.bleng-ios-artifact-consumer`、`dev.blengine.ios-probe`、`dev.blengine.macos-initialization-probe`、`dev.blengine.hil.ios-*` |
| 取证 App 与通知命名空间 | `dev.blengine.formal[-rn|-host]`、`dev.blengine.native-hil`、`dev.blengine.fixture.*` |
| Tauri workbench / quickstart | `dev.blengine.workbench` / `dev.blengine.quickstart`（`tauri.conf.json`、Android `namespace`/`applicationId`、iOS bundle） |
| Tauri 插件的 Android 半 | Kotlin 包与 Gradle `namespace` 为 `dev.blengine.bleng`（插件是包，不是 App）；**没有** Kotlin↔Rust JNI 符号（app 目录走 Tauri `app.path()`）；真正的 JNI 面是平台 seam 的 `Java_dev_blengine_blehub_rust_BleHubSeam_*` |
| 桌面 CLI 的 launchd job | `dev.blengine.desktop` |

**刻意保留的引擎身份**（不是遗漏）：Kotlin 引擎包 `dev.blehub.*`、`dev.bleng*`/`dev.bleng_supervisor` UniFFI
绑定包、`BleHubUniFfi`，以及**运行时标签**——`dev.blehub.apple.*` / `dev.blehub.rn.*` 的 CoreBluetooth
queue label、`dev.blehub.react-native-bleng.central` 状态恢复标识、`dev.blehub.rf.control.*` /
`dev.blehub.rn.reload.*` 这类与 nRF fixture / 归档探针共享的 rendezvous 名。按 §0 的分层规则，组织词只出现在
**对外坐标与 App 身份**上；这些名字描述的是被测引擎或跨侧握手协议，改名只会让旧探针失配。

**代价与待办**：身份变了就是另一个 App。旧安装（`com.blehubblenghost`、`dev.blehub.fixture.peripheral`、
`dev.bleng.workbench` 等）需要 `adb uninstall` 后重装新包；iOS 的签名/TCC 归因与容器路径随 bundle 变化，
需要重新信任并重新授权。**旧的场景序列证据仍对应旧身份**，要拿到新结论必须在设备在场时重跑 Android/iOS
序列（21 场）与 radio 用例；本轮只完成了离线门与单点真机验证（见
[`packaging.md`](packaging.md) 与本轮工具测试）。
