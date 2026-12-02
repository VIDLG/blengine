# 原生件怎么交付：形态选项与推荐（2026-11-29）

本文回答 `packaging.md` §5 里推迟的那一条：**Apple 的 XCFramework 与 Android 的 AAR 以什么"包"的形态
交给集成方**。它只给决策与迁移步骤，不改代码。

前提不变：发布物是**包**，不是 artifact（`PLAN.md` §1.6）。`.work/staged/*` 是构建输入；一个包可以
*包含* 二进制（vendored），也可以按**坐标**引用它，但裸目录不算交付物。

## 1. 今天的事实（已核实）

| 事实 | 证据 |
|---|---|
| Apple 产物是一个 **90 MB 的静态库 XCFramework**（3 个 slice：`macos-arm64_x86_64`、`ios-arm64_x86_64-simulator`、`ios-arm64`） | `.work/staged/apple-production/BleHubUniFfiNative.xcframework`（`libblehub_uniffi.a` + Headers） |
| Swift 侧已有一个 **SwiftPM package**（`Package.swift` + `Sources/BleHubUniFfi`），另有一个 backend 包（`BleHubApple` Swift 源码） | `.work/staged/apple-production/Package.swift`、`.work/staged/apple-backend-production` |
| RN podspec **按名字**依赖两个 pod：`spec.dependency "BleHubApple"`、`"BleHubUniFfi"`——npm tarball 里没有它们（现在它们作为**另一个包**存在：`dist/bleng-apple/0.0.1/pods/`） | `integrations/react-native-bleng/BlengReactNative.podspec`、`just package::apple` |
| 集成方 **Podfile 必须自己**把这两个 pod 指向某个 staging 目录 | `tests/consumers/react-native-bleng/ios/Podfile`（`BLEHUB_APPLE_BLENG_STAGING_ROOT`） |
| Android 侧 RN 模块 **按 Maven 坐标**依赖：`dev.blengine:bleng:0.0.1`、`dev.blengine:blehub-android:0.0.1` | `integrations/react-native-bleng/android/build.gradle` |
| AAR 很小：`bleng` 5.3 MB、`blehub-uniffi` 1.2 MB、`blehub-android` 168 KB | `.work/staged/*-maven/**/*.aar` |
| 今天没有任何 Maven 仓库、pod 仓库或 SwiftPM 远端；消费者靠 `:path` / 本地 maven 目录 | `tests/consumers/*/settings.gradle(.kts)`、Podfile |

`dist/` 今天已经有五个包：三个 npm、一个 `kind: maven`（本地 Maven 仓库）、一个 `kind: podspec`
（两个 podspec + XCFramework + Swift 源码）。所以缺的不是“包”，而是**把包放到哪里让别人的构建拉得到**。

结论：**JS 包已经自包含，原生依赖还没有**。RN tarball 现在只有 285 KB，但集成方装上它之后，
iOS 会缺两个 pod、Android 会缺三个 Maven 模块。

## 2. 判据

一个原生依赖"可解析"必须同时满足：

1. **生态工具能装**：iOS 用 CocoaPods（RN 的既成路径）或 SwiftPM（Swift/Tauri 消费者），Android 用 Gradle。
2. **离线可复现**：固定版本 + 校验（sha256 / lockfile），不依赖某个人的 `.work/`。
3. **单一版本源**：ABI 冻结后，二进制与 JS 的版本关系必须能表达（"这个 JS 包要求这个二进制版本"）。
4. **可评审**：manifest 与内容集能从 staging 一次性生成，不手改。

## 3. 选项与取舍

### Apple

| 选项 | 集成方要做什么 | 优点 | 代价 |
|---|---|---|---|
| **A. podspec × 2（`BleHubUniFfi` vendored XCFramework，`BleHubApple` 源码）** | 什么都不用做：`pod install` 自动解析 | RN 生态原生路径；podspec 已经写成 `dependency` 名字，包一变就成立 | 需要一个 pod 源（私有 spec repo 或 trunk）；90 MB 二进制要托管 |
| **B. XCFramework vendored 进 npm tarball** | 什么都不用做 | 完全离线；单一交付物 | tarball 从 285 KB 变成 ~90 MB；npm 缓存/CI 拉取代价大；每改一次二进制就重新发一次 JS 包版本 |
| **C. SwiftPM binary target（URL + sha256）+ podspec 只做薄封装** | RN 侧仍需 podspec；Swift 消费者直接可用 | 二进制与 JS 解耦；sha256 强制校验 | 两套 manifest（Package.swift + podspec）指向同一内容集，需生成器保证不漂移 |
| **D. 继续 `:path` 指向 staging** | 需要本仓库的 `.work/` | 零成本 | 不是交付物；跨机器不可用 |

