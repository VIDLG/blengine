# 包的形态与打包布局（设计，2026-11-29）

## 0. 前提

- 发布物是**包**，不是 App（`PLAN.md` §1.6）；发布前要 ABI 冻结 + 独立评审。
- 本文只定四件事：**一个包里必须有什么、产物放哪里、怎么判「干净」、哪些生成物要提交**。
  具体分发渠道（SwiftPM / Maven / npm registry）是未决项，见 §5。

## 1. 「自包含」要分两层

| 层 | 内容 | 今天的状态 |
|---|---|---|
| **可编译自包含** | JS/TS API、Nitro spec、生成的 `nitrogen/` glue、iOS Swift 源码、Android 源码与 Gradle 脚本、podspec、文档 | **已用白名单保证**（§2） |
| **原生依赖可解析** | Apple：`BleHubUniFfi`、`BleHubApple`（RN iOS lane；2026-12-01 起桌面/Tauri 不再消费它们）；Android：`dev.blengine:bleng` AAR | 按**名字/坐标**引用，由本机 staging 提供；**未决**（§5） |

硬性规则：包里不得出现 checkout 相对路径（例如 `.work/staged/...`、`../../platforms/...`）。
原生依赖要么是一个可发布的坐标，要么是 vendored 进包的文件。

## 2. 工作树 ≠ 包（今天的实测）

`integrations/react-native-bleng` 是一个**工作树**：里面有 CMake 缓存、Gradle 缓存和生成的文档站点。

改动前 `pnpm pack`：

| 指标 | 值 |
|---|---|
| 条目 / 体积 | **2089 / 321 MB** |
| 混进去的东西 | `android/.cxx` **2.2 GB**（CMake 缓存）、`android/.gradle` 9.2 MB、`site/` 2.1 MB 生成站点、`packaging/apple/.build` SwiftPM 缓存 |

它们都没被 git 追踪，但 **pnpm 打包时不读 `.gitignore`**，所以照单全收。

加 `files` 白名单后：

```
entries: 797, size: 280K        # 无缓存、无生成站点、无绝对路径
```

> 另一个真发现：`packaging/apple/Package.swift` 是**模板**（引用 `../BleHubUniFfi` 与
> `Sources/BleHubApple`，两者在树里都不存在，由 staging 填充），因此**不能**进包——第一版白名单把
> 它放进去是错的。判据：包里的每个文件都必须是「集成方直接编译/引用」的东西。

`npm pack` 在本机会崩（`Exit handler never called!`，npm 11 + node 26），所以用 `pnpm pack` 验证；
`files` 白名单对两者都成立。

## 3. 生成物：提交什么、不提交什么

| 目录 | 处置 | 理由 |
|---|---|---|
| `integrations/react-native-bleng/nitrogen/generated/**` | **提交**（723 文件 / 3.5 MB） | 消费者不跑 nitrogen；重生成逐字节一致（已实测 `diff -r` 为空）；diff 就是 spec 变更的原生影响 |
| `crates/bleng-protocol/ts/package.json` | **手写并提交** | 旁边那个 `index.ts` 是生成的，而包名/入口是评审过的人工决定；生成器只重写 `index.ts` |
| `site/**` | 不提交、不入包 | 生成的 TypeDoc 站点 |
| `android/.cxx`、`android/.gradle`、`packaging/apple/.build` | 不提交、不入包 | 构建缓存 |
| `.work/staged/**` | 不提交 | 打包/构建的中间产物 |
| `dist/**` | 不提交 | 打包输出（§4） |

判据：`just react-native::nitrogen-check` —— 重新生成并与已提交的树比对，差异即失败，且**把
重新生成的树留在原地**（那就是修复）。它和 `crates/bleng-protocol/ts/` 的做法一致：生成的契约
产物提交 + 陈旧即失败，而不是让消费者在安装时生成。

## 4. 输出目录：`dist/`

### 4.0 交付物是**包**，不是 artifact

`.work/staged/` 里的 XCFramework、AAR、SwiftPM 装配结果都是**构建输入**：它们是中间产物，没有
manifest、不可安装、可以随时删。交付物必须是集成方用**自己生态的工具**能装进去的**包**：

| 生态 | 包的形式 | 今天的状态 |
|---|---|---|
| npm/pnpm | `dist/@blengine/*/0.0.1/*.tgz` | **已实现**（三条包线） |
| Gradle/Maven | 本地 Maven 仓库目录 `dist/bleng-android/0.0.1/repo/`（`kind: maven`） | **已实现**：从 `.work/staged/*-maven` 合并，坐标是 `dev.blengine:*`；发布到真仓库仍待评审（§5） |
| SwiftPM / CocoaPods | `dist/bleng-apple/0.0.1/pods/`（`kind: podspec`）：两个 podspec + XCFramework + Swift 源码 + `Package.swift` | **已实现**：直接打包 staging 已生成的内容集；托管选 GitHub Release（§5） |

一个包**可以包含** artifact（例如 vendored XCFramework），也可以按**坐标**引用（`BleHubApple`、
`dev.blengine:bleng`）。两种都算包；裸 artifact 不算。这也是为什么 `dist/` 只收包：如果某个原生件
今天只能以 `.work/staged` 形式存在，那说明它的**包形态还没定**，不应该假装它是交付物。

```
dist/
  @blengine/<package>/<version>/   # kind: npm
    <tarball>.tgz                 # pnpm pack 产物
    manifest.json                 # kind, name, version, git-rev(+dirty), entries, bytes, sha256
  bleng-android/<version>/        # kind: maven
    repo/dev/blengine/<artifact>/<version>/…   # 相对布局就是坐标本身
    manifest.json                 # kind, group, coordinates[]（每个文件的 sha256/bytes）
  bleng-apple/<version>/          # kind: podspec
    pods/BleHubUniFfi/            #   <name>.podspec + XCFramework + Sources + Package.swift
    pods/BleHubApple/             #   <name>.podspec + Sources + Package.swift
    manifest.json                 # kind, pods[]（podspec sha256、依赖、每个 slice 的 sha256）
  release/<version>/              # 可直接挂到 GitHub Release 的文件集（§4.3）
    SHA256SUMS  RELEASE.md  release.json  <每个包的单个资产>
```

目录名是**产品标签**（`@blengine/*` 是 npm 名，`bleng-android`/`bleng-apple` 是包线+平台），
不是坐标；Maven 的命名空间写在 manifest 的 `group` 里，所有坐标都必须属于它（`package::verify` 会查）。
同一个包名在 `dist/` 里**只保留一个版本**：重新打包会自动删除旧版本目录。导出同理：`release/` 只保留
当前版本，`package::release` 会删除旧版本目录；手动留下的旧导出会被 `verify` 拒绝、被 `stale` 报成
`stale-export:<版本>`。

校验项（写成一个 verifier，而不是靠人看）：