### Android

| 选项 | 集成方要做什么 | 优点 | 代价 |
|---|---|---|---|
| **E. 发布到 Maven（私有仓库 / GitHub Packages）** | 加一条 `maven { url }` | 坐标已经写好（`dev.blengine:*`）；Gradle 传递依赖、缓存、版本对齐都是现成的 | 需要仓库托管与凭据；发布流程与 ABI 冻结挂钩 |
| **F. `dist/` 里带一个本地 Maven 仓库目录** | 加一条指向该目录的 `maven { url }` | 离线、可复现、坐标不变；AAR 只有 6.7 MB | 仍然要在集成方 Gradle 里加一行；不是一个真正的注册中心 |
| **G. AAR vendored 进 npm tarball（`android/libs/*.aar`）** | 无 | 真正"一条 tarball 装完" | `files(...)` 依赖不传递，`bleng → blehub-android → uniffi` 的传递关系要手写；版本关系藏在 tarball 内 |

## 4. 推荐

**分平台，按"二进制在哪"决定，而不是按"哪个最省事"决定。**

### 4.1 Apple：A（podspec × 2）+ 保留 C 的 SwiftPM 包

- 二进制**不进 npm**：90 MB 会让每次 JS 补丁都重发二进制，也让 npm 缓存失去意义。
- RN 消费者的唯一正确路径是 CocoaPods，而 podspec 已经写好了 `dependency "BleHubApple"` /
  `"BleHubUniFfi"`——**把这个名字兑现**，而不是让每个集成方改 Podfile。
- 同一个 staging 内容集同时生成三份薄 manifest：`BleHubUniFfi.podspec`（`vendored_frameworks`）、
  `BleHubApple.podspec`（源码）、`Package.swift`（Swift/Tauri 消费者，已有模板）。**内容集一个，
  manifest 三个，由 `platforms/apple/packaging` + `stage_backend.py` 生成**，所以三者不可能各自漂移。
- 在还没有 pod 源之前，**D（`:path` staging）是合法的临时替代**，因为它是"包形态未定"的显式表达，
  而不是假装交付。

### 4.2 Android：E 为终局，F 为冻结前的落地形态

- 坐标已经在 `build.gradle` 里，AAR 只有 6.7 MB，Gradle 的传递依赖是真实收益 → **不 vendored 进 npm**。
- 冻结前没有仓库托管时，`dist/` 增加一条 **`kind: maven`** 的包：一个本地 Maven 仓库目录 + manifest
  （`dev.blengine:bleng:0.0.1` 等）。集成方加一行 `maven { url "<dist>/…/repo" }` 即可，**坐标不变**，
  所以将来切到 E 时集成方不用改依赖声明，只改仓库地址。
- 明确**不选 G**：`files()` 依赖不传递，会把三个 AAR 的传递关系手写进 RN 模块，属于重复知识。

### 4.3 Rust（Tauri / 原生宿主）

`crates/bleng-*` 现在通过 path 依赖被 workbench 消费，这是**样例 lane**（`PLAN.md` §5.7），不是发布物。
冻结后若要发布，走 crates.io 或 git tag；在那之前**不引入** cargo 注册中心形态。

### 4.4 `dist/` 的形态

于是 `dist/` 最终是一个**按生态分类型**的包仓库，每个条目一个 manifest：