1. 解包后无绝对路径（`/Users/`、`/home/`、`/private/var/folders/`、`C:\Users\`）。
2. 无 `node_modules`、`.build`、`.cxx`、`.gradle`、`site/`、`build/`，也无宿主文件系统元数据
   （`.DS_Store`、`__MACOSX`、`.AppleDouble`）——文件器访问不能改变发布内容。maven/podspec 打包时直接
   跳过这些名字，所以 `.work/` 里的垃圾也进不了 `dist/`。
3. 无 checkout 相对引用（`.work/`、`/../../`）。
4. `manifest.json` 自证：`sha256` 与 `bytes` 必须与 tarball 实际值一致，`main` 与 `files` 的每个条目
   必须在包里真实存在。
5. 包从**干净 staging** 构建（`files` 白名单是第二道保险）。

1–3 只判「下游构建会读的文件」（`.podspec` / `.gradle` / `.kts` / `.json` / `CMakeLists.txt`），所以
文档里写一句「staging 在 `.work/`」不会被误判，而 `build.gradle` 里出现 `/Users/…` 一定失败。

### 4.1 实现

| 作用 | 位置 |
|---|---|
| 打包一个 npm 源目录 | `tools/package_dist.py npm <source> --dist <dir>` |
| 合并 staged Maven 仓库为一个本地仓库包 | `tools/package_dist.py maven --repo <dir> --repo <dir> --dist <dir>` |
| 打包 staged Apple 本地 pod 源树 | `tools/package_dist.py podspec --source <dir> --dist <dir>` |
| 重校验 `dist/` 里已经存在的包（按 kind） | `tools/package_dist.py verify [--allow-empty]` |
| 列出交付物（kind、name@version、payload、bytes） | `tools/package_dist.py list` |
| 真装一次 dist 产物并 `tsc --noEmit` + `jest` | `tests/consumers/packaged/`（由 `just package::smoke` 驱动） |
| 生成 GitHub Release 附件 + `SHA256SUMS` + `RELEASE.md` + `release.json` | `tools/package_dist.py release`（`just package::release`） |
| 判定 `dist/` 是否过期（含 release 导出） | `tools/package_dist.py stale [--strict]`（`just package::stale` / `package::stale-strict`） |
| 校验版本与 license 在所有声明处一致 | `tools/test_versions.py`（`just package::test`） |
| just 入口 | `package::protocol` / `package::rn` / `package::tauri-guest` / `package::maven` / `package::apple` / `package::all` / `package::verify` / `package::stale` / `package::stale-strict` / `package::list` / `package::smoke` / `package::gate` / `package::release` |

今天有五条包线（三个 npm + 一个 maven + 一个 podspec），版本统一为 `VERSION`（当前 `0.0.1`），
license 统一为 MIT：

| 包 | 源 | 给谁 |
|---|---|---|
| `@blengine/bleng-protocol` | `crates/bleng-protocol/ts`（ts-rs 生成 + `package.json`） | 所有 TS 消费者共享的 wire 类型 |
| `@blengine/react-native-bleng` | `integrations/react-native-bleng` | RN App（含 Nitro glue 与原生源码） |
| `@blengine/tauri-bleng` | `integrations/tauri-plugin-bleng/guest-js` | Tauri 窗口（TS guest 层，Rust 侧由 plugin crate 提供） |
| `bleng-android@0.0.1`（`kind: maven`，group `dev.blengine`） | `.work/staged/android-bleng-maven` | Android Gradle（`dev.blengine:bleng`） |
| `bleng-apple@0.0.1`（`kind: podspec`） | `.work/staged/apple-bleng-react-native` | iOS：CocoaPods `pod 'BleHubApple', :path => '<dist>/bleng-apple/0.0.1/pods/BleHubApple'`；SwiftPM 用同一目录的 `Package.swift` |

Maven 包把 staging 仓库打成**一个**目录：集成方只加一条 `maven { url }`，坐标与
`integrations/react-native-bleng/android/build.gradle` 里写的完全一致，所以将来换成真仓库时，
集成方只改仓库地址、不改依赖声明。Kotlin 后端的 `dev.blengine:blehub-android` 与它自己的 staged
仓库（`.work/staged/android-maven`）已于 2026-11-30 随 `platforms/android` 一起退役，现在这条 Maven
线**只有一个坐标** `dev.blengine:bleng`（它同时带着 Rust Android 后端与其 Java seam）。Apple 包直接收 staging **已经生成**的两个 podspec 与 XCFramework，
验证项是：podspec 的 `spec.name` 等于目录名、`spec.version` 等于 manifest 版本、`spec.dependency`
能在包内解析、`vendored_frameworks` 存在且每个 slice 的静态库 sha256 不变。

`package::maven` / `package::apple` 需要先跑过对应的 staging，所以**不在 `all` 里**；
`package::verify` 按 manifest 的 `kind` 校验已有的条目，**并校验 release 导出**（`release.json` 声明的每个
附件都存在、大小/sha256 对得上，`SHA256SUMS` 恰好列出这些文件+索引本身，导出与包版本一致；
一个没有包的孤岛导出也是失败）。它只做完整性与格式，不重打包——那是后面的 `stale`。

`tools/test_dist_consumer.py` 额外守一条线：`build.gradle` 里属于 `dev.blengine` 组的坐标必须都能在
staged 仓库里找到（staging 不存在时跳过），所以“模块声明的依赖”与“我们能打包的东西”不会默默分叉。

`@blengine/tauri-bleng` 按**包名**依赖 `@blengine/bleng-protocol`。它的 `index.ts` 以前 import
`../../../crates/bleng-protocol/ts/index`——一条 checkout 相对路径，打包后装进 `node_modules/` 会断。
现在按名字 import，开发期由 dashboard 的 tsconfig `paths` / vite `alias` 指回仓库文件；集成期把两个 tarball
都装上即可。

`dist_root` 由 `BLENG_DIST` 覆盖，默认仓库根的 `dist/`（已被 `**/dist/` 忽略：交付物可以随时重建，
不进版本库）。

### 4.2 「换一台机器也能用」的证明

`package::verify` 只证明**包自身**自洽；它不能证明下游装得上。这部分由一条**只消费产物**的消费者
承担：[`tests/consumers/packaged/`](../../../tests/consumers/packaged/README.md)。它的 `package.json` 把每个
包写成 `file:../../../dist/<name>/<version>/<tarball>`，`tsconfig.json` **没有** `paths`/`baseUrl`
别名，所以 `integrations/` 与 `crates/` 的源码永远进不了这个编译单元；两个程序分别 import RN 包与
Tauri guest 包的公开面，`tsc --noEmit` 通过才算数。

```sh
pixi run just package::smoke   # = package::all + pnpm install + tsc --noEmit
```

同一组步骤也在 CI 里跑（[`.github/workflows/packages.yml`](../../../.github/workflows/packages.yml)）：
干净的 `ubuntu-latest` 上装三条 npm 线 → `release` → `verify`（包 + 导出）→ `stale`（npm 按**内容**比对，
所以不同机器打出的 tar 头差异不会误报）→ `sha256sum -c` → 在 `tests/consumers/packaged` 里
`tsc` + jest 对着安装出来的包跑。native 两条线在那种机器上没有 NDK/Xcode 与 staging，`stale` 会报
`unverifiable`（诚实的“不知道”，不是通过）；它们的构建/校验仍是本机 gate。

要点：

- **三步证据：安装 → 编译 → 运行。** `package::smoke` 跑 `pnpm install --ignore-scripts`、
  `tsc --noEmit`、`jest --runInBand`。前两步证明能装上、能编；第三步才证明**装出来的入口能加载并保持
  行为**——RN barrel 在模块加载时就 import `react-native` 与 Nitro bridge，guest 包 import Tauri API，
  少一个文件或漏声明一个依赖时 `tsc` 仍然开心，jest 会当场报。
- **stub 只有三个，且写明理由**：`react-native`、`react-native-nitro-modules`、`@tauri-apps/api`。
  这条 lane 没有原生产物、也没有 Tauri 运行时；其余被测代码全部是安装的 tarball，没有 mock。
- **先打包再装**（recipe 依赖 `package::all`），所以这条 lane 不可能对着旧产物变绿。
- **`@blengine/bleng-protocol` 走 `pnpm-workspace.yaml` 的 `overrides`**：guest 包声明的是 `@blengine/bleng-protocol@0.0.1`，
  这个版本只存在于 `dist/`，pnpm 对每个 spec 独立解析，直接 `file:` 依赖满足不了传递范围。这恰好验证了
  集成方「两个 tarball 都从 dist 装」的真实图。
- **不跟踪 `pnpm-lock.yaml`**：这条 lane 必须跑当前产物，锁文件要么挡住运行要么每次 repack 都要提交；
  完整性由 `dist/<name>/<version>/manifest.json` 的 `sha256` 记录。
- **版本只写两处**：消费者里的 `file:` 路径与源 `package.json`。`tools/test_dist_consumer.py` 比对两者，
  版本漂移会直接失败（不需要 `dist/` 存在，所以离线可跑）。
- **包装的是 TS 源码**，所以 jest 的 `transformIgnorePatterns` 必须放行 `@blengine`，而且 pnpm 下包在
  `node_modules/.pnpm/<hash>/node_modules/` 里，两种布局都要写进模式里——这是集成方会真实撞上的问题。

为什么**不**把 `tests/consumers/react-native-bleng` 改成指向 tarball：那个 App 是 UI/e2e 的宿主，需要
「改完立即被测」；指向 tarball 会让内循环变成「先 repack 再跑」，而“测的是上一次打包的东西”是真实
失败模式。两个职责由两个目录承担，原生侧早就如此（`tests/consumers/android|apple` 只消费 staged
artifact，`react-native-bleng` 是源码宿主）。

实测：`pnpm install` 从 3 个 tarball 装出 215 个包（复用热 store，约 0.3 s），`tsc --noEmit` 无错误，
`jest` 2 suites / 9 tests 通过；它曾经就这样抓到 `guest-js` 里那条 `../../../crates/...` 的 checkout
相对 import。

`package::gate`（= 工具单测 + `verify --allow-empty`）已挂进 `just verify`：干净 checkout 没有 `dist/` 时
通过，有产物时必须全部合法。`smoke` 需要 pnpm/registry（或热 store），因此**不进** `gate`，是显式的证据步骤。

### 4.3 发到 GitHub Release

托管渠道定为 **GitHub Release**：二进制不进 npm（90 MB），但也不需要私有 pod 仓库或 Maven 服务器。
`just package::release` 把 `dist/` 变成**一份可直接上传的文件集**：

| 资产 | 来源 |
|---|---|
| `blengine-bleng-protocol-<v>.tgz`、`blengine-react-native-bleng-<v>.tgz`、`blengine-tauri-bleng-<v>.tgz` | npm 包本体（不重新打包，文件名就是 `pnpm pack` 的规范名，可原样发布/镜像） |
| `bleng-android-<v>-maven.tar.gz` | `kind: maven` 的 `repo/`（解压后就是 `maven { url }` 指向的目录） |
| `bleng-apple-<v>-pods.tar.gz` | `kind: podspec` 的 `pods/`（160 MiB → 44 MiB） |
| `SHA256SUMS` / `RELEASE.md` / `release.json` | 校验和；下载表（每个附件提供哪些坐标/pod）与集成片段；**同一份信息的机器可读索引** |

命名规则（附件是在**一个扁平命名空间**里）：

- `<dist 包名>-<版本>[-<生态>].<扩展名>`。npm 没有 `<生态>`，因为 `.tgz` + `pnpm pack` 的规范名本身就是
  registry 约定（`@blengine/x` → `blengine-x-<v>.tgz`），保留它就能原样发布/镜像；原生包用``kind``
  的生态词（`maven`、`pods`）而不是内部 payload 目录名——裸 `repo` 在 Release 页面上会被读成
  “源码仓库”（GitHub 自己就有 “Source code (zip)”）。
- 两个 `blengine-*` / `bleng-*` 前缀并不矛盾：前者是 npm scope 的规范文件名，后者是产品标签
  （与 `dist/blleng-android`、`dist/bleng-apple` 同名）。
- `.tgz` = npm tarball，`.tar.gz` = 通用归档；两者的区别是“给 npm 吃的”与“解压后指路”。
- 归档根目录仍是 payload 名（`repo/`、`pods/`），所以 `RELEASE.md` 的片段能直接写 `maven { url }` /
  `:path =>`；`RELEASE.md` 的 `Contents` 列告诉你里面是哪几个坐标/pod（不需要解开就知道）。
- `release.json` 是同一事实的机器可读形态：`{schema, version, assets[{asset, kind, package, version,
  sha256, bytes, extract_to?, coordinates?, pods?}]}`。它本身也在 `SHA256SUMS` 里，所以自动化可以只
  “验一次 `sha256sum -c`，再读一个 JSON”；`SHA256SUMS` 必须是纯 `hash␠␠name`（带注释会让 coreutils 拒收）。
  `RELEASE.md` / `SHA256SUMS` / `release.json` 用通用名，因为它们本来就住在 `<version>/` 目录里。

`.tar.gz` 是**确定性**的（固定 mtime/uid/gid/mode、排序，**且不写 gzip 的原始文件名**——否则同一个 payload
换个附件名就会换 sha），所以同一份 `dist/` 重复生成得到相同 sha256。
上传本身是人工步骤：本项目不发官方源，也不在 recipe 里访问网络。

### 4.4 `dist/` 是否过期：`package::stale`

`verify` 只证明**包里自洽**，不证明它是**用现在的输入打的**。而时间戳不可靠：一次重新打包可能字节完全
相同，而“源文件都早于 dist”也不代表内容没变（`git checkout`、`touch`、另一台机器同步都会骗过它）。
所以判据是内容：每个 manifest 已经记下了它自己的输入（npm/podspec 的 `source`、maven 的 `sources` 列表），
`stale` 就照这份记录**把这些输入重新打一遍到临时 dist**，再和已发布的 payload 逐文件比对（大小 + sha256，
`manifest.json` 自身除外）：

```sh
pixi run just package::stale          # 只报告，dist/ 一个字节都不写，也不联网
pixi run just package::stale-strict   # 输入被清掉（无法证明新鲜）也算失败
```

三种结论：

| 结论 | 含义 | 退出码 |
|---|---|---|
| `fresh` | 用当前输入重打会得到同一份 payload（包）或同一套附件（`release/`） | 0 |
| `stale` | 会不同，或已无法重打出这个包（版本/坐标变了、违反交付规则）；逐条列出 `changed:` / `missing-file:` / `stale-file:` / `stale-export:` | 1 |
| `unverifiable` | 记录的输入已不存在（`.work/` 是可删缓存）；**不能说它新或旧** | 0（`--strict` 时 1）|
| `absent` | 只有 `release/`：还没导出过。没有“错的文件集”要修，不算过期 | 0 |

为什么单列 `unverifiable`：干净 checkout 或刚 `clean` 过的机器上 `.work/staged/` 可能没有，这时把“不知道”
报成“过期”会训练人忽略这条输出；`stale-strict` 留给收口/发布前的显式检查。

为什么不进 `gate`：它要重打一遍（Apple pod 包 168 MB），而且依赖 `.work/` 里的原生 staging——`gate` 必须
在干净 checkout 上通过。定位是**发布/交接前的检查**：`package::verify`（自洽）→ `package::stale`（新鲜，
包括 `release/` 是否跟得上包）→ `package::smoke`（下游装得上）→ `package::release`（附件集）。

`stale` 的每一行是包，最后一行是 `release`：它把当前包重新导出一遍到临时目录（不写 `dist/`），再比对
`release/<v>/` 里的附件、`release.json`、`SHA256SUMS`、`RELEASE.md`。所以“重建了某个包却忘了重导 release”
会直接以 `changed:<附件名>` 失败，而不是留一套旧校验和。

实测（2026-11-29，本轮 `dist/` 刚重建）：5/5 `fresh`；把一份拷贝里的一个已发布 `.pom` 改一个字节后，
它精确报出 `changed:repo/dev/blengine/blehub-android/0.0.1/blehub-android-0.0.1.pom` 并退出 1。
`pnpm pack` 的字节确定性也实测过：同一份源码连打两次，sha256 相同（否则 npm 这条会误报）。

### 4.5 平台层在哪里，以及 Rust 宿主怎么消费

> **2026-12-01 更新（先读这一段）。** 桌面/Tauri 的 Apple backend 已是 `platforms/apple-rust`
> （Rust `BleBackend`），`bleng-host` 不再有 `build.rs`、不再需要 Swift 工具链或 bindings-only 包，
> `platforms/apple-host` 与 `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` 已删除。因此下面“Rust 宿主怎样
> 消费 Swift staging”的整段只描述 **RN iOS lane 及其 artifact consumer**，不再是桌面方案。

包里的平台代码只有两种形态：**下游工具链自己编的源码**，和**我们编好的二进制**。没有第三种“藏起来”的做法。

| 层 | 发布物里的形态（实测路径） | 下游需要什么工具链 |
|---|---|---|
| Kotlin（Android 引擎与 bleng 绑定） | `bleng-android` 的三个 AAR：`classes.jar` 里是编译后的 `dev.blehub.*` / `dev.bleng.*`（`blehub-android` 是纯 Kotlin 后端），`blehub-uniffi` 与 `bleng` 额外带 `jni/<abi>/libblehub_uniffi.so` / `libbleng_uniffi.so` | 只要 Gradle；不需要 Kotlin 编译器或 NDK |
| Swift（Apple 引擎 `BleHubApple`） | `bleng-apple` 的 `pods/BleHubApple/Sources/BleHubApple/*.swift`（15 个文件）+ podspec + `Package.swift` | Xcode / CocoaPods / SwiftPM（Swift **源码**分发，因为要跟 App 的 SDK、flags、module 一起编） |
| Swift（UniFFI 生成绑定） | `pods/BleHubUniFfi/Sources/BleHubUniFfi/{blehub,bleng,bleng_supervisor}.swift` + C 头 | 同上 |
| Rust | `BleHubUniFfiNative.xcframework` 的三个 slice（`ios-arm64`、`ios-arm64_x86_64-simulator`、`macos-arm64_x86_64`）里的 `libbleng_uniffi.a`；Android 在 `blehub-uniffi` / `bleng` 两个 AAR 的 `jni/` | 不需要 Rust |

两条 UniFFI flavor 不能混（历史说明，适用 RN iOS 方向）：`dist/bleng-apple` 装的是 **static** flavor（App 方向，自带 Rust
镜像）；`dist/bleng-apple` 的 `pods/BleHubUniFfi` 里带 `BleHubUniFfiNative.xcframework`，所以它**不是**一个已经链接
`blehub` 的 Rust 进程（例如以前的桌面 Swift 链接）的输入。桌面路径已删除；剩下需要区分 flavor 的只有 RN iOS
与它的 artifact consumer。

**Rust 宿主（想自己写 `bleng-desktop` 那类程序）今天的真实状态（2026-12-01）：** 桌面宿主直接链接
`platforms/apple-rust`，所需 Cargo edge 只有 `bleng-host` 的 `apple-rust-backend` feature，不需要 Swift
工具链、环境变量或 staging。下面三条与后续几段保留的是 **Swift staging 的历史**（RN iOS 方向仍用）：

1. workspace `publish = false`，且 crate 之间只有 `path` 依赖（发 registry 需要给每个依赖补 `version`）。
2. `crates/bleng-host/build.rs` 在 `apple-backend` 下执行
   `swift build --package-path <CARGO_MANIFEST_DIR>/../../platforms/apple-host`，并按环境变量
   `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` 找 bindings-only 包。
3. Swift 源码与 `platforms/apple-host` 在仓库里，生成物（bindings-only 包）不在仓库里。

所以下游目前只有一条可行路径：**按 git tag 消费**（Cargo 会把整个仓库 checkout，path 依赖与
`../../platforms/…` 都能解析），并显式指向 bindings-only 包：

```toml
bleng-host = { git = "https://github.com/VIDLG/blengine", tag = "v0.0.1", features = ["apple-backend"] }
```

```sh
BLEHUB_APPLE_UNIFFI_PACKAGE_PATH=<解互后的 bindings-only 包> cargo build   # 需要 Swift 工具链
```

缺的那一块（**尚未实现，候选方案**）：把 bindings-only 包作为一条 dist 包线发出去（`bleng-apple-host`，
kind `swiftpm`，payload `swiftpm/`，发布附件 `<name>-<v>-swiftpm.tar.gz`）。它的校验规则与其它 kind 同源
（无绝对路径、无 `.swiftpm`/`.build` 缓存、`Package.swift` 存在），另外加一条方向约束：
**不得包含任何 xcframework**，否则它就退化成 static flavor。这样下游不需要跑我们的 staging，也不需要知道
flavor 规则。若以后要免掉 Swift 工具链，再另开一条二进制包线（预编 `libBlengAppleLauncher.a`，`build.rs`
优先链接它）——那会把 macOS 最低版本与 Swift ABI 变成发布承诺，属于 freeze 之后的决定。

补充事实：`crates/{blehub,bleng,bleng-supervisor}` 都无条件 `uniffi::setup_scaffolding!()`，所以 Rust 宿主进程
自己导出了 `uniffi_*` 符号——这正是 bindings-only 包必需、也是将来预编 launcher 可行的原因。

**为什么不把 `platforms/apple-host` 合并进 `crates/bleng-host`**（常见提议）。它不会让下游更直接，
因为真正的两个输入是 `platforms/apple` 的 Swift 源码与 bindings-only 生成物，移动一个几十行的 shim
不改变这件事；而且：

- **一个 `@_cdecl` 有两个消费者**：macOS 宿主由 `bleng-host/build.rs` 链接，iOS App 由 Xcode 工程链接
  （当时的 `tools/tauri_mobile/ios_apple_link.py`，已随 `apple-host` 一起删除）。两者必须链接**同一份** launcher，否则两边可能以不同方式
  构建 backend；它就是靠“在 `platforms/` 里独立”来被两边共享的。
- **分层**：`platforms/` 是平台层（生产 backend 与它的宿主组装），`crates/bleng-host` 是库层的组装根。
  让一个 Rust 库拥有平台 Swift 源码，会把平台实现细节塞进库层；iOS 侧还得跨 tier 引用一个 Rust crate
  目录里的 SwiftPM 包，比现在更糟。
- **唯一支持“必须合并”的前提是 crates.io 发布**：`cargo package` 不能引用 crate 目录之外的文件，所以
  要发 registry 就得把整条 Swift 依赖链搬进 crate，或改用预编归档。当前策略是 freeze 前按 git tag
  消费（整个仓库都在 `$CARGO_HOME/git/checkouts/` 里），因此不需要。

要“下游零环境变量”，正确做法是上面 B：预编 `libBlengAppleLauncher.a` 放进 `dist/`（可校验、可归档），
`build.rs` 优先链接它；这不是源码层合并能替代的。

**理想终点（尚未实现）**：把 bindings-only SwiftPM 包变成仓库里的**一等公民**——生成物提交、并有重新生成
门禁（与 `nitrogen/generated`、`crates/bleng-protocol/ts` 同一纪律），两个 `Package.swift` 的默认回退从
`.work/staged/…` 指向它，环境变量只当覆盖。这样下游只差一个 Swift 工具链：

```sh
cargo build --features bleng-host/apple-backend   # crate 走 git tag，不再需要任何 BLEHUB_* 变量
```

把预编 launcher（B）作为其后可选的一步，用来去掉工具链要求。两者都不需要把 `apple-host` 合并进 `bleng-host`。

## 5. 明确推迟的决定

以下每一条都已有独立的评审材料，此处只保留索引：**原生件形态见
[`native-package-channels.md`](native-package-channels.md)**（含 AAR/XCFramework 的实测尺寸、选项矩阵与推荐）。

- **Apple 原生件渠道**：推荐“podspec × 2 + 保留 SwiftPM 包”，二进制不进 npm（90 MB）——**包已实现**
  （`package::apple`，`kind: podspec`）；**托管定为 GitHub Release**（§4.3），上传人工完成。
- **Android AAR**：Maven 坐标为终局，冻结前用 `dist/` 里的本地 Maven 仓库目录（`kind: maven`）——
  **已实现**（`package::maven`，坐标 `dev.blengine:*`，发布名 `bleng-android`）。
- **版本与 license**：统一为 `VERSION` 文件（`0.0.1`）与 **MIT**；`tools/test_versions.py` 在所有声明处
  （npm / Gradle publication / podspec 模板 / Maven artifact 路径 / 消费者 `file:` 路径）比对，漂移即失败。
  开发期仍不承诺版本兼容（D8）。
- **Tauri 移动端的形态**：iOS 目前要求 App 工程自己加 SwiftPM 包（没有可“安装”的包），Android 是
  Kotlin bootstrap + AAR。要不要做成可安装形态，需要单独评审。
- **官方源**：npm / crates.io / Maven Central 的发布要等 ABI 冻结 + 独立评审；在那之前只有本地 `dist/`。

## 6. 今天已经做完的

1. `nitrogen/generated` 从 ignore 改为 **tracked**（`.gitignore` 里就地写了理由），可复现性已实测
   （`npm run generate` 后 `diff -rq` 为空，723 文件 / 3.5 MB / 无绝对路径）。
2. RN 包加 `files` 白名单：实测 `321 MB / 2089 条目 → 280 KB / 797 条目`，并移除了那个模板
   （`packaging/apple/Package.swift` 引用包内不存在的路径）。
3. 新增 `just react-native::nitrogen-check`（重生成 + 比对，失败时把新树留在原地）。
4. 修掉两处「仓库布局泄漏到包」的真实缺陷：`android/build.gradle` 的构建输出重定向改为
   `BLENG_RN_ANDROID_BUILD_DIR` 环境变量 opt-in；`android/settings.gradle.kts` 移出包。
5. `dist/` 流水线：`tools/package_dist.py`（npm/maven/podspec/verify/list/release）、
   `tests/consumers/packaged/`（只消费产物的消费者：安装 → `tsc` → `jest`）、`just/package/mod.just` 的整套
   recipe，`package::gate` 已挂进 `just verify`。五条包线都实测通过（`dist_packages=5 verified=5`：3 个 npm
   tarball + `bleng-android`（`kind: maven`，3 个坐标 7.2 MB）+ `bleng-apple`（`kind: podspec`，2 个 pod
   168 MB）；`package::smoke` 装 3 个 tarball、`tsc` 无错、`jest` 2 suites / 9 tests 通过）。
6. 修掉第三条包线的真实缺陷：`@blengine/tauri-bleng` 的 `index.ts` 原来按 checkout 路径 import wire 类型，
   现在按 `@blengine/bleng-protocol` 包名，并新增该包（`crates/bleng-protocol/ts/package.json`）。
7. 发布形态：版本统一到 `VERSION`（`0.0.1`）、license 统一到 MIT（根 `LICENSE` + 每个发布的 manifest）、
   新 `package::release` 产出可直接挂到 GitHub Release 的附件集（`SHA256SUMS` + `RELEASE.md`）。
8. 工具单测 65 个（`tools/test_package_dist.py` 38 + `tools/test_dist_consumer.py` 17 + `tools/test_versions.py` 10），
   全离线。
9. 本文。

## 7. 可移植性（2026-11-29 审计）

对 1903 个 tracked + 949 个 untracked-but-visible 文件做了一次扫描：

| 结果 | 数量 |
|---|---|
| 代码/配置里出现开发机绝对路径 | **0** |
| 干扰项 | `examples/desktop/cli/src/agent_tests.rs` 的 12 处在用**假 home** `/Users/anna`（测试夹具，正确做法）；`.plan/PLAN.md` 一处是中文串误报 |

但第二类可移植性问题真实存在：**checkout 相对路径**。已修一处：

```groovy
// integrations/react-native-bleng/android/build.gradle（修前）
layout.buildDirectory.set(rootProject.file("../../../.work/react-native-bleng-android/${project.name}"))
```

`rootProject` 是**消费方 App** 的 Gradle 根，所以下游把包装进 `node_modules` 后，这一个库模块会把构建输出写到
**他们项目的三层之上**。现在改成 opt-in：只有显式设置 `BLENG_RN_ANDROID_BUILD_DIR=<绝对目录>` 才重定向，
安装副本保持 Gradle 默认，不向别人的项目外写东西。本仓库的 just 在构建时设置这个变量，把产物留在
`.work/react-native-bleng-android`。已用 `formal-host-android-build` 验证。

同一天把 `android/settings.gradle.kts` 从包的 `files` 里移出：它写死了 `.work/staged/*-maven`，是本仓库
开发用入口，不是下游要读的文件。

仍存在的「仓库内相对依赖」（都是**样例/本机**用途，不属于下游契约）：本仓库 RN host 的 `settings.gradle`
（在 `tests/consumers/react-native-bleng`，不在包里）指向 `.work/staged/*-maven`；`platforms/apple*` 的 manifest 在
环境变量缺失时回落到 `../../.work/staged/…`；`BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` 必须是绝对路径（由 build
script 校验）。