```
dist/
  @blengine/bleng-protocol/0.0.1/                  kind: npm     (5.8 KB)
  @blengine/react-native-bleng/0.0.1/        kind: npm     (289 KB, 无二进制)
  @blengine/tauri-bleng/0.0.1/               kind: npm     (7.6 KB)
  bleng-android/0.0.1/repo/                  kind: maven   (7.2 MB 本地仓库，3 个坐标)      ← 已实现
  bleng-apple/0.0.1/pods/                    kind: podspec (2 个 pod + 90 MB 二进制)      ← 已实现
  release/0.0.1/                             GitHub Release 附件（tar.gz + SHA256SUMS + RELEASE.md）
```

`manifest.json` 已经有 `kind`（`npm` / `maven` / `podspec`），`package::verify` 按 kind 选规则
（npm：`files` 白名单；maven：坐标路径 + 逐文件 `sha256`；podspec：`spec.name`/`spec.version`/依赖可解析/
每个 slice 的静态库 sha256）。新增 kind 只需在 `tools/package_dist.py` 里加一个分支。

## 5. 迁移步骤（按顺序，每步独立可验）

1. ~~**命名评审**~~ **坐标层已完成（2026-11-29）**：Maven group `dev.blehub` → **`dev.blengine`**，与 npm
   scope 同源（group = 组织，artifact = 产品/引擎：`bleng`、`blehub-android`、`blehub-uniffi`）。
   改的是发布配置（3 个 gradle `groupId`）+ 所有依赖声明 + `tools/package_bleng_android.py` 的 artifact 路径，
   并已重 stage + 重打包（`dist/dev.blengine/…`，3 个坐标），`ffi android-backend-consumer-build` 与
   `ffi android-bleng-build` 均通过。
   **仍未改**：pod 名 / Swift 模块名（`BleHubApple`、`BleHubUniFfi`）与 Kotlin 包名（`dev.blehub.*`）——
   它们是**代码身份**（Swift `import`、Kotlin `import`、`uniffi.toml` 的 `package_name`），改名等于 ABI 级
   变更，应与 ABI freeze 同一次评审；对照表与影响面见 [`package-naming.md`](package-naming.md)。
2. ~~**Android `kind: maven`**~~ **已完成（2026-11-29；2026-11-30 收敛为一个坐标）**：`just package::maven` 把
   `.work/staged/android-bleng-maven` 打成 `dist/dev.blengine/`（`dev.blengine:bleng` 一个坐标），
   `package::verify` 按坐标路径与逐文件 sha256 校验；`tools/test_dist_consumer.py` 还守
   “`build.gradle` 声明的 `dev.blengine` 坐标必须在 staged 仓库里”。Kotlin 后端的
   `blehub-android` 坐标与其 staged 仓库已随 `platforms/android` 退役。
3. ~~**Apple podspec 生成**~~ **已完成（2026-11-29）**：staging 本来就会生成
   `BleHubUniFfi.podspec` + `BleHubApple.podspec`（`stage_backend.py`），所以这一步只是**把已有内容集
   打成包**：`just package::apple` → `dist/bleng-apple/0.0.1/pods/`（2 个 pod、158 MiB；`BleHubUniFfi`
   同时带 XCFramework 与 `Package.swift`，SwiftPM 消费者用同一份内容）。离线校验代替 `pod install`：
   podspec 名字/版本/依赖、`vendored_frameworks` 存在、每个 slice 的 `.a` sha256。
4. ~~**宿主**~~ **已定（2026-11-29）：GitHub Release**。二进制不进 npm，也不需要私有 pod repo /
   Maven 服务器：`just package::release` 产出 `bleng-apple-<v>-pods.tar.gz`（160 MiB → 44 MiB）与
   `bleng-android-<v>-maven.tar.gz`，连同三个 npm tarball、`SHA256SUMS`、`RELEASE.md` 一起上传。
   上传是人工步骤；冻结前不发官方源。
5. **文档**：`integrations/react-native-bleng/API.md` 与 README 的"集成方义务"一节补上 pod/Maven 解析方式。

## 6. 明确不做

- 不把 XCFramework vendored 进 npm tarball（§3 B）。
- 不把 AAR 塞进 `android/libs/`（§3 G）。
- 不为"对称"给 Windows/Linux 造第四种形态；那两个平台仍按 `PLAN.md` 推迟。
- 不在 ABI 冻结前发布任何注册中心包（`PLAN.md` §1.3 的独立评审）。
