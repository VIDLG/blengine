# BLEngine 项目计划

**已批准；本文是 BLEngine 唯一的架构计划。** 维护与发布顺序为 **Phase 3 Apple（macOS 先行、iOS 独立验证）→ Phase 4 Android → Phase 5 Apple + Android v0.1 ABI freeze**。ABI 未冻结；实施并行、评审就绪、离线通过、历史候选通过均不改变退出顺序。Phase 7 macOS 桌面单独验收。

- 产品与包：§1；四层结构与组件职责：§2–5、§10–12；行为与验收：§1.4、§6–9、§13–16。§16.1.9 是取消和有界提交的补充决策。
- [研究资料](../docs/research/README.md)解释取舍，[执行指南](../docs/testing/README.md)说明如何取证，[候选报告](../docs/testing/reports/README.md)保存结果与失败。它们不另立计划，也不自动更改门禁。历史名称、迁移记录与原始证据见文末归档索引。

## 1. 项目目标

BLEngine 是以 Rust 为核心的跨平台 BLE Central。应用使用统一的 adapter、扫描、设备、连接、GATT、命令和事件模型。平台差异通过能力、可选字段和结构化错误表达，不伪造一致性。一个平台只维护一个生产 backend；平台实现、框架适配和发布包是不同的验收对象。

### 1.1 v0.1 必须支持

- adapter 可用性、开关和权限/授权状态
- 开始扫描、停止扫描和持续 advertisement 更新
- service UUID、设备名、manufacturer data 等基础扫描条件
- 连接、主动断开和被动断连
- GATT service、characteristic、descriptor 基础发现
- characteristic read
- write with response / without response
- notification / indication 开启、数据和关闭
- RSSI 读取
- 命令成功、失败、平台确认的超时/取消、caller deadline、重复和过期/晚到事件的统一 contract 与下游 reference handling（`bleng-core` 不内建 command tracker）
- 平台 capability 查询
- 幂等且线程安全的资源关闭
- Apple 与 Android 共享行为测试和真实外设闭环
- Apple/Android 独立、只消费 staged/release artifact 的 clean consumer；它们是 v0.1 packaging gate

### 1.2 设计时预留，但不阻塞 v0.1

本节指超出已批准能力的通用化工作。已有的显式 `autoConnect` 请求、后台连接场景、GATT 失效与平台特定 cache 操作不扩展为自动重连或后台运行保证。框架包按 §1.6、§5、§14 独立取证。

- Android PHY
- 按具体服务范围增量修复 GATT 数据库，以及原始 Service Changed 报文的对外透传。现有会话失效观察见 §7。
- background scan / background connection
- Linux 多 adapter
- 持久化设备身份恢复（库内存储/恢复；应用自己保存 `platformId` 并调用 `adoptPlatform` 不属此限，见 §1.3.1）

### 1.3 明确不做

- 把 BLE Peripheral / GATT Server 作为 BLEngine 发布给下游的产品能力；`tests/peripherals/` 中仅服务于 Central 验证的项目测试 fixture 不受此限制
- Classic Bluetooth
- 用 MAC 地址承诺跨平台、跨安装或长期稳定的设备身份（§1.3.1 的 `platformId` 只暴露平台线索，明确不作此承诺）
- 把所有平台错误压扁成字符串
- 在公共 API 暴露 WinRT、Android、CoreBluetooth 或 D-Bus 对象
- 在 backend trait 中暴露 `Future`、Rust stream 或平台 async 类型
- `bleng-core` 自建 Tokio/async executor、后台线程池或事件循环
- 设备选择、排序、收藏、分组、持久化 inventory 和跨进程身份恢复
- 库自行决定连接、自动重连、重试退避、连接保活和业务 session orchestration；系统丢失后的受限恢复仅按 §1.5
- 固件升级、业务协议、产品设备模型、fleet management 和云端同步
- 多应用订阅合并、后台任务调度和复杂资源仲裁
- 通用异步 `ShutdownCommand`；四个平台都没有统一的整体 BLE shutdown completion，v0.1 只提供本地幂等 `dispose/close`
- 等所有平台完整后才发布第一个版本
- 让框架桥接取代 Rust 契约、复制平台实现或另起生产镜像。未通过 ABI freeze 和独立发布评审不得向公共注册中心发布

#### 1.3.1 已实现（2026-11-29）：平台持久身份 `platformId` 与免扫描重连

- 在设备清单记录上增加**只读、不透明、可缺省**的 `platformId`（iOS
  `CBPeripheral.identifier`；Android 平台给出时取 `BluetoothDevice.address`）；不承诺跳平台/
  OS 版本/重装稳定，不进入日志与 `run-status`。
- 新增 `adoptPlatform(platformId)` 与后端命令 `AdoptPlatform`（答案为 `PlatformPeerAdopted`）：
  iOS 用 `retrievePeripherals(withIdentifiers:)` 解析（未知即类型化 `NotFound`）；Android 只在平台/
  后端**已知**的地址（缓存 peer、`bonded`、`connected`）中解析，未知即 `NotFound`，**绝不**连接任意地址。
- `PeripheralId`/`key` 语义不变；开机自启、重连退避、session orchestration 仍属应用或平台
  （§1.2/§1.3 不变）。本项是 ABI 变更，需已评审的 DTO/快照更新，不能为过门禁直接 `snapshot-update`。
- 竞品的其余便利（connect 配置包、订阅监听、拓扑融合）不需 ABI 变更，只在 JS 层组合
  `begin*/wait`；不得另立 native API（见 `docs/research/react-native/api-competitor-comparison.md` §10）。

设计与取舍、平台事实、待评审问题：[`docs/research/cross-cutting/device-identity.md`](../docs/research/cross-cutting/device-identity.md)。

---

### 1.4 功能收敛验收清单（2026-10-25 用户授权完善）

本表把 §1.1、§5.6.2 和 §16.1.9 的既定要求细化为可检查边界，不增加产品能力。每项必须关联实际实现和有意义的测试断言；具体候选的状态、红绿结果和剩余缺项记入 [功能审计报告](../docs/testing/reports/2026-10/2026-10-25-core-functional-convergence.md)；F15 的实现/模型/真实系统分层及后续修复见 [平台 loss 审计](../docs/testing/reports/2026-10/2026-10-26-platform-loss-functional-convergence.md)。这些报告不另立架构计划，也不将模型输入或手动 replacement 当作真实系统恢复。较早的日期段落是历史快照，不能以其中的“骨架”“crate-private”“已通过”替代当前源码和证据。

| ID | 既定功能 | 收敛要求 |
|---|---|---|
| F01 | 统一 DTO、capability 与输入校验 | UUID 规范化、长度/UTF-8 字节边界、二进制值和完整 typed error 保留；非法请求在 dispatch 前拒绝且零 event。Capability 不伪造平台支持，也不替代异步结果。 |
| F02 | assembly、ingress 与关闭 | 失败原子性、weak ingress、bind/active/closed 边界、command 与 dispose 互斥、in-flight delivery drain、重复关闭共享 cleanup 结论、late callback 不恢复旧 owner。 |
| F03 | adapter 初始化与状态 | 单次初始化及前置条件，精确 snapshot + terminal；PoweredOff/Denied snapshot 可正常返回，不等同于 BLE 操作可执行。这里观察系统状态，不增加应用控制 OS 权限/radio 的 API。 |
| F04 | 扫描 | 单 backend scan、start/stop、持续广告、service UUID/name prefix/manufacturer company ID 基础过滤、失败/被动停止/迟到回调与重新扫描；不新增任意 manufacturer payload predicate 或多逻辑 scan 虚拟化。 |
| F05 | 连接与多设备 | 同 Peripheral 独占、不同 Peripheral 独立、进度与最终状态区分、主动/被动断连、显式重连新 identity、断连仅退役所属连接；普通 `BackendGate` 命令路径不自动重连或重放操作。系统中断恢复的能力边界和目标策略见 §1.5。 |
| F06 | aggregate GATT discovery | service/characteristic/descriptor 元数据、实例 ID 与 connection/session 相关性、rediscovery barrier、失败与旧回调隔离；本项仅验发现，不以此证明 descriptor read/write、Service Changed 或 cache invalidation。 |
| F07 | characteristic read | 已提交 GATT 身份、二进制值、精确 domain/terminal、失败重试与旧 reservation 安全退役；不把 caller deadline 当作 native read 已结束。 |
| F08 | 两种 characteristic write | bytes 和模式映射、response completion、without-response 本地提交与 native slot 分离、失败/断连/迟到结果；不承诺远端交付、回滚或自动重试。 |
| F09 | notification / indication | enable/value/disable 分离、strict mode 与 actual mode、subscription 身份、失败保留/退役、disable 后 silence 和 rejected-disable continuity；已知平台失败不得由合成事件或放宽判据关闭。iOS 已接受的候选级 continuity 限制见下，不改原 gate verdict。 |
| F10 | connected RSSI | 精确 command/connection 关联、typed value/error、同 native lane 有界调度、断连和迟到结果隔离。 |
| F11 | 一次完成与投影隔离 | dispatch acceptance 与 domain/terminal 分层、callback-before-return、乱序、同步拒绝零 event、重复/未知/过期事件分类；BackendGate 不新增 tracker，Bleng/reference projection 不让旧 session 替换新状态。 |
| F12 | deadline、cancel 与 typed handle | §16.1.9 的 control/result 分离、并发 wait/cancel、一次领取、回执未决时不丢 reservation、已完成未领取结果跨正常 shutdown 保留、pending close 返回 Closed、fault 不伪装成功。既定 operation 类型的 handle surface 与 convenience 包装须补齐；具体新增公开签名仍须显式评审。 |
| F13 | runtime、容量与异常清理 | actor 不阻塞 BLE callback、mailbox/event/waiter/native lane 有界、溢出 fail closed、dispatch panic/worker stop/cleanup failure 明确、无静默丢 terminal 或无限 tombstone。 |
| F14 | Rust / FFI / artifact 可用性 | 公开 Rust 返回类型可命名；Stable UniFFI typed handle/result/error 的必要 foreign runtime 验证；Apple/Android 各自 artifact-only consumer 与 package-line single-image，无 checkout leakage。 |
| F15 | 平台故障与恢复边界 | 对承诺操作验证适用的 queued/active cancellation、watchdog、断连、radio/permission loss 和旧代隔离；read loss、ATT REJECT、fresh-Probe 恢复不外推为 write/CCCD loss 或 same-owner 恢复。System-loss recovery 必须区分自动尝试、显式 manual reconnect、platform-timeout 和 manual-reconnect-required；无法实现或平台不保证的行为应显式裁决，不假绿。 |

**选测规则：**按 owner 与风险选择能区分错误实现的代表性断言，覆盖合法路径、拒绝/失败和相关生命周期竞态，不要求每个参数/平台/事件顺序的全笛卡尔积。不用单测数量或覆盖率百分比代替本表映射。Rust 确定性测试证明算法和状态机，必要 foreign/runtime/RF 证明各自边界；low-level RN RF 不冒充 Bleng 或 public RN surface。Android 继续只使用现有一台真机，不新增多版本强制门槛。

**交接规则：**已知缺少实现、缺少测试、平台未验证与已测失败分别列出；补齐影响既定功能的缺项或取得明确的限制裁决后，才交付集中核心 review。最终 ABI freeze、审核后的同候选发布闭环与长期 stress 仍按 §14 后置；§1.2–1.3 的范围不因清单完善自动转正。

**iOS continuity 限制裁决（2026-10-26 用户明确接受）：**在已记录的 iOS/CoreBluetooth 版本与候选上，CCC disable REJECT 后原 subscription 的 continued-value delivery 不作保证。保留真实失败及 typed error，不合成 value、不自动 re-enable/reconnect、不宣称远端已关闭；原 continuity gate 仍为 failed/pending，不改为 Passed，也不因接受限制扩大为所有 Apple 系统的结论。该项不再单独阻塞集中核心 review，但仍须在发布能力说明和平台验收中披露；其他 F15 平台 loss / same-owner 缺口没有被接受或关闭。显式断连/重连/重订阅仍是待取得专项证据的恢复路径，不作为已验证 workaround。事实边界见 [RN + sniffer](../docs/testing/reports/2026-10/2026-10-24-rn-ios-ccc-disable-v2-a-sniffer.md)、[生产 Native HIL](../docs/testing/reports/2026-10/2026-10-24-ios-native-hil-ccc-disable-reject.md) 与 [当前关闭条件](../docs/testing/reports/2026-10/2026-10-26-platform-loss-closure-readiness.md)；不重复 RF 仅为 reconfirm 已知失败。

### 1.5 Recovery architecture（2026-10-31 用户批准）

[历史恢复设计](../docs/architecture/bleng-recovery.md)中的 `Supervisor` 是旧设计对跨 owner 策略、编排与上下文校验的统称。当前没有独立的 Supervisor 组件。单代 `Bleng` 不自行替换 owner；平台 backend 负责 native 句柄、回调关联和清理，宿主负责系统设置、设备租约、外设和最终判定。只在有效 owner 上提交，生命周期竞争须有明确拒绝；旧代操作、事件、身份和连接不得跨代。普通取消和 watchdog 恢复按 §16.1.9，不触发本节系统恢复策略。

恢复按[运行时所有权](../docs/architecture/README.zh-CN.md)分类。`same-owner` 保留原 `Bleng` 和 backend，允许 backend 内部更换原生管理器。`fresh-owner` 在同一进程中退役旧 owner 并重新装配。`fresh-process` 需要新进程与新 boot 身份，原进程退出不能证明资源归零。重新连接始终需要新 `ConnectionId`，不能仅凭新连接断定更换了 owner。

分别记录 `same-owner-recovered`、`fresh-owner-recovered`、`fresh-process-recovered`、`platform-timeout` 和 `manual-reconnect-required`。R5 仍须有明确授权的真实 RF 候选。启动时关闭再开启的 [iOS 记录](../docs/testing/reports/2026-10/2026-10-22-rn-ios-radio-gate-fixed3.md) 不证明活动连接丢失后恢复。

**目标策略，尚未作为公共自动恢复能力交付。** Android 用户打开系统 Bluetooth 后，恢复策略可执行一次有界尝试。iOS 用户在 Settings → Bluetooth 打开 Bluetooth 后，App 只能尽力恢复，不能程序化打开 radio，也不能保证 CoreBluetooth 重新交付 advertisement callback。自动尝试失败后，UI 的“重新连接”必须是一次显式、可审计的 fresh-owner recovery，而不是对旧 `Bleng`、旧 `CBPeripheral` 或旧 connection 重试：旧 operation 必须逐一 terminal，旧 owner/backend/event reader 必须退休并证明 resource-zero，随后创建新 owner/backend，使用新 connection/GATT/subscription identity，重新 retrieve/scan/connect/discover/subscribe，并以真实 value 验证成功。每次点击最多启动一个 bounded attempt；不能切换 radio、合成 event、用 sniffer 替代 App callback 或进入 retry loop。失败必须发布 `platform-timeout` 或 `manual-reconnect-required`，不能将 Bluetooth ON readback 当作 BLE recovery success。

早期 iOS same-owner、原生管理器重建及 fresh-owner 候选均未恢复 advertisement callback，保留失败记录。[后续 iPhone 专项](../docs/testing/reports/2026-12/2026-12-13-ios-system-recovery.md)中，RN 在系统蓝牙中断后以原 owner 重新扫描、显式重连并读回真实值，未证明发生管理器换代。权限中断的原进程消失，该项仍为失败，重新授权后的冷启动仅属 fresh-process 证据。Tauri 的系统拉起与恢复回调也不证明 GATT 续传。整体 system-loss gate 仍未通过，模型、spike 和生命周期冒烟不能替代 RF 证据。

未来公开恢复接口须在双端确定性、runtime、package、HIL 取证后单独评审，只允许高层 intent/state/result。JS 不接触原始 recovery signal、plan、generation 或 BLE handle，不编排重试、旧代退休、替换或资源归零。自动恢复失败不得隐藏。

**正式扫描契约**（[设计与测试边界](../docs/research/react-native/react-native-bleng-scan-contract.md)）：同步 begin 返回不透明能力，启动 wait/cancel、单个 pending pull、独立 stop 各自结算。Rust 在同一 owner 内投影，不增加第二个 reader/runtime。每次扫描按 64 条广告和 256 KiB 双重限额；溢出明确失败，保留 stop/close 控制，不隐式重试或重启。按 scan 和 owner 校验早到及异步排队事件，关闭撤销旧交付，重复启动拒绝不得撤销已接纳的真实请求。不得为测试增加绕开正式能力的 JS 入口。

### 1.6 发布形态：五个 SDK 归档与一个 macOS arm64 CLI 归档

已发布的 `v0.3.0` 保持原样。从下一次 GitHub Release 起，正式附件为以下**六个归档**（三个框架包、两个共享原生 SDK 归档、一个独立 CLI）及 `release.json`、`SHA256SUMS`。包标识不变，`<v>` 取自 `VERSION`。不发布示例、测试宿主或独立 Swift/Kotlin SDK。

| 公开归档 | 包标识或目标 | 边界 |
|---|---|---|
| `react-native-bleng-<v>.tgz` | `@blengine/react-native-bleng` | TS API、ubrn 生成的 TS/C++ JSI 绑定、双端桥接和 SwiftPM 装配 |
| `tauri-bleng-<v>.tgz` | `@blengine/tauri-bleng` | 仅含 JS guest 及随包生成类型，无 `@blengine/bleng-core` 传递依赖 |
| `flutter_bleng-<v>.tar.gz` | `flutter_bleng` | Dart FFI 插件、`uniffi-dart` 生成绑定及 `hook/build.dart`，覆盖 iOS、Android、macOS |
| `bleng-android-maven-<v>.tar.gz` | `dev.blengine:bleng` | RN 与 Flutter 共用的 Maven 仓库，单个精简 AAR 含 Java 接缝、生命周期支持及 `libbleng_ffi.so` |
| `BlengFfiNative-<v>.xcframework.zip` | `BlengFfiNative` | RN iOS 与 Flutter iOS、macOS 的 SwiftPM 清单引用同一静态二进制及校验和 |
| `bleng-desktop-<v>-macos-arm64.tar.gz` | `bleng-desktop` | Apple Silicon Mac 上独立运行的 CLI，内嵌 Dashboard 和 MCP，未做分发签名或公证，不含实验室参数 |

CLI 是第六个正式归档，不是临时 CI 产物，也不是 SDK 依赖。下载、`shasum` 校验、解压和使用见[桌面应用指南](../apps/bleng-cli/README.zh-CN.md#下载与运行)。

完整 Tauri 接入还需从同版本 git tag 或对应源码路径引入 `tauri-plugin-bleng`，选择后端（Apple 启用 `apple-backend`，Android 目标自动链接）并配置 Tauri ACL。插件直接装配 Rust，Android 子工程从源码编译 Java 接缝，不使用移动端 UniFFI 二进制。

RN 与 Flutter 集成方无需安装 Rust/NDK。生成的 Kotlin 绑定和 JNA 仅供内部测试。Apple 只走 SwiftPM，完整 `BlengFfi` 工程保留在 `dist/bleng-apple/<version>/` 供本地和 CI 测试，公开的 Apple 原生 SDK 附件只有 XCFramework ZIP。RN 的 `BlengReactNative.podspec` 仅用于 CLI 自动链接发现，Flutter 不带 podspec。静态库头文件及 `module.modulemap` 置于 `Headers/BlengFfiNative/`，避免 Xcode 冲突。

`.work/staged/` 提供构建输入。`package::all` 只打包 RN、Tauri guest 和 Flutter。开发用的 `.tgz` 在 `dist/@blengine/<name>/<version>/` 保留 pnpm 原生 `blengine-` 前缀。`@blengine/bleng-core` 是 wire 和 dashboard 共用的内部 TS 源码，与 `@blengine/bleng-wire` 一样不单独打包。`desktop::cli-release` 在 macOS arm64 构建标准 CLI，`package::desktop-cli` 将它单独打包，完整 `package::release` 合并六项输入。

**下游 App 的签名与公证**属于集成方：他们用**自己的**证书/keystore/profile
签名发布**自己的** App，并在**自己的** `Info.plist` / `AndroidManifest.xml` 里声明蓝牙用途与权限
（`NSBluetoothAlwaysUsageDescription`、`BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT`、后台订阅所需的
`connectedDevice` 前台服务等）；这些义务已写在 `integrations/react-native-bleng/API.md`。
链接器生成的 ad-hoc 签名不等于分发签名或公证。实体 iPhone 测试宿主需要开发签名。获授权的私有受管 Mac 可使用已有 Apple Development 凭据，钥匙串解锁与系统授权仍由人工完成。

ABI 尚未冻结。GitHub Release 不向注册中心提交包。按 §1.3，公共注册中心发布仍须先完成 Phase 5 的 Apple + Android ABI freeze 和独立发布评审。

[打包分层](../docs/research/integrations/packaging.md)与 [原生包通道](../docs/research/integrations/native-package-channels.md)描述构建和分发，不是 Rust 架构层次。版本唯一来源为 `VERSION`，许可证 MIT。用 `pixi run just package::version-check` 检查清单、锁文件和双语日志；`package::all`、`package::apple`、`package::maven` 及两端 SwiftPM manifest 任务生成本地包，`package::verify`、`package::stale`、`package::smoke`、`package::gate` 校验。`package::release` 只导出含校验和、清单和说明的发布文件集，不代表已发布。[发布工作流](../.github/workflows/release.yml) 可上传 GitHub Release。工作流传入的 tag 用于选择构建对象。版本一致性检查无法证明生产环境的保护规则已配置或发布已获批准。

## 2. 已确定技术方案

Rust 2024、Cargo workspace；Stable UniFFI `0.32.0` 的宏、生成器和运行时按锁文件同步。相邻 checkout 只用于审计，不参与生产生成。项目工具由 Pixi 管理，统一入口为 `pixi run just <recipe>`。

| Rust 层 | 所有者 | 责任与依赖 |
|---|---|---|
| L0 契约与共享基础 | `crates/bleng-core`、`crates/bleng-backend-kit` | 前者拥有 `BackendGate`、`BleBackend`、命令、事件、DTO、错误及共享观察事实；无 runtime、worker、timer、mailbox 或 BLE 状态机。后者复用 watchdog、扫描谓词、校验和加锁回调交付。均不得向上依赖。 |
| L1 平台 | `backends/{apple,android,in-memory}` | 只依赖 L0，实现同一 Rust trait。前两者拥有原生资源；内存实现不是 RF 证据。 |
| L2 引擎 | `crates/bleng` | Tokio actor、逐命令 reservation、有界观察、关闭与资源归零；`failure.rs` 统一失败投影。`provider` 按 `BackendChoice` 选择显式启用的 backend，默认不链接平台实现。 |
| L3 接入 | `crates/{bleng-ffi,bleng-wire,bleng-server}`、`integrations/` | 外语镜像、daemon 协议与服务、框架适配分责。Tauri 只经 `bleng` 和 `bleng-core` 接入，不依赖 daemon 或示例。 |

### 2.1 选择性参考（非架构基线）

#### `btleplus`

CodeGraph 检查当前 `espkit/crates/std/btleplus` 后，BLEngine 只借鉴少量领域语义：

- `PeripheralSnapshot` 中 local name、advertised services、manufacturer data、service data、RSSI、connectable 等 advertisement 字段。
- scan-time observation 与较稳定 device identity 分离；同一 peripheral 可以持续产生新 observation。
- GAP / GATT 的术语边界，以及 duplicate UUID instance 不能被简单 UUID map 覆盖的教训。

BLEngine 不依赖或照搬 `btleplus` 代码。当前 `btleplus` 没有适合直接复用的 backend trait/event bridge；其 `AdapterRuntime`、Tokio timeout、canonical state、device/connection registry、GATT cache、phase wrapper ownership 和 UUID-only characteristic lookup 都不适合无运行时的 L0 契约。`bleng-core` 的 opaque GATT instance ID、caller-owned session ID 和 fire-and-forget event contract 独立设计。

数据结构也不是逐字段复制：`btleplus` 的平台 `id: String` 在 `bleng-core` 中改为 backend opaque `PeripheralId`；`service_data` 使用 FFI 友好的 record list 而不是 map；`connectable` 使用 `Option<bool>` 表达平台缺失。将来若 `btleplus` 变化，不驱动 BLEngine 公共 ABI 自动变化。

#### SimpleBLE

本地审计 SimpleBLE `1.1.1` revision `ceb2f295a2cca0d38d19a5a30946e8997ffc2f61` 后，BLEngine 把它作为 Windows、Android、Apple 和 Linux 平台细节与失败模式的参考；完整证据见 [`docs/research/platform/simpleble-cross-platform-api-assessment.md`](../docs/research/platform/simpleble-cross-platform-api-assessment.md)。规范性借鉴限定为：backend-private persistent native identity/handle record 与 scan-session observation 分离；同一 backend ownership domain 内一个 native identity 只有一个 owning record；callback payload 在离开 native frame、跨线程或跨 FFI 前转成 owned DTO；accepted 前失败必须 failure-atomic rollback；cleanup 先切断 callback/correlation，再按 child-to-parent 释放 native handle；release artifact 同时做内容断言和 artifact-only consumer 验证。

BLEngine 不依赖或照搬 SimpleBLE 的统一 C++ object model、blocking `scan_for/connect/read/write/subscribe`、shared mutable `Peripheral`、address/hash/raw-pointer identity、UUID-only GATT addressing、process-global runtime/cache/config、message-only error 或 fixed payload buffer。

### 2.2 术语

核心与事件术语：

- **`bleng-core`**（Rust 路径 `bleng_core`）是 L0 契约 crate。**`BackendGate`** 是其中的同步装配与投递边界，负责校验、绑定、转发命令与取消、排空 ingress 和 dispose。
- **`Bleng`**（`bleng::Bleng`）是 L2 Rust 类型。一个实例管理一代 runtime owner，负责有界提交、actor 准入、reservation、操作完成和 shutdown。私有 `ObservationRouter` 由 actor 驱动，更新适配器快照并向本代有界观察通道分发事件。操作结果由 typed wait 领取。
- **`Central`**（`bleng_ffi::Central`）是 RN 与 Flutter 使用的 L3 UniFFI 门面。`start` 装配并初始化一个 `Bleng`，关闭后不可重启。`owner_id()` 仅在进程内标识宿主保留和退役的对象，不能用作原生管理器、外设或连接身份。
- **`BleBackend`** 是 L0 定义的平台 trait。L1 实现负责原生回调关联、GATT 串行化和 watchdog，持有平台资源和唯一 ingress 根。**Downstream Event Sink** 是 Rust `BleEventSink`，只快速交接，不在 callback 中执行应用业务。

- **Ingress Phase**：`EventIngressState` mutex内部的`Binding | Active | Closed`单向lifecycle phase；它不是event tag。`Binding`拒绝并记录过早push，`Active`允许串行delivery，`Closed`拒绝close后callback。
- **Command/Close Gate**：保护 backend ownership 的读写同步边界；command在同步backend method期间持有shared/read guard，close取得exclusive/write guard并从slot取走backend，随后立即释放guard，再排空ingress并清理局部强持有的backend。这样既防止dispatch中途释放backend，也不把BackendGate ownership锁跨越callback drain/native cleanup。
- **Event Tag**：`BleEvent` tagged union 中标识 payload variant 的判别值；结构校验检查 tag 与 payload 是否匹配，与 BackendGate 是否 closed 无关。
- **Command Dispatch / 命令投递**：public method 的短同步阶段。backend 在自己的串行执行边界内原子完成“登记 correlation、取得 cleanup ownership、提交到执行路径”时，command 线性化为 accepted。`Ok(())` 只确认该事实；它不表示 native API、OS/BLE operation 或外设业务已成功。
- **Dispatch Rejection / 投递拒绝**：accepted 线性化点之前的同步 `Err(CommandDispatchError)`；backend 此时不得创建 callback source、保留 correlation/cleanup ownership或 emit event，因此该 `CommandId` 后续严格无事件。
- **Operation Completion / 操作完成**：accepted command 后由平台 callback/async result、D-Bus reply或明确定义的 backend-local completion point提供证据。到达该点后，backend 对需要公开状态/数据结果的 operation 先尝试一次 domain event（若有），再必须且至多一次尝试发送 terminal `CommandCompleted`；这不是 sink delivery guarantee。`CommandCompleted { error: None }`的强度按command/platform逐项定义，绝不统一解释为“外设已处理”。
- **Backend Event Ingress**：backend 把最终 `BleEvent` 送回 Rust 的受控入口。backend retain Rust `BackendEventIngressHandle`；handle只持`Weak<EventIngressState>`并暴露`push(event)`。它不是 downstream sink trait object，也不需要opaque token、全局registry或free push function。
- **Caller State**：command terminal、active scan/connection/GATT/subscription、timeout/retry 和业务状态均由调用方维护。
- **Backend State**：native adapter/device/GATT object、callback token、pending correlation 和 opaque public handle 映射由每个平台 backend 私有维护；只有 backend 的 command implementation 与 platform callback handler 访问，BackendGate 不查询、不复制也不对外暴露这些状态。
- **Application Policy**：设备选择、排序、自动重连、retry、业务 session 等上层策略，不属于 BackendGate。

BLE 与测试硬件术语：

- **Host**：运行 BLE host stack 的操作系统，例如 Windows Bluetooth stack 或 Linux BlueZ。
- **Controller**：真实蓝牙芯片/USB 蓝牙棒中的 HCI controller 和 radio。
- **Adapter**：操作系统/backend 对 controller 的软件表示，例如 BlueZ `Adapter1`；文档谈物理硬件时优先使用 controller。
- **BLE Central 角色**指扫描并发起连接的一侧，区别于上述 FFI 类型 `Central` 和 Apple 原生对象 `CBCentralManager`。
- **Peripheral**：广播并提供 GATT Server 的一侧。当前 active RF 使用运行项目 standalone fixture 固件的 nRF52840 DK；Android 真机 fixture 与 Linux VM + BlueZ/BLESS 是历史/显式兼容实现，不用于当前默认门禁。
- **Managed Peripheral / 受控测试外设**：由项目管理profile、启动/停止、数据触发和telemetry的测试Peripheral；“managed”描述可控性，不限定Android、Linux或嵌入式实现。
- **Hardware Reference Peripheral / 硬件参考外设**：运行独立fixture固件的真实设备；standalone nRF52840 是当前 active Peripheral baseline，跨不同 GATT Server 实现的交叉验证另行评审。
- **Central Controller（C-Controller）**：被测 Central 使用的物理蓝牙 controller。
- **Peripheral Controller（P-Controller）**：Linux Peripheral VM独占并由BlueZ驱动的物理HCI controller。运行standalone Peripheral固件的nRF52840是完整外设fixture，不称为P-Controller；只有另行刷写并验证HCI controller固件、交由BlueZ管理时才属于该角色。
- **DUT（Device Under Test）**：当前被测的 BLEngine Central 平台实现，例如 Apple 或 Android。
- **TPE（Test Peripheral Environment，历史）**：Phase 2 BLESS VM、USB controller、BlueZ、BLESS、scenario 和 telemetry 的整体名称；不指当前 standalone nRF provider。

文档不使用“主蓝牙棒/从蓝牙棒”作为正式术语。BLE 当前角色应写 Central/Peripheral；“主/从”还可能与 Host/Controller 层级混淆。

### 2.3 Rust 生态复用策略

原则是优先复用维护良好、语义匹配的 Rust 生态，依赖数量和 crate 数量本身不是优化目标。选择依据是维护质量、目标平台支持、FFI/ABI 影响、编译成本和能否减少自研错误；只有当依赖会把不属于 BackendGate 的 runtime/state policy 强塞进 core 时才拒绝。

| 依赖/能力 | v0.1 决策 |
|---|---|
| `uuid` | 建议复用；Rust 内部解析、校验和规范化 BLE UUID；FFI wire 首版仍使用 canonical string |
| `windows` (`windows-rs`) | 仅供归档Windows backend显式复现；不进入维护平台依赖图，也不能泄漏到公共 DTO |
| `dbus` (`dbus-rs`) | Linux Phase 6 backend 使用，不进入 Windows/Android 首批依赖图 |
| `thiserror` | Rust error统一优先使用；public callable error已验证可同时派生`thiserror::Error + uniffi::Error`，event-data error可组合`thiserror::Error + uniffi::Record`，Rust-only error只需`thiserror::Error`。`thiserror`只生成`Display`/`std::error::Error`，不定义FFI wire；每次升级仍须重跑Kotlin/Swift error generation和runtime consumer，不得把typed error降级成字符串 |
| `derive_more` / `delegate` / `getset` | 可在确实减少重复样板时引入；不为一两个显然的getter/delegation增加宏。任何进入UniFFI exported type或impl的attribute macro都必须先通过binding generation验证，不得遮蔽ownership、validation、FFI或lifecycle语义 |
| 同步与并发生态 | per-BackendGate command/close gate与ingress delivery mutex优先`std`；direct handle删除process-local registry，因此不引入`arc-swap`/concurrent map；core不自建channel，但downstream adapter可直接复用`crossbeam`/`flume`/Tokio channel |
| Tokio/async runtime | 不进入 core/backend trait；具体 backend 可使用平台已有 callback context 或调用方注入执行器 |
| `bitflags` | 可用于 Rust/backend 内部 property flags；FFI public shape 首版使用生成语言更清晰的 bool record 或显式整数 mask |
| `tracing` | 建议用于 structured diagnostics、command/session correlation 和 HIL 日志；subscriber 由调用方安装 |
| `insta` | dev-dependency 候选，用于稳定 event scenario/FFI shape snapshot；若普通断言更清晰则不强制 |

FFI payload首版使用Stable UniFFI支持的primitive、`String`、`Vec<u8>`、`Option`、record和data-carrying enum。callable `Result<T, E>`只作为抛错通道；event内成功/失败互斥值固定使用语义等价的显式data enum，不尝试导出nested Rust `Result`，也不退回互相约束的tag加多个`Option`。backend或downstream内部可以使用`bytes`、channel、actor等成熟生态并在边界转换。原则不是“能手写就不依赖”，而是“不让依赖改变已确定的薄层职责”。

### 2.4 官方平台 API 证据库

公共 command/event contract 不只依赖经验判断。项目把与 BLE Central 语义直接相关的官方资料固定在 `docs/platform-api-reference/`，并通过以下唯一入口更新：

```text
pixi run just docs-update
```

当前来源与缓存策略：

- Windows（历史归档证据）：Microsoft `winrt-api` 固定 commit，包含 Bluetooth adapter/radio/access、advertisement watcher、device 和 GATT API；不再是维护平台 gate。
- Android：Google 官方 Android 36 SDK Sources `source-36_r01.zip`，Java Framework source/Javadocs 是平台接缝的行为依据。
- Apple：Apple CoreBluetooth 官方 Markdown live snapshot。
- Linux：BlueZ 官方 D-Bus RST 固定 commit。
- Pooch 缓存 Android/Windows/BlueZ 的不可变 artifact 并校验已知 hash；Windows snapshot 仅服务历史归档复现，Hishel 对 Apple live docs 使用 RFC HTTP cache、ETag/Last-Modified 条件重验证。
- `sources.lock.json` 记录 revision、URL、SHA-256、抓取时间和 upstream terms；更新过程使用临时目录并在全部成功后原子安装。

[`docs/research/platform/cross-platform-command-event-contract.md`](../docs/research/platform/cross-platform-command-event-contract.md)的跨平台operation matrix以这些snapshot为事实证据，Plan 7.1只保留审定后的规范性成功语义。实现发现API语义变化时，先更新snapshot/lock与research matrix，再显式评审是否需要修改Plan公共契约；生成文件不手工编辑。

---

## 3. 设计原则

1. **命令与事件分离**：命令方法立即返回，BLE 结果只能通过事件表达。
2. **BackendGate 不做状态真源**：调用方维护 command/session/业务状态，backend 维护 native handle；BackendGate 只转发 command，并对 backend 已构造的统一 `BleEvent` 做最小结构校验和直接交付。
3. **ID 所有权显式**：command/scan/connection/GATT session/subscription ID 由调用方提供；discovery handle 由 backend 生成且保持 opaque。
4. **扫描快照不等于设备身份**：同一设备可持续产生新的 observation。
5. **不伪造平台一致性**：用 capability、optional 字段和平台错误表达差异。
6. **允许 backend 同步 callback**：调用 backend 时不持有领域/protocol 状态锁；仅可持有 ingress 不会获取的 command/close lifecycle guard，因此 backend 可在 trait method 返回前调用 ingress sink。这不表示 downstream `on_event` 可以同步重入 BackendGate。
7. **事件可关联**：命令结果原样回显调用方提供的 `CommandId`；平台主动变化可没有 command ID。
8. **显式 session 隔离**：domain/state/data event 回显其适用的 caller-owned scan/connection/GATT/subscription ID；`CommandCompleted`只回显全 lifecycle 唯一的`CommandId`，调用方从调用前登记的command record解析target。调用方据此忽略旧session，不依赖BackendGate隐式generation。
9. **显式关闭**：不依赖 Rust Drop、JVM GC 或 Swift ARC 的精确时机。
10. **平台独立，但不 Windows-shaped**：核心模型不得包含 WinRT 专属类型和假设。
11. **先 contract，再平台**：事件序列和异常组合先由纯 Rust FakeBackend/conformance harness 固定；状态机是契约参考，不是 BackendGate 内部实现。
12. **调用方拥有运行时和事件队列**：`bleng-core` 不创建 mailbox、executor、线程池或事件循环；下游 sink 决定事件进入哪个线程、channel、Looper 或 DispatchQueue。
13. **成熟生态优先、按职责拆 crate**：优先复用经过验证的 Rust crate，不以最少依赖为目标；共享 contract/bridge、可复用 testkit 和各平台 backend 按依赖与发布边界拆分，但不把某个 async runtime 固化为公共 API。
14. **Ingress state 最小化**：`EventIngressState`只保留ingress phase、bind-push违约标记、downstream ownership和统一用于delivery/close-drain的mutex；BackendGate另有command/close gate。两者都不保留command/device/connection/GATT registry。

---

## 4. 总体架构

依赖方向见 §2。下图表示运行时调用和交付，不表示 L0 依赖 L2。移动端和桌面复用平台实现，不共享不同 owner 的连接、租约或队列。

```mermaid
flowchart TD
    RN[RN ubrn JSI] --> FFI[bleng-ffi Central]
    Flutter[Flutter Dart FFI] --> FFI
    FFI --> Engine[Bleng]
    Tauri[Tauri plugin] --> Engine
    Client[Desktop client] --> Wire[bleng-wire protocol]
    Wire --> Server[bleng-server]
    Server --> Engine
    Engine --> Gate[BackendGate]
    Gate --> Backend[Selected Rust BleBackend]
    Backend --> OS[Platform BLE]
    OS -->|callback| Backend
    Backend -->|BleEvent| Handle[Weak ingress handle]
    Handle --> Sink[Rust event sink]
    Sink -->|bounded handoff| Engine
    Engine --> Router[Private ObservationRouter]
    Router --> Lanes[Owner-scoped observation lanes]
```

`begin_*` 成功只表示进入有界提交队列。actor 准入并登记 reservation 后才能投递 backend；投递被接纳仍不等于 native 已完成。typed wait 结算操作，pull cursor 观察相应能力，两者互不替代。

### 4.1 命令下行

1. 调用方先登记自己的 `CommandId`/session IDs，再把完整 FFI-safe request 交给 `BackendGate`。
2. `BackendGate` 只检查本地 lifecycle/wire 前置条件，并把 request 原样转发给 `BleBackend`；它不分配 ID、不查询 BLE protocol state。
3. backend 负责平台调用、回调和资源同步。Android 经 Java/JNI 接缝调用系统 API，Apple 通过 CoreBluetooth delegate 接收回调，原生对象留在所属 backend。
4. method 立即返回 `Result<(), CommandDispatchError>`：
   - `Ok(())`：backend 已接受 command 并负责后续事件结果，不表示 OS/BLE operation 成功；
   - `Err(...)`：command 未进入事件生命周期，该 `CommandId` 后续必须零事件。
5. accepted command 的成功、失败、实际取消或平台 timeout 只通过 `BleEvent` 表达。

`BleBackend: Send + Sync` 允许 BackendGate ownership 跨线程移动并允许多个 caller thread 通过 `&self` 发令；它不允许任意线程直接操作 thread-affine native object，也不要求 BackendGate 创建 worker 或串行执行器。

### 4.2 事件上行

装配时：

1. Rust 调用方准备快速交接的 `Arc<dyn BleEventSink>`。
2. 平台工厂创建 inert backend，不启动 BLE、不生成回调。
3. `BackendGate::new` 读取并校验一次 capabilities，创建 ingress state 与只持弱引用的 handle。
4. constructor调用一次`backend.bind_event_ingress(handle)`。backend必须保持inert且bind期间不得调用`handle.push`；`Err`必须表示未retain handle，`Ok`必须表示已retain唯一handle。
5. bind成功后constructor直接返回完整BackendGate；没有registration、process-global write或第二个可失败的routing步骤。
6. bind失败时constructor先关闭并排空state，再best-effort `dispose` backend，释放local handle/backend ownership并返回`BackendError`。application拿不到半初始化BackendGate。
7. close先把state切到`Closed`并排空，再dispose并释放backend；dispose中或之后的迟到callback要么看到closed phase，要么在BackendGate/state释放后因`Weak` upgrade失败而返回`Closed`。

平台 callback 到达时：

1. backend 用自己的 native handle/correlation state 构造最终统一 `BleEvent`。event 由关联字段和 public FFI-safe payload 组成：既可携带 caller-owned IDs/backend opaque handles，也可携带 advertisement 数据、adapter/connection 状态、GATT hierarchy、characteristic/notification bytes、RSSI 和统一错误等公共 DTO。禁止跨边界的是 WinRT/`BluetoothGatt`/`CBPeripheral`/D-Bus proxy 等 native object，以及只对 backend 有意义的 private key/token。诊断和 ingress delivery failure 使用 out-of-band structured tracing，不占用 public `BleEvent` variant。
2. backend调用retained `BackendEventIngressHandle::push(event)`。
3. handle upgrade其`Weak<EventIngressState>`；upgrade失败返回`Closed`，成功后通过state的ingress mutex原子检查phase并串行化同一BackendGate的delivery attempt，再校验唯一variant/body、ID/wire value和size guard。它不做ID映射、stale/duplicate判断或状态归约。
4. state在当前callback线程同步调用`BleEventSink::on_event(event)`。
5. downstream sink只按调用方策略把事件接纳到Rust channel、Kotlin Handler/Executor、Swift DispatchQueue/actor或其他runtime，然后尽快返回typed `Result`。

`Delivered`只表示`on_event`返回`Ok(())`，不表示downstream业务已处理。`InvalidEvent`/`DownstreamFailed`消费当前attempt：backend记录诊断但不得解析message、重试同一event或把它当BLE failure；它仍提交terminal/correlation cleanup并继续后续event，只有`Closed`才停止push。`BleEventSink` contract要求实现不得panic/throw未声明异常，所有预期失败走typed `Result`。语言边界的异常另按 §9.4、§12.5 验证。

### 4.3 并发、同步 callback 与 close

完整竞态清单见[`docs/research/cross-cutting/concurrency-case-matrix.md`](../docs/research/cross-cutting/concurrency-case-matrix.md)。每实例的三个同步职责必须分开，不能再以“两个锁”或backend slot为空代表完整关闭。Direct ingress handle只做一次`Weak` upgrade；运行期event routing没有process-local registry或全局锁，短生命周期assembly registry是12.1所述的独立装配例外。

| 机制 | 保护什么 | 不保护什么 |
|---|---|---|
| command/close gate：backend `RwLock` | backend ownership；command在dispatch期间持read guard；唯一closer用write guard等待已进入command并取走slot后立即释放 | 不保存command table，不参与ingress；不跨drain/native cleanup |
| lifecycle `Mutex + Condvar` | `Open -> Closing -> Closed(result)`；领取唯一cleanup ownership、并发dispose共同等待、缓存最终结果 | 不参与command dispatch、event delivery或BLE state；等待时释放mutex，不跨drain/cleanup |
| `EventIngressState.inner` mutex | `Binding | Active | Closed`、bind-push违约标记、sink ownership、串行`validation -> on_event`与close drain | 不等待downstream业务处理，不保护BLE protocol state，不拥有queue |

Ingress初始为`Binding`；bind期间任何`push`返回`Closed`并记录违约，只有bind成功且没有过早push才能activate。BackendGate lifecycle的`Closing`表示已有closer领取清理职责，不是command拒绝的线性化点：closer先释放lifecycle mutex，再取得command write guard、等待已进入的command并取走backend。slot变为`None`之后，通过wire validation的新command返回`Closed`；slot为空只证明停止dispatch，不证明drain/cleanup已完成。

唯一closer释放command guard后执行ingress close/drain、释放sink、backend dispose与backend ownership drop，最后发布`Closed(result)`并`notify_all`。其他dispose调用在`Closing`上经Condvar循环等待完整清理，之后都返回同一缓存结果，包括cleanup error；不得因看到`None`提前返回成功。

由此得到以下约束：

- backend可以在command返回前同步`push`；ingress不获取command/close gate，因此这条路径不会自锁。
- event可能早于dispatch `Ok(())`到达；caller必须先登记IDs，backend一旦发出该command的event就不得再返回`Err`。
- `on_event`在ingress delivery临界区内执行，只能快速交接，禁止同步重入同一BackendGate的command/dispose；后续工作由downstream自己的执行位置发出。
- 关闭调用链中的sink/backend `Drop/deinit`、backend `dispose`及其同步回调，不得直接或间接同步等待所属同一BackendGate的`dispose`完成。锁外析构只避免持锁重入，不消除关闭完成的自等待；backend自身的幂等cleanup不等于递归关闭所属BackendGate。独立并发disposer仍等待同一最终结果，不为递归关闭提前发布`Closed`或返回成功。
- 每个dispose调用返回时，已进入的sink调用和唯一backend cleanup都已结束，没有活跃或可新开始的downstream callback。晚到callback因closed phase或weak upgrade failure返回`Closed`；downstream自己的已接纳queue不由core排空。
- BackendGate没有protocol state lock、线程、mailbox、pump或executor。Condvar只是同步lifecycle等待，不是运行时；callback在哪个线程进入，sink就在哪个线程同步执行。

详细 ownership graph、linearization point、竞态矩阵、备选方案与 Phase 0 验证方法见 [`docs/research/integrations/ffi-lifecycle-concurrency.md`](../docs/research/integrations/ffi-lifecycle-concurrency.md)。该调研记录证据与推荐，不替代本 Plan 的已审决策。

---

## 5. 组件职责

### 5.1 `BackendGate`

[gate.rs](../crates/bleng-core/src/gate.rs) 分开处理三件事：backend slot 控制新命令，ingress phase 控制新回调，lifecycle 记录唯一清理结果。

**拥有：**

- 一个 `Arc<dyn BleBackend>`；
- constructor从backend读取并校验后缓存的一份`BackendCapabilities`静态metadata；
- 强引用`Arc<EventIngressState>`；state以单个mutex原子保护ingress phase、bind-push违约标记和`Option<Arc<dyn BleEventSink>>`；
- command/close gate和backend ownership，以及固定大小的lifecycle状态/Condvar与最终cleanup结果。

**负责：**

- 在`BackendGate::new`内从inert backend读取并校验静态capabilities，再创建`EventIngressState`和只持其`Weak`的`BackendEventIngressHandle`，一次性绑定backend，只在bind成功后向application返回完整BackendGate；
- 同步接收 command，只执行context-free wire/shape/hard-limit校验和command/close gate检查，再原样转发caller-owned IDs与backend dispatch `Result`；
- 按 4.2 将 ingress event 交给 downstream sink；
- 执行幂等 close，并切断后续 event delivery。

**不负责：**分配 ID、维护 command/device/connection/GATT 状态、timeout/retry、事件队列、线程、executor 或业务策略。

### 5.2 `BleBackend`

**输入：**`BackendGate`转发的FFI-safe command，以及装配阶段交付的`Arc<BackendEventIngressHandle>`。

**负责：**

- 按平台线程模型投递 command，并准确返回即时 accepted/rejected；
- 管理 native BLE object、callback token、串行 GATT operation 和最小 callback correlation；
- 把平台callback转为最终`BleEvent`，回显caller-owned IDs，再通过retained `BackendEventIngressHandle::push(event)`上送；
- 按 lifecycle/session 回收平台资源并通过共享 conformance contract；
- `dispose()`在返回前（包括cleanup error路径）必须先永久标记backend closed、detach/invalidate native callbacks与correlation，再原子取走backend保存的root `BackendEventIngressHandle`，显式释放Kotlin generated wrapper或Swift strong reference，然后继续其余best-effort cleanup；不得恢复ingress或callback delivery。已排队/在途closure可以暂时保留自己的handle并安全收到`Closed`。

**不得：**直接调用 downstream `BleEventSink`、让 native object 跨公共边界、把平台状态复制成 BackendGate canonical registry，或依赖 BackendGate 修正 backend 发出的跨事件语义。

Rust实现的backend或sink不得panic；BackendGate不对backend trait call使用项目级`catch_unwind`，也不把Rust panic降级成`BackendError`/`CommandDispatchError` fallback。平台异常不得穿越语言边界或映射成成功；Rust panic若到达exported UniFFI scaffolding只能按framework的ABI containment处理，仍是阻塞gate的实现bug，不具有可恢复语义。`BackendEventIngressHandle::push`对Rust sink implementation的panic保留最窄containment，不得伪装成 `Delivered`。

accepted transaction不整体上提到BackendGate：correlation登记、cleanup ownership、native handle lookup和平台执行位置提交必须在同一个backend串行边界内完成，否则core与backend会各保存一份pending状态，却仍无法原子覆盖native queue/callback注册。accepted线性化点前任一步失败时，backend必须撤销已经建立的callback source、correlation、queue entry和cleanup owner，再返回`Err`；不得留下稍后emit的路径。accepted后任何native失败都只走event。BackendGate只统一无状态validation、close gate和trait转发；所有command通过同一个crate-private `with_backend`持有command-gate read guard直到trait call返回，避免重复poison/closed映射并保证dispose的write guard不能在dispatch中途移除backend。accepted/rejected、terminal attempt和cleanup不变量由公共contract与共享conformance tests固定。Rust backend可以复用crate-private dispatch helper，Kotlin/Swift backend也可以各自封装同构helper，但helper不得成为第二套public状态机或改变线性化点。

backend-private 状态及释放边界：

| 状态 | 规模与释放 |
|---|---|
| native adapter/manager/dispatcher | 每 backend O(1)，`dispose/close` 释放 |
| `PeripheralId -> native object/reopen token` | O(本 lifecycle 发现的不同 peripheral)；优先只保留轻量 reopen key，native 重对象在平台允许时尽早释放 |
| `ConnectionId -> native connection` | O(active/closing connection)，disconnect 或 `dispose/close` 释放 |
| GATT opaque ID -> native service/characteristic/descriptor | O(active GATT session attributes)，rediscover/disconnect 时整 session 释放 |
| pending platform callback correlation | O(in-flight command)，只保存回显 caller IDs 所需的最小 operation metadata |
| callback registration token / Android GATT operation queue | O(active callback/in-flight operation)，平台完成、取消、断连或 `dispose/close` 时释放 |

这些状态是 backend-private routing/correlation state，不是供 BackendGate 查询的 repository，也不是 BackendGate domain state。下行时，BackendGate 只把携带 public IDs 的 command 原样转发，backend 自己用 ID 查找 native object/reopen token 并调用平台 API；上行时，backend callback handler 自己把 native object/pending operation 反查为 public IDs 和 caller `CommandId`，构造完整 `BleEvent` 后 push。BackendGate 不读取这些 map、不请求 snapshot，也不通过 facade 暴露查询接口；唯一例外是装配时固定的 `BackendCapabilities` metadata，它不包含动态 adapter/device/connection/GATT 状态。

Android callback 不直接携带 caller `CommandId`，WinRT/CoreBluetooth/BlueZ native object 也不能跨 FFI，因此上述映射只能由 backend 保存并按 session 回收。`PeripheralId` map 是唯一可能随长期扫描增长的部分；它用于后续 command 以 `PeripheralId` 路由到 native object/reopen token，不是供 BackendGate 枚举设备。v0.1 soak 记录 entry 数和内存，优先使用轻量 reopen token，只有真实数据证明必要时才另行设计 eviction。

同一 backend/adapter ownership domain 内，同一平台 native identity 只能对应一个 owning record；scan callback 产生的是独立 immutable observation snapshot，不创建会竞争 native callback registration 的第二个 owner。native object 必须重建时，backend-private generation/correlation随之失效或前进，旧 callback只能匹配旧record并被安全消费/丢弃，不能完成新command。该不变量不允许升级成process-global canonical device cache。

所有disconnect、GATT session replacement、subscription cleanup和backend dispose路径都先停止/解除本owner的callback delivery并使pending correlation失效，再best-effort停止notification/native operation，释放child GATT handle，最后释放parent connection/device/manager。可能同步触发、等待或重入callback的native `Cancel`/event-token removal/`Close`不得在backend event-delivery serialization锁内执行：backend先在锁内detach ownership并设置最小cleanup gate，释放锁后执行native teardown，再仅为按序event attempt重新进入delivery边界。任一步native teardown失败只形成typed cleanup result或structured diagnostic，不恢复callback delivery，也不跳过后续可安全释放的ownership。

### 5.3 `EventIngressState` 与 direct ingress handle

ownership 链：

```text
Rust caller provides Arc<dyn BleEventSink>
-> BackendGate owns Arc<EventIngressState>
-> EventIngressState owns downstream sink
-> BackendGate owns Arc<dyn BleBackend>
-> backend retains Arc<BackendEventIngressHandle>
-> BackendEventIngressHandle owns only Weak<EventIngressState>
```

`Mutex<EventIngressInner>`有四个明确用途：在bind完成前阻止sink delivery并记录过早push、串行化同一BackendGate的`on_event`、让close等待in-flight delivery返回、让close通过`take()`确定性释放downstream。它不是额外trait abstraction。`BleEvent` 是 Rust enum，variant/body 合法性由类型系统保证；ingress只在完整DTO落地后校验契约明确规定、类型系统无法表达的wire invariant，不设置任意diagnostic字符串长度上限。`downstream.on_event(event)` 直接调用 Rust sink。预期失败走 typed `Result`；panic 只在 sink 调用点隔离，返回 `DownstreamFailed`，不得污染 ingress mutex 或伪装成 `Delivered`。

- `Delivered`：同步 `downstream.on_event` 返回 `Ok(())`；表示 sink 已按自己的策略接纳，不表示 downstream 业务已处理事件。
- `Closed`：weak upgrade失败、state仍处于`Binding`、phase已变为`Closed`或downstream已被close取走；bind期间push会额外记录违约并阻止constructor activation，迟到handle安全no-op。
- `InvalidEvent { message }`：完整DTO中契约明确规定、但类型系统无法表达的wire invariant非法时使用，属于backend contract violation；当前attempt被消费，message不能用于stale/duplicate判断。不得用无平台依据的任意字符串或collection长度上限制造invalid event。
- `DownstreamFailed { message }`：downstream返回`Err(EventSinkError)`、ingress mutex poison/failure，或 sink 调用点捕获 panic；当前attempt被消费且不重试，backend照常清理correlation并继续后续event。message保留给调用方诊断，不是稳定机器协议，也不应原样写入默认日志。panic仍是downstream contract violation，不是普通sink rejection；out-of-band trace以固定分类区分两者。`close`必须恢复poisoned ingress mutex、等待已接纳的delivery返回、切换`Closed`、`take()`并释放sink，然后继续其余cleanup。
- `BackendEventIngressHandle`是同进程可信backend使用的capability object，不是native object ID、认证credential或不受信任plugin sandbox。它只暴露`push`，不暴露state或downstream。
- `EventIngressState`不实现自定义`Drop`：in-flight `push`持有upgrade所得临时强`Arc`，所以state只能在这些调用返回后析构；strong count归零后所有晚到handle都无法upgrade，字段析构也会自动释放sink。逻辑关闭与`ingress close -> backend dispose`顺序仍由`BackendGate::dispose`显式执行，并由`BackendGate::Drop`调用同一路径兜底，不能推迟到state析构。
- handle只持`Weak<EventIngressState>`；backend或迟到native callback持有handle不会延长BackendGate/downstream生命周期，也不会形成强引用环。BackendGate存在但closed时返回`Closed`；BackendGate/state已释放时`Weak` upgrade失败并返回`Closed`。
- bind成功必须由backend retain唯一handle并保持inert，随后Rust constructor调用`activate()`；bind期间任何push返回`Closed`且使activation失败。bind `Err`按contract不得retain，但rollback仍必须处理恶意/错误backend先retain再返回`Err`的路径。repeated bind、bind rollback、backend release、handle create/drop counters、跨线程push、close drain和late callback由shared runtime tests固定。
- direct handle没有process-global mutable state、token allocator、registry registration failure或unregister race；pure Rust tests可直接构造state/handle，不需要替换global。
- `BackendEventIngressHandle::push`不调用reducer，不判断stale/duplicate，也不拥有queue。

### 5.4 Thin bridge state

BackendGate 仅保留：

- `Arc<dyn BleBackend>` ownership。
- constructor校验后缓存的`BackendCapabilities`静态metadata。
- `Arc<EventIngressState>` ownership；state内部以单个mutex持有phase、bind-push违约标记和可在close时取走的downstream sink。
- command/close synchronization gate，防止本地`close()`与正在下发的同步backend method发生资源释放竞争；它不序列化所有BLE command，也不保存command数据。
- lifecycle `Mutex + Condvar` 保护 `Open -> Closing -> Closed`。并发 dispose 等待唯一一次清理，关闭后缓存清理错误与资源计数，清理过程不持有该 mutex。

backend retain的`BackendEventIngressHandle`只持有`Weak<EventIngressState>`；因此backend或晚到callback不会延长BackendGate/downstream生命周期。state的ingress mutex同时负责binding activation、串行delivery与close drain，不再增加closed atomic、bridge trait、另一把delivery lock或process-global registry。

BackendGate 明确不保留：

- command pending/terminal table。
- device/peripheral registry。
- connection registry。
- GATT database/cache/revision registry。
- notification subscription registry。
- canonical snapshot 或 state revision。
- timeout/deadline/clock。
- event sequence、duplicate set、stale/orphan filter 或 event history。

因此 BackendGate 自身状态是固定 O(1)，不会随扫描设备数、连接数、GATT attribute 数或 command 数增长。跨事件正确性通过 caller-owned typed IDs、backend-private native handle map、下游状态机和共享 conformance tests 保证。

### 5.5 Downstream event sink

```rust
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[error("downstream rejected the event: {detail}")]
pub enum EventSinkError {
    Rejected { detail: String },
}

pub trait BleEventSink: Send + Sync {
    fn on_event(&self, event: BleEvent) -> Result<(), EventSinkError>;
}
```

- BackendGate 不保存 public event queue，不提供 pump/stream，也不决定 backpressure policy。
- `on_event`可从平台callback thread进入Rust后被同步调用；`EventIngressState.inner` mutex保证同一BackendGate的event callback串行；下游可在自己的queue中编号。
- sink 实现必须快速 dispatch 并返回，不执行长业务逻辑，不同步重入 BackendGate，并且不得 panic；所有可预期失败必须返回 `Err(EventSinkError)`。
- `Ok(())`表示sink已按自身queue/drop/coalesce策略接纳该delivery attempt；`Err(EventSinkError)`表示未接纳。BackendGate返回`DownstreamFailed { message }`；当前attempt不重试，backend继续后续event并照常清理terminal/correlation，只有`Closed`停止push。
- `EventSinkError.detail`和ingress status message都只是简短UTF-8 diagnostic，不是稳定错误码，不得包含secret，也不得由backend解析成控制流；结构化分类由`EventIngressStatus` variant提供。
#### 5.5.1 Tauri 薄适配器装配（归档设计与历史证据）

旧 low-level 插件和 showcase 仅供历史复现，不恢复旧 command/event 隧道。现行插件见 §5.7。

### 5.6 Consumer 拓扑与可选 convenience adapter

所有 consumer 拓扑遵守以下规则：

1. 同一 owner 上的 capability view 共享引擎，不为框架另建 command/event、waiter 或重试策略。
2. RN、Flutter 复用同一 `bleng-ffi`，Tauri 与桌面直接走 Rust；每条路径分别验证装配、异常、晚到回调和关闭。
3. 可选便捷层只组合现有能力，额外 queue、executor、背压和 UI 生命周期由调用方负责，不能进入 L0。

4. `bleng`的async operation必须由`command_id`与terminal/domain event建立一次性完成关系，并自行处理timeout、取消、晚到/重复event和passive disconnect；不得把`BackendGate`同步返回的dispatch accepted误当作BLE operation成功。
5. 每种正式支持的package都必须有独立、只消费staged/release artifact的clean consumer；示例应用或in-repository源码直连不能替代package验证。

#### 5.6.1 React Native 到 Rust 的桥接选择

优先移动端 consumer 为 `integrations/react-native-bleng`。RN New Architecture 经 [ubrn](../docs/research/react-native/ubrn-bridge.md) 生成的 TS/C++ JSI 绑定调用 `Central.nativeApple` / `Central.nativeAndroid`。RN 0.89+ 走 `Package.swift` 与 `swiftpmConfig` 自动链接。

历史 [D7 设计](../docs/research/react-native/pending-operation-layer.md)的便捷层现由 [`BlengOperation<T>` 与 `run`](../integrations/react-native-bleng/src/operation.ts) 提供。同步 begin 拒绝直接抛错，`run` 等待 `wait(timeoutMs)`，可将 abort 转成一次取消请求，仍按操作结果结算。显式 `cancel()` 返回回执，丢弃 Promise 不会取消操作。扫描启动与通知启用保留专用控制和事件读取语义。

- iOS 的 `NativeBlengBridge.mm` 与 Android 的 `NativeBlengBridgeModule` 安装 JSI 绑定，并在 RN 引擎生命周期内保留和退役 owner。Android 先以应用 Context 初始化 `BlengSeam`。

- 私有 npm 包随附生成的绑定。`tests/consumers/react-native-bleng` 拥有 App、native contract tests 与设备场景。JS 使用 capability、typed result 和有界 pull，raw BLE 与 recovery handle 由 Rust 持有。

- **adapter只做宿主边界工作。** 负责module注册、类型/错误转换、Promise completion和事件投递、宿主生命周期退役；复用production backend与assembly机制，不用RN逐操作协议替代`BleBackend`或direct ingress。业务timeout、retry、waiter和状态投影由选用的`bleng`或low-level caller负责；adapter只拥有必要的、有界的transport状态，不复制BLE engine。
- **两层语义不能混淆。** RN 不暴露 `BackendGate`。L0 dispatch 成功只表示 backend 已接管命令，RN 通过 `Central` 的能力视图等待相应操作的 domain/terminal 结果。Promise本身不代表原生取消，Bleng超时/取消也不自动等于空口操作撤销。所有`u64` IDs须采用无损投影，不能经JavaScript `Number`舍入；二进制和错误字段映射在锁定的 ubrn 绑定上验证，不预先假定所有Rust类型可直接映射。
- **事件和关闭以正确性优先。** 不从 Rust sink 同步执行 JS；由integration拥有的有界交接路径转投RN运行线程，明确顺序、溢出和运行时销毁策略。仅在消费者需要时建立JS事件投影，不为未使用的API层建立额外queue/serialization；但移除JS listener不能丢弃Bleng完成pending operation所需的内部事件。关闭须先停止新投递并退役listener/Promise路由，再按owner规则完成`Bleng` shutdown 和 `BackendGate` 清理；阻塞的`BackendGate::dispose()`必须隔离执行并等待其完成，不依赖JS GC、Swift ARC或Kotlin finalizer代替显式关闭。RN reload/invalidation与晚到callback必须独立验证。
正式 RN integration 按平台独立准入：iOS 与 Android 首批要求 native package、最终 app single-image/symbol、generated binding、artifact-only consumer、类型/错误/ID/bytes 往返、两种操作语义、初始化 rollback、close/reload、晚到 callback、队列溢出、无未决 Promise 泄漏及 RF 证据；Windows 已归档，不加入当前 RN mobile gate；如未来经独立 feasibility/产品评审重新纳入，必须重新建立适用的 build/package/runtime/lifecycle gate。macOS RN feasibility 是已归档历史，不是当前或未来默认 gate；Linux 只有在 Phase 6 纳入 RN 后才建立对应 gate。任何平台的非 RN backend、SwiftPM probe 或其他 host 证据都不能替代该平台的 RN gate。未使用`bleng`时无 actor/mailbox/timer/task 和额外事件投影是可测的运行时目标，不等同于零安装包体积或零 native library 加载成本；版本、裁剪和具体资源计数门槛在实施时记录。

#### 5.6.2 Bleng 多设备与 actor 实施边界

一个 `Bleng` 管理一个 backend lifecycle 和多个不同 peripheral。同一 peripheral 不重复并发连接，不同连接独立推进；一个 backend 只有一个物理扫描。连接、发现会话、订阅和命令以各自身份关联，不让旧事件覆盖新状态。同连接允许有界 admission，native 串行，discovery、disconnect 与订阅变更仍有屏障（§16.1）。

引擎在库内管理 Tokio 执行与 shutdown，不要求应用提供 `main`。actor 独占状态，不持锁跨 await 或等待自己的回调；先登记再 dispatch，协调回调与 dispatch 返回的先后。操作结果单次领取，观察通道独立有界，owner 关闭或故障须结算未完成等待、撤销路由并核对资源。见 [并发矩阵](../docs/research/cross-cutting/concurrency-case-matrix.md) 与 [waiter 设计](../docs/research/bleng/bleng-waiter-design-2026-10-06.md)。

#### 5.6.3 iOS RN pending-ATT read/reload diagnostic HIL 毕业边界（历史）

[旧私有诊断](../docs/testing/reports/2026-09/2026-09-27-react-native-ios-dk-pending-att-maintained.md)只证明当时的 held read、旧代 dispose、合成 late submit 被拒、新代重新连接读取与账本隔离。不能证明真实 CoreBluetooth late callback、JS 队列排空、USB 恢复或闪存读回；不恢复旧阻塞固件、私有宿主或默认 HIL。

### 5.7 Desktop host topology（macOS 桌面与 Tauri 框架适配）

[`apps/bleng-cli`](../apps/bleng-cli/README.zh-CN.md) 是长期维护的桌面应用。Cargo 包 `bleng-desktop-cli` 只构建一个 `bleng-desktop` 二进制，提供单次命令、`serve`、`mcp` 和 macOS `agent`。`frontends/dashboard` 是该应用与 Tauri 工作台共享的 React + TypeScript 前端，不能直接控制 BLE。

- `crates/bleng-wire` 定义 `ClientRequest`、`ServerFrame`、版本和无损数据；`crates/bleng-server` 负责服务端承载、租约、分发、取消和清理，不携带 UI 或独立二进制。
- `crates/bleng-client` 的 `Channel` 负责 Socket 或私有传输与 `hello` 握手，`Session` 统一处理单次与持久会话的命令、通知队列和 GATT 失效。[Rust 客户端示例](../examples/rust-client/README.zh-CN.md)只查询已有守护进程。
- `crates/bleng-mcp` 是基于 `rmcp` 的公开 `ble_*` 工具适配器，管理租约内的能力引用、操作票据和启动授权。接入见 [DeepSeek Harness 与 Zed 快速入门](../examples/mcp/README.zh-CN.md)。

Tauri v2 用 `init(BackendChoice)` 在 Rust 内装配 `Bleng`，不经 daemon、wire、UniFFI 或 Node/napi。macOS/iOS 共用 Apple backend；Android 由插件的 `android/` 子工程注册平台入口并在打开前交付 Context。插件提供 typed command、pull/batch、显式 detach 和权限声明。扫描以 `reason: "failed"` 结束时，[终态事件](../integrations/tauri-plugin-bleng/src/views.rs)携带结构化 `failure`，原 `error` 字符串保留为 `failure.message` 的诊断别名。资源按窗口/session 隔离，`shutdown` 需额外管理权限。关闭实例不可复用。Tauri Rust 宿主可在 `shutdown` 完成后调用 `reopen`，通过同一 `ResourceScope` 创建新 owner。该 scope 只延续扫描、连接、GATT 会话和订阅的 ID 序列，外设句柄仍限原 backend。`examples/tauri-quickstart` 只带自己的最小 UI；`tests/consumers/tauri-bleng` 是自动化工作台。平台分别取证。

**共享界面与 Agent 边界：** `frontends/workbench-ui` 以 React Strict DOM 共享 RN、浏览器和 Tauri 的展示组件，纯状态投影归 `frontends/scene-contract`。运行时仍由各宿主持有。Web 使用既有同源 daemon，并不因共享组件而具备浏览器直连 BLE 的能力。`bleng-desktop mcp` 在同一 CLI 内以 Rust 提供 MCP stdio，区别于 `serve --stdio`，不另发服务端或 Python 包，不依赖 Pixi 或源码树。每个进程只用一个来源，本地后端和既有 daemon 复用 `bleng-server` 租约与 `bleng-wire`，不混用或自动回退。

**MCP 启动授权：** 默认选择 `apple`，即使构建未包含 Apple 后端也不隐式模拟。工具发现和 `ble_info` 不做后端 I/O。Apple 与 `--daemon-socket PATH` 默认只开放 `ble_info`、`ble_status`（含 `backend`）和 `ble_close`。`--allow-scan` 仅增加有界扫描与上次结果查询，不返回名称、不能连接。`--allow-service UUID` 授权按服务扫描、连接、链路查询、发现和读取。订阅和特征写分别需要 `--allow-subscribe` 和 `--allow-write`，两者均须限定服务；仅显式 `--backend fake` 的本地离线演示可免服务范围且默认允许订阅，写仍须授权。引用只在所属租约有效；连接与写入按请求去重，等待、取消回执与终态分离。

**实验室能力：** `test_*`、`fixture_list_profiles` 和 `evidence_*` 工具隔离在 `tools/bleng-dev-mcp`。标准构建及 §1.6 正式归档没有实验室参数。须先用 `pixi run cargo build --locked -p bleng-desktop-cli --features lab` 构建，再在 `mcp` 启动时显式传入 `--lab-catalog` 或 `--lab-root DIR`。只有指定可信开发仓库并用 `--evidence ALIAS=DIR` 或 `--offline-tests` 单独授权，才委托原有 RF 验证器或 Just 配方。夹具控制、清理和 RF 验收仍归受管流程，不由模型裁决。

#### 5.7.1 本地 daemon / server 模式（浏览器 / 编辑器插件客户端）

**协议与取消：** 每个操作按所属客户端和请求身份登记，取消走独立控制路径，不得因等待前一请求而阻塞，也不得误中已离开作用域或复用编号的操作。掉线、超时与显式取消分别结算；详见 [桌面请求取消](../docs/research/cross-cutting/desktop-request-cancellation.md)。WebSocket 用 `bleng-token.` 子协议传递认证信息。

**协议：**

- 单一 typed client protocol，多 carrier：stdio（编辑器）、UDS（本机客户端）、loopback HTTP+WS（浏览器，浏览器不能开 raw socket）。最安全的浏览器模式是 daemon 自己托管前端页面（进程内同源，避免任意网页连 loopback）。
- 保留两阶段语义：request 成功 = dispatch accepted，BLE 结果 = 异步事件；禁止用 HTTP 200 表示 BLE 成功。
- DTO 无损：u64 ID 用十进制字符串/大数，bytes 用 base64，typed error 保留 discriminant。
- 线协议 v13 的版本与租约握手使用 `Hello`。客户端声明协议版本，daemon 返回协议与契约版本、后端、平台、适配器快照、client ID、扫描状态及租约持有的连接和订阅。

**多客户端：**

- scan 是 backend 级 singleton；多客户端共享一个 physical scan 的只读观察，冲突 start 返回 `Busy`，不做每客户端过滤虚拟化。
- connection/subscription 以 **client lease** 归属（含稳定 client 身份），客户端不能操作他人资源。
- per-client 有界事件队列；溢出 fail closed 关闭该 session，不阻塞引擎、不静默丢 terminal。

**连接是重连友好的（lease + grace + reattach）：**

- 每个资源（connection/subscription/scan 所有权）挂在一个 **client lease** 上，lease 由稳定 client 身份标识，跨重连保持。
- 客户端断开时资源**不立即拆除**：进入可配置的 **grace 窗口**（默认几十秒）。
- 同一 client 身份在 grace 内重连：**reattach** 到既有 lease，daemon 回一个**当前状态快照**（adapter、活动 scan、归属本 client 的 connection/subscription），并从此刻继续推事件。
- grace 到期仍无重连：daemon **有界拆除**该 client 的资源（disconnect/unsubscribe）并释放 lease。
- **daemon 崩溃 = BLE 状态全丢**（进程死亡），不伪造续接；客户端须重新 scan/connect。离线期间的事件**不缓冲、不重放**（避免无界内存），重连只拿快照 + 从当下续推。

**安全：**默认只绑 loopback + per-install token + `Origin`/`Host` 校验，token 文件 0600；**不得默认把 BLE 暴露到 LAN/公网**，远程客户端是单独安全评审的产品决定。**macOS TCC 归因**：daemon 必须是能被系统正确归因的负责进程（LaunchAgent/独立 app），不能由编辑器插件作为父进程随意 spawn 而让授权归因到启动者；强制单例。

**非目标：**前端不直接访问 BLE；不复制第二套 command/event/DTO；不在 core 放 session/lease/auth/queue/runtime；不用 HTTP 成功冒充 BLE 成功；不加 Node/napi 运行时绑定；不为离线客户端重放事件。

---

## 6. 公共契约数据结构

以下是 L0 的行为约束和局部示意，不是外语 ABI 清单。完整值域、字段和签名见 [Rust 契约](../crates/bleng-core/src/contract/mod.rs)，外语可见子集受 §12 的快照与评审约束。


### 6.1 ID 与作用域

```rust
pub struct CommandId(pub u64);
pub struct ScanSessionId(pub u64);
pub struct PeripheralId(pub u64);
pub struct ConnectionId(pub u64);
pub struct GattSessionId(pub u64);
pub struct GattServiceId(pub u64);
pub struct GattCharacteristicId(pub u64);
pub struct GattDescriptorId(pub u64);
pub struct SubscriptionId(pub u64);
```

ID 所有权：

| ID | 生成方 | 作用域 |
|---|---|---|
| `CommandId` | 调用方 | 同一 BackendGate/backend lifecycle 内唯一且不得复用 |
| `ScanSessionId` | 调用方 | 一次 start -> stop/fail scan lifecycle |
| `ConnectionId` | 调用方 | 一次 connect -> disconnect lifecycle |
| `GattSessionId` | 调用方 | 一次 discover request 及其结果生命周期 |
| `SubscriptionId` | 调用方 | 一次 enable -> disable/disconnect lifecycle |
| `PeripheralId` | backend | 限当前 backend 的 opaque handle。Apple 管理器换代尝试会使旧句柄失效 |
| `GattServiceId` | backend | `ConnectionId + GattSessionId` 内有效 |
| `GattCharacteristicId` | backend | `ConnectionId + GattSessionId` 内有效 |
| `GattDescriptorId` | backend | `ConnectionId + GattSessionId` 内有效 |

规则：

- BackendGate 不分配或登记 caller-owned ID，也不检查重复；调用方 allocator 是其 runtime/application 的一部分。
- typed ID 使用完整 `u64` 值域，包含 `0`；缺失值通过 `Option<Id>` 表达，不保留数值哨兵。caller-owned `CommandId` 和各类 session ID 必须在调用 BackendGate 前分配。
- caller-owned ID 在同一 BackendGate/backend lifecycle 内不得复用于另一个 command 或 session；最简单的实现是调用方维护单调递增 allocator。
- backend 提供的每个 `BleEvent` 必须原样回显相关 caller-owned ID。
- backend-generated `PeripheralId` 及 GATT ID 在同一 backend lifecycle 内不得复用于不同 native object；GATT ID 还必须遵守表中声明的 session 作用域。
- ID 不复用使晚到 callback 与新 command/session 始终可区分；调用方通过比较显式 ID 忽略 stale event，BackendGate 不隐式判断“当前 session”。
- backend 生成的 discovery ID 是 FFI-safe opaque handle，不是 MAC、native pointer 或平台对象。
- `PeripheralId` 不承诺跨 backend restart、应用重启或重新安装稳定。
- backend 私有 map 负责 `PeripheralId/GATT ID -> native object`；WinRT device ID、Android address/object、CoreBluetooth UUID/object 和 BlueZ object path 不跨公共边界。
- typed `u64`是首版wire shape；如UniFFI目标语言生成质量要求调整，可改为record/string token，但所有权语义不变。

### 6.2 Caller-owned command envelope

每个 command request 显式携带 caller-owned correlation IDs。`BackendGate::dispatch` 校验并规范化请求，`BleBackend::dispatch(BleCommand)` 接受统一命令枚举。装配、查询静态能力、取消与 dispose 分离。详见 [commands.rs](../crates/bleng-core/src/contract/commands.rs) 和 [backend.rs](../crates/bleng-core/src/backend.rs)。

只有存在实际wire invariant或规范化需求的command DTO才在Rust core内提供crate-private validation helper，不为typed ID或纯字段转发增加空校验。`StartScanCommand::validated(self)`在进入backend前校验名称并把`BluetoothUuid.value`规范化为canonical lowercase hyphenated 128-bit；`WriteCharacteristicCommand::validated(self)`执行512-byte hard guard。校验失败直接返回现有`CommandDispatchError::InvalidRequest`，不增加只有单一消费者的中间validation error类型。非法command必须在获取backend command gate和进入 backend 前被拒绝；helper跟随对应record定义放在`contract/commands.rs`，不得在每个BackendGate delegation或平台backend中复制基础wire校验。

`NotificationModeRequest::PlatformDefault` 允许平台按 characteristic capability和自身 API选择；成功事件在 backend 能证明时返回 `actual_mode=Some(...)`，BlueZ 等不能证明时为 `None`。`RequireNotification`/`RequireIndication` 是严格要求：backend 只有能证明满足时才可成功，否则 terminal `NotSupported`，不得静默替换。disable 只通过原 `SubscriptionId` 识别已建立的 subscription，不要求 caller 重复 mode；disable成功事件固定使用`NotificationState::Disabled`，类型上不携带`actual_mode`。operation completion证据见[`cross-platform-command-event-contract.md`](../docs/research/platform/cross-platform-command-event-contract.md#49-setnotifications)，平台控制能力、actual-mode信息损失与兼容处理见[`platform-abstraction-and-compatibility.md`](../docs/research/platform/platform-abstraction-and-compatibility.md#5-notification-与-indication)。

边界规则：

- backend 必须以 inert 状态构造：没有 ingress，不启动 BLE 工作，不注册会产生 domain event 的 callback，也不接受 command。
- `capabilities`是constructor在bind前调用一次的side-effect-free assembly query，不是BLE command：无`CommandId`、不创建callback source、不emit event。它返回`Result<BackendCapabilities, BackendError>`以表达装配查询失败；成功值由BackendGate校验并缓存，public `BackendGate::capabilities()`不再调用backend。
- `bind_event_ingress`是`BackendGate::new`内部调用的一次性lifecycle assembly method，不是BLE command：第一次成功后backend retain唯一`Arc<BackendEventIngressHandle>`，但仍保持无callback source的inert状态；重复bind必须返回typed `BackendError`；bind期间不得执行BLE operation、调用`handle.push`或emit event。
- `bind_event_ingress`返回`Err`时，backend保证未retain传入handle；constructor随后关闭state、best-effort dispose backend并返回错误。application在constructor成功前拿不到BackendGate，因此不存在公开的unbound command状态。
- direct handle只持`Weak<EventIngressState>`并通过受控的 `push`进入bridge；不编码raw pointer，不暴露downstream，也不使用token、registry或free function。
- BLE command method 返回 `Result<(), CommandDispatchError>`。backend 在自己的串行执行边界内原子完成 correlation登记、cleanup ownership取得和执行路径提交时，command线性化为 accepted并必须返回 `Ok(())`；这里的“原子”是协议上的单一线性化点，各平台可以用direct call、serial queue、dispatcher或D-Bus request等不同机制实现。此前可返回 `Err`，但不得创建 callback source、保留该 command状态或 emit event。
- accepted 后调用 native API得到的 `false`、Android non-success status、HRESULT/exception或D-Bus error，无论发生得多快，都必须成为 terminal failure；不能反悔返回 `Err`。若 backend 在 trait method 返回前同步 emit 任一事件，method必须返回 `Ok(())`。
- `initialize` 是每 backend lifecycle 唯一一次的 command。bind 后、initialize terminal success前，backend只接受`initialize`和`dispose`；public `BackendGate::capabilities()`只读取constructor缓存，不再次进入backend。其他 command同步返回 `InvalidState`。`Unknown`/`PoweredOff`/`Unavailable` adapter state或任一`NotDetermined`/`Denied`/`Restricted` authorization不等于 initialize失败；只要初始监听和snapshot建立成功，initialize即可成功。accepted initialize若因setup contract失败而terminal failed，该backend不可重试，caller应dispose并重建；并发或重复 initialize同步返回 `InvalidState`。
- `dispose` 不是 BLE command：没有 `CommandId`、没有 `CommandCompleted`，只执行本 backend 的本地 best-effort quiesce/resource release并返回同步 lifecycle result。即使返回 `Err`，对象也进入closed状态，不能继续发令；dispose线性化后撤销尚未到达completion point的terminal发送义务。

### 6.3 `BackendGate` 装配接口

这里依赖明确的backend contract：`capabilities`在bind前无副作用且只调用一次；读取/校验失败时constructor best-effort dispose inert backend并返回`BackendError`。`bind_event_ingress`返回`Err`时没有retain handle；返回`Ok`时已retain唯一handle，但仍不启动callback source，且bind过程中没有event。public facade不重解释backend的command返回值：它只在本地closed/wire validation失败时直接返回`CommandDispatchError`，否则原样返回backend的dispatch `Result`。所有command request均按value传递并携带caller-owned IDs。`dispose()`是单独的本地lifecycle API，不进入command/event contract。

原则：

- 平台执行上下文、权限宿主和平台专属配置在创建 native backend 时提供，不塞入通用 BackendGate config。
- `BleBackend`/`BleEventSink` trait自身声明`Send + Sync`，无需在每个使用点重复 `+ Send + Sync`。
- event queue、容量、drop/coalesce 和 backpressure 由下游 sink 配置。
- caller-visible timeout/deadline scheduler 由下游拥有；BackendGate 不维护 caller clock/timer。Platform backend 另自有不可变的 native safety watchdog，用于防止 active native operation 无限占用 driver lane；它不是 caller deadline，也不由 `BackendGate` 控制。
- BackendGate没有recent command retention、public ID allocator、BLE domain registry或process-local ingress registry。direct handle对象图每BackendGate固定O(1)，不需要用户配置。

### 6.4 Platform 与 capabilities

v0.1 connected one-shot RSSI capability 固定为：Windows `false`、Android `true`、Apple `true`、BlueZ/Linux `false`。Windows `RawSignalStrengthInDBm` 与 BlueZ `Device1.RSSI` 都是 advertisement/inquiry observation，不满足 `ReadRssiCommand` 语义。

### 6.5 Adapter 与授权

```rust
pub enum AdapterState {
    Unknown,
    Unavailable,
    PoweredOff,
    PoweredOn,
}

pub enum AuthorizationState {
    NotRequired,
    NotDetermined,
    Denied,
    Restricted,
    Authorized,
}

pub struct AdapterSnapshot {
    pub state: AdapterState,
    pub scan_authorization: AuthorizationState,
    pub connection_authorization: AuthorizationState,
    pub name: Option<String>,
}
```

adapter state 与 authorization 是正交维度：`AdapterState`只表达adapter/central能力是否存在以及当前电源状态，不能用`Unauthorized`重复编码授权。`scan_authorization`覆盖start/stop scan及advertisement observation；`connection_authorization`覆盖connect/disconnect、GATT discovery/read/write/notification和connected RSSI。对应operation可执行的正常组合是`PoweredOn + (Authorized | NotRequired)`；一个authorization group未允许不得阻止另一个已允许group的operation，具体command仍须在执行时重新检查，snapshot不替代operation error。snapshot只在initialize建立初始监听后发布，因此两个authorization字段都必须映射为五个确定值；`NotDetermined`只表示平台确认尚未作出授权决定，无法读取或转换状态属于setup/operation error，不以长期`Unknown`占位。

平台映射固定为：Windows无default adapter或无LE central能力时为`Unavailable`，`RadioState::Unknown/On/Off/Disabled`分别映射为`Unknown/PoweredOn/PoweredOff/PoweredOff`，v0.1不请求radio control consent且两个authorization都使用`NotRequired`；Android adapter缺失或不支持BLE central时为`Unavailable`，稳定ON/OFF映射为`PoweredOn/PoweredOff`，turning状态映射为`Unknown`，Android 12+ `BLUETOOTH_SCAN`与旧版scan/location要求映射到`scan_authorization`，`BLUETOOTH_CONNECT`映射到`connection_authorization`；Apple poweredOn/poweredOff/unsupported/unknown或resetting分别映射为`PoweredOn/PoweredOff/Unavailable/Unknown`，全局`CBManagerAuthorization`同时映射到两个authorization字段，native unauthorized且不透露电源状态时adapter state为`Unknown`；BlueZ adapter缺失为`Unavailable`，`Powered`映射为`PoweredOn/PoweredOff`且两个authorization都使用`NotRequired`。Windows package capability、Android operation-time permission变化及BlueZ D-Bus policy等仍按具体operation报告错误。逐平台事实、压缩掉的信息和`NotRequired`边界见[`platform-abstraction-and-compatibility.md`](../docs/research/platform/platform-abstraction-and-compatibility.md#3-adapterstate-与-authorizationstate)。

### 6.6 扫描配置

```rust
pub struct BluetoothUuid {
    pub value: String,
}

pub struct ScanOptions {
    pub service_uuids: Vec<BluetoothUuid>,
    pub name_prefix: Option<String>,
    pub company_id: Option<u16>,
    pub allow_duplicates: bool,
}
```

规则：

- `service_uuids`为空vector表示无service约束；每个`BluetoothUuid.value`（包括空字符串）都必须在accepted前成功解析，否则返回`InvalidRequest`且零event。v0.1接受4位16-bit、8位32-bit、32位simple 128-bit和36位hyphenated 128-bit文本；BackendGate在进入backend前统一规范化为lowercase hyphenated 128-bit，不接受`0x`前缀、brace、URN或隐式trim。重复canonical UUID不改变语义；规范化后的列表做**any-of**匹配。service filtering是公共contract保证，不设置“是否支持”capability；平台不能native pushdown时由backend callback mapping补做。`name_prefix=None`表示无名称约束；`Some("")`是accepted前`InvalidRequest`，其他值按mapped UTF-8 local name做大小写敏感的精确prefix匹配。`company_id`只匹配任意`ManufacturerData.company_id`是否存在，不匹配payload。
- service、name和company三类已指定条件之间固定使用**AND**；`service_uuids`列表内部固定为any-of。某类条件未指定时该类为true；已指定时，只有native filter对完全相同predicate提供positive evidence，或mapped observation字段本身匹配，才为true。缺少被要求字段时不匹配，不以unknown伪装成功。`allow_duplicates`不参与predicate。
- 过滤职责固定在backend：backend保存本scan session不可避免的`ScanOptions`/correlation，尽量把条件下推给OS，并在native callback mapping后补做OS未完整覆盖的公共predicate；只有满足predicate的observation才能emit `AdvertisementObserved`。BackendGate facade只做accepted前wire校验和UUID规范化，不保存active options、不二次过滤，也不会把一个backend event变成零/多个output。
- v0.1不定义通用boolean expression、任意predicate、address filter、RSSI阈值或payload mask。空`ScanOptions`请求平台当前可观察到的最宽scan stream；调用方应只把“必须满足”的硬条件放入`ScanOptions`，并在downstream对已上行结果增加产品级软过滤、排序、聚合和选择。downstream不得承担公共`ScanOptions`的必要过滤。
- `allow_duplicates`是请求平台报告重复/变化observation的hint，不承诺跨平台完全相同；BackendGate和backend不为此维护长期duplicate set。downstream用`PeripheralId + ScanSessionId`决定是否合并。
- v0.1不为`service_uuids`另设数量或原始文本长度上限；每项必须符合前述四种文本形态，因此有效文本最长为36 ASCII bytes。`name_prefix`以Bluetooth名称上界限制为至多248 UTF-8 bytes，不表示单个advertisement一定能承载同等长度；超限在accepted前返回`InvalidRequest`且零event。
- Rust core使用无状态纯函数规范化command UUID，所有backend收到的`ScanOptions.service_uuids`都已canonical。backend仍须把native observation中的UUID映射为同一`BluetoothUuid`形态并执行单条observation predicate；Windows/Linux可直接复用Rust helper，Kotlin/Swift由共享conformance fixtures证明相同native输入得到相同canonical值和predicate结果。平台支持度、信息损失和兼容处理见[`platform-abstraction-and-compatibility.md`](../docs/research/platform/platform-abstraction-and-compatibility.md)。
- 平台无法提供的字段使用optional data/capability表达，不为“统一”伪造值。

### 6.7 Advertisement 数据

```rust
pub struct ManufacturerData {
    pub company_id: u16,
    pub payload: Vec<u8>,
}

pub struct ServiceData {
    pub service_uuid: BluetoothUuid,
    pub payload: Vec<u8>,
}

pub struct AdvertisementObservation {
    pub scan_session_id: ScanSessionId,
    pub peripheral_id: PeripheralId,
    pub local_name: Option<String>,
    pub advertised_services: Vec<BluetoothUuid>,
    pub manufacturer_data: Vec<ManufacturerData>,
    pub service_data: Vec<ServiceData>,
    pub rssi: Option<i16>,
    pub connectable: Option<bool>,
}

```

`connectable` 是 `Option<bool>`，因为不是每个平台和每次 advertisement 都能可靠提供。`AdvertisementObservation` 就是 v0.1 对外的基础 peripheral scan-properties DTO；不再额外定义容易暗示“canonical/latest state”的 production `PeripheralProperties`。`PeripheralEntry`、merged latest properties、observation cache 和设备列表属于 downstream projection，不由 BackendGate 定义或保存。

`AdvertisementObservation`是**platform-normalized observation**，不是原始RF packet，也不是某个peripheral的canonical/latest state。一个observation中的字段可能来自平台对advertisement与scan response的合并视图，不保证来自同一个物理packet；空vector或`None`只表示该次mapped observation没有相应证据，不表示该peripheral永久不存在该字段。平台API可能合并或覆盖重复manufacturer/service-data AD structure，v0.1保留平台能提供的mapped entries但不承诺恢复原始结构边界。v0.1不导出platform timestamp、scan-response标记、Android data completeness、PHY/SID、TX power或raw advertisement bytes；这些信息损失不得由backend伪造。逐字段平台来源与压缩边界见[`platform-abstraction-and-compatibility.md`](../docs/research/platform/platform-abstraction-and-compatibility.md)。

Apple的`advertisedServices`只映射实际`CBAdvertisementDataServiceUUIDsKey`和`CBAdvertisementDataOverflowServiceUUIDsKey`字段；原生service-filter匹配证据只在backend内部参与predicate，不能把请求中的UUID追加到公开observation。HIL选择必须关联实际发出的scan command与同一session：仅single-provider filter能在字段隐藏时证明该provider匹配，多filter只证明OR、不能判定是哪一个；不得伪造advertisement字段或将此选择策略写成新的RF通过证据。

### 6.8 Scan session

public contract不定义`ScanPhase`或`ScanSession` record：`ScanStarted`/`ScanStopped` event variant已经表达backend观察到的事实，caller再按自己的intent、deadline和late-event policy投影`Starting/Scanning/Stopping/Stopped/Failed`等本地phase。这样不会把某一种application状态机误冻结成BackendGate ABI。`ScanStopReason`与nested `Result` shape在6.15第一次完整定义。

v0.1 conformance profile 规定每个 backend instance 同一时刻只执行一个 physical scan；BackendGate 不保存 active scan，也不负责执行该限制。调用方负责串行化 scan session；backend 对冲突请求用相应 `CommandId/ScanSessionId` 发出明确 terminal failure。共享扫描、多逻辑订阅和订阅合并属于上层资源管理策略，不进入 BackendGate v0.1。

### 6.9 连接模型

`ConnectionStateChanged`表达backend观察到的connection lifecycle事实，其`ConnectionState`与失败case在6.15第一次完整定义。public contract不定义`ConnectionRecord`；caller若建立materialized connection record，把当前`state`与时间、重试、业务session等字段放在自己的record中是合理的。connect timeout、自动重连、retry和backoff完全由上层应用决定。

### 6.10 GATT database

```rust
pub struct CharacteristicProperties {
    pub readable: bool,
    pub writable_with_response: bool,
    pub writable_without_response: bool,
    pub notifiable: bool,
    pub indicatable: bool,
}
```

backend 发现 GATT database 时生成 opaque public GATT handle，并回显 caller-owned `GattSessionId`：

```rust
pub struct GattDatabase {
    pub connection_id: ConnectionId,
    pub gatt_session_id: GattSessionId,
    pub services: Vec<GattService>,
}

pub struct GattService {
    pub id: GattServiceId,
    pub uuid: BluetoothUuid,
    pub primary: Option<bool>,
    pub characteristics: Vec<GattCharacteristic>,
}

pub struct GattCharacteristic {
    pub id: GattCharacteristicId,
    pub uuid: BluetoothUuid,
    pub properties: CharacteristicProperties,
    pub descriptors: Vec<GattDescriptor>,
}

pub struct GattDescriptor {
    pub id: GattDescriptorId,
    pub uuid: BluetoothUuid,
}
```

backend 自己维护上述 opaque ID 到 native object 的私有 map。BackendGate 不接触 backend key，不保存 GATT database；调用方若需要 cache，消费 `GattDiscovered` 后自行保存。duplicate UUID instance 通过不同 GATT ID 保留，service、characteristic和descriptor都不得按UUID去重或以UUID作为唯一operation key。

v0.1的GATT database明确是`service -> characteristic -> descriptor`的flat traversal scope。`GattService.primary`只表达平台能够提供的primary/secondary分类：Android、Apple与BlueZ直接映射native分类，Windows device-level root service映射为`Some(true)`；无法可靠分类时为`None`。它不表达included-service topology。v0.1不遍历或导出included-service graph，也不增加`included_service_ids`；因此“完整GATT database”只表示在该flat scope内完成全部service、characteristic和descriptor枚举。

GATT 发现只有完整映射成功后才能发布 `GattDiscovered`。L2 的 `begin_discover_gatt_lane` 在提交前为这次发现建立失效观察，数据库提交后持有其生命周期。原生 `BleEvent::GattInvalidated` 按连接和会话关联，成功替换数据库、成功刷新缓存、断连及关闭 owner 也会使原会话失效。失败的重新发现保留仍有效的旧数据库。即使先发生失效再领取成功回执，观察仍然有效，无需通知订阅。等待超时允许重试。旧回执不能恢复已失效会话，旧 ID 的命令必须明确失败。调用方自行决定何时重新发现和订阅。

### 6.11 GATT command

```rust
pub enum WriteType {
    WithResponse,
    WithoutResponse,
}
```

完整 read/write command DTO 已在 6.2 定义。调用方把 backend 先前返回的 public characteristic ID 与 caller-owned connection/GATT session ID 一起传回。BackendGate 原样转发；backend 校验 handle 是否属于该 connection/GATT session，并解析 native object。v0.1 `WriteCharacteristicCommand.value` wire hard guard为至多512 bytes，超限在accepted前返回`InvalidRequest`且零event；该上限是ATT attribute/public FFI边界，不代表当前negotiated MTU，实际operation可写长度仍由backend/OS判断并在accepted后以terminal event表达。`WithResponse` 的成功最多表示 ATT/GATT write response 或平台等价确认，不表示业务处理完成；`WithoutResponse` 的成功只表示平台接受/完成本地发送尝试，不存在跨平台 remote acknowledgement。

### 6.12 Notification

public contract不定义`NotificationPhase`或`NotificationRecord`。command request用`NotificationAction`表达intent，6.15的`NotificationState::Enabled { actual_mode } | Disabled`表达backend确认的配置结果，持续`NotificationReceived`表达data；caller可据此在自己的subscription record中投影`Enabling/Enabled/Disabling/Disabled/Failed`。

notification callback 必须携带 caller-owned connection/GATT/subscription ID 和 backend 生成的 public characteristic ID。BackendGate 不映射；下游按显式 ID 判断 subscription 是否仍属于当前 session。

### 6.13 命令模型

`BleCommand` 表示投递请求，`OperationKind` 标识操作类别。`CommandCompleted` 不重复携带操作和目标，调用前登记的记录才是关联依据。

public contract不定义`CommandRecord`、`CommandTarget`或`ProjectedCommandPhase`。caller在调用前创建自己的pending record，再根据同步`Err(CommandDispatchError)`或异步`CommandCompleted.error`投影`Succeeded/Failed/TimedOut/Cancelled/Superseded/AbandonedByDispose`等本地phase。`TimedOut`既可能来自backend-confirmed `BleErrorCategory::Timeout`，也可能是caller deadline产生的本地结果；两者必须在caller telemetry中保持来源可区分。`Cancelled`同理：backend只有取得实际取消证据时才可发送`BleErrorCategory::Cancelled`，caller仍可按自己的policy本地取消等待。`Pending`、`Superseded`和`AbandonedByDispose`不由backend伪造。dispatch rejection与accepted后的completion failure必须在caller record中保持互斥，但具体record shape、timestamp和target索引属于application policy。

只有返回`Ok(())`的command才进入backend event lifecycle。同步返回只表达accepted/rejected，不表达BLE operation完成。accepted后，backend通常在native callback、async result或D-Bus reply中取得completion evidence；没有native completion callback的operation只能使用7.1逐项定义的backend-local completion point。到达该点后，backend必须且至多一次尝试发送terminal `CommandCompleted { command_id, error }`；它终结caller-owned command record，但不终结由该command建立的scan/connection/subscription session，也不是sink delivery guarantee。native callback可能永久缺失的operation可保持pending并由caller deadline终结；dispose线性化后撤销尚未到达completion point的义务。同步`Err`不得伴随或跟随任何该`CommandId`的event；一旦已emit任一event，即使callback或backend-local completion同步发生在method返回前，也必须返回`Ok(())`。调用方负责检测duplicate/orphan/late result。

### 6.14 错误模型

边界规则：

- `BackendError`只用于constructor capabilities/bind assembly、platform factory的physical-adapter resource arbitration、config、dispose和FFI lifecycle这类同步失败；同一physical adapter已有active owner时返回`ResourceBusy`，不把资源竞争伪装成BLE command结果。backend dispose/cleanup失败使用`BackendCleanup`；即使返回该错误，BackendGate也已关闭且必须继续完成其余best-effort cleanup。
- `CommandDispatchError`只用于accepted线性化点前的提交拒绝：BackendGate已关闭、request无法通过基础wire/shape校验、backend lifecycle为`InvalidState`，或dispatcher无法原子接管该command。它不表达扫描、连接、GATT等operation的最终结果。各variant不重复携带`CommandKind`：被调用的方法与caller在调用前登记的command record是operation的唯一权威；detached diagnostic需要operation时由调用侧structured tracing补充。
- permission denied、adapter off/unavailable、already scanning、unknown/stale BLE handle、connection/GATT status等属于operation/domain结果；一旦command已被接受，其terminal failure必须通过event `CommandCompleted { error: Some(error) }`表达，不能再降格为dispatch `Err`。没有command的scan/connection failure使用相应result-like data enum的`Err { error }` case，不为error复制`CommandKind`。
- command method返回`Result<(), CommandDispatchError>`。`Ok(())`是“已投递/已接受”的acknowledgement，不是operation completion；completion通常由backend在native callback/async result/D-Bus reply中产生，没有native callback时才使用逐项定义的backend-local completion point。即使completion同步发生在method返回前，它仍走event ingress。不能删除该同步边界并让所有调用固定返回成功：closed/invalid wire/未进入backend/FFI invocation failure没有合法completion可发，也会让caller无法区分“从未接管”与“已接管但callback缺失”。
- `BleEventError`是唯一event failure DTO，承载稳定category/message和可选`platform_details`诊断，只直接或间接嵌套于`BleEvent`。单独的`Option<BleEventError>`、result-like data enum与`NotificationState`通过互斥case表达terminal/result/state，不再使用discriminator + `Option<error>`或额外operation-error包装。
- `BackendError { error }`只报告无法归入具体command、scan、connection或其他domain状态变化的被动backend fault。能用具体domain event表达时必须优先使用具体event；它不是日志通道。downstream rejection和invalid ingress event分别通过`EventIngressStatus::DownstreamFailed`与`InvalidEvent`返回，绝不能递归生成`BackendError`。
- `EventSinkError` 是 Rust `BleEventSink::on_event` 对单次交付的显式拒绝；它不表达BLE operation结果，也不规定queue/backpressure策略。其detail通过`DownstreamFailed { message }`供backend诊断，但不是稳定机器协议。
- 同一调用只能走一个边界：立即`Err(CommandDispatchError)`后不得有该ID的event；一旦backend emit任一该ID的event，就必须返回`Ok(())`，后续terminal使用`CommandCompleted.error`。
- 顶层`uniffi::Error` variant的自由文本字段统一命名为`detail`；event data中的`BleEventError.message`和`PlatformErrorDetails.message`保留`message`。本地collision fixture已证明Stable UniFFI Kotlin对error字段名`message`/`cause`同样存在生成冲突，因此不得放宽。字段都只用于诊断，不是稳定机器分支协议。`CommandDispatchError::Closed`不增加自由文本；所有dispatch variant都由正在调用的方法与caller command record确定operation。
- 平台错误映射必须保留原始code/name，同时给出稳定category，方便业务决策与诊断；native exception不得直接穿过Rust FFI栈。
- backend 无法支持的命令在投递时返回 `CommandDispatchError::NotSupported`。接管后才发现不支持则通过事件报告 `BleErrorCategory::NotSupported`。不得用 cached advertisement RSSI 伪装 connected RSSI 成功。
- 公共错误不提供`retryable`、recommended backoff或user-facing action等策略字段；retry、提示、降级和结果优先级由downstream根据operation/category/platform context决定。

### 6.15 Unified event payload

backend 直接构造 [BleEvent](../crates/bleng-core/src/contract/events.rs) 的对应 variant。区分 adapter、scan、connection、GATT、读写、订阅、RSSI、MTU、设备清单与认领、companion、bond、失效、命令完成和被动故障。用互斥 case 表达状态或错误，不以可相互矛盾的 flag、可选字段或文本推断结果。

### 6.16 Public event

v0.1统一调用`BackendEventIngressHandle::push(event)`进入Rust state。`BleEvent` enum形状由类型系统和generated lifting保证；bridge只校验完整DTO中契约明确规定、类型系统无法表达的wire invariant，不设置任意diagnostic字符串长度上限。bridge把同一个语义值传给downstream，不维护第二套IDs或kind。

一次backend `push`严格对应一次downstream `on_event` attempt，bridge不推导、复制或合成额外domain event。成功command需要表达lifecycle/data update时，backend按顺序尝试两个带同一IDs的事件：先domain event，再`CommandCompleted { error: None }`；失败默认只尝试`CommandCompleted { error: Some(error) }`，真实state也变化时才先发携带同值`BleEventError`的state event。passive OS event不发`CommandCompleted`。caller-local`Pending/Superseded/AbandonedByDispose`不是backend result。

`CommandCompleted`是该`CommandId`唯一的terminal event，而不是所有后续session event的结束标记。例如`StartScan`在`ScanStarted -> CommandCompleted`后已经结束，但同一`ScanSessionId`仍持续产生advertisement；enable notification在state event与completion后结束，但同一`SubscriptionId`仍持续产生notification。其直接触发源通常是native callback/async result/D-Bus reply；无callback的平台才使用规范定义的backend-local completion point。无论completion是在method返回后异步发生，还是同步发生在返回前，都必须通过event ingress表达，不能改写成dispatch success/failure。

§6.15 所引定义中的result-like data enum和其他enum case就是规范性error shape，conformance tests直接从这些可构造值派生，不再维护另一张组合校验表。`CommandCompleted`只携带`CommandId + Option<BleEventError>`；operation和target由caller调用前登记的command record确定。同一command-associated error若按failure state event后terminal failed形成一组有序attempt，两个event中的`BleEventError`值必须相等；它们分别更新domain projection与command projection。state/cause/category是稳定机器语义，message和`PlatformErrorDetails`只补充诊断。

### 6.17 Downstream projection（非 BackendGate API）

本文的`record`不是Rust语言构造，而是调用方把事件归约后保存的一条**当前状态聚合**，也称materialized projection。需要snapshot、设备列表或command history的应用，可以在自己的runtime中消费`BleEvent`并建立projection。例如：

```rust
pub struct ExamplePeripheralProjection {
    pub peripheral_id: PeripheralId,
    pub latest: AdvertisementObservation,
    pub observation_count: u64,
}

pub struct ExampleConnectionProjection {
    pub connection_id: ConnectionId,
    pub peripheral_id: PeripheralId,
    pub state: Result<ConnectionState, BleEventError>,
    pub gatt_session_id: Option<GattSessionId>,
}

pub struct ExampleApplicationBleState {
    pub adapter: Option<AdapterSnapshot>,
    pub active_scan: Option<ScanSessionId>,
    pub peripherals: Vec<ExamplePeripheralProjection>,
    pub connections: Vec<ExampleConnectionProjection>,
    pub gatt_sessions: Vec<GattSessionId>,
    pub subscriptions: Vec<SubscriptionId>,
}
```

该结构只是文档示例，不由BackendGate导出或保存。`phase`放在这种downstream materialized record中是合理的：它表示caller消费event后归约出的当前视图，不是backend额外发送的canonical record。持久化、淘汰、排序、历史和并发模型全部由调用方决定。

---

## 7. Backend 可观察契约与 Rust downstream projection 参考

本章将跨平台backend必须满足的可观察契约与Rust application可选的downstream projection严格分开。`7.1`是Apple/Android Rust backend（及重新准入的其他平台）的规范性要求，并由共享conformance tests验证；`7.2`仅给出caller如何消费同一事件流的参考模型。

### 7.1 Backend 可观察契约（规范性）

本节只规定backend和BackendGate边界外可观察的行为，不规定任何backend内部状态机。backend可以按平台需要组织native handle、callback correlation与串行队列，但下列accepted/rejected、ID、event、terminal、sink和delivery规则必须一致。

**Accepted/rejected与terminal attempt**

- backend在其串行执行边界内原子登记correlation、取得cleanup ownership并提交执行路径时，command线性化为accepted。此前任一步失败必须完整rollback已建立的callback source、correlation、queue entry和cleanup owner，再返回`Err(CommandDispatchError)`；不得保留该command状态或emit event。此后必须返回`Ok(())`，所有native结果都走event。
- backend若在method返回前同步emit任一event，必须返回`Ok(())`；`event -> Err`与`Err -> later event`都是contract violation。立即`Err(CommandDispatchError)`不是`BleEvent`，也不产生`CommandCompleted`。
- 到达operation/platform定义的completion point后，backend必须且至多一次**尝试**发送terminal；`Delivered`不是该义务的一部分。completion evidence通常来自native callback、async result或D-Bus reply；无callback的operation只能使用下表明确列出的backend-local completion point。native callback长期缺失时BackendGate不启动timer；backend后来取得completion evidence时仍作该唯一terminal attempt。
- 成功且有domain data/state的command固定按`domain event -> CommandCompleted { error: None }`作两个有序attempt。失败默认只作`CommandCompleted { error: Some(error) }` attempt；可观察state确有变化时才先作携带同值`BleEventError`的failure state event attempt。平台/backend确认timeout或实际取消时仍使用`Some(error)`，并分别把`error.category`设为`Timeout`或`Cancelled`；不得再增加第二个outcome discriminator。
- backend不得为同一`CommandId`尝试第二个terminal。passive adapter、advertisement、notification和disconnect event没有command lifecycle，不合成`CommandCompleted`。

**ID、session与handle validation**

- domain/state/data event必须回显其适用的caller-owned target/session IDs；target与event IDs不一致属于contract violation。`CommandCompleted`只回显同一backend lifecycle内唯一且不复用的`CommandId`，caller从调用前登记的command record解析target，不在terminal中复制target IDs。晚到callback必须保留原command/session IDs，不得改挂到当前session。unknown或错误`CommandId`是orphan/contract violation；terminal不重复target字段本身不是错误。
- v0.1同一时间最多支持一个active scan。第二个scan command若已accepted，应以`InvalidState` terminal failure结束；只有尚未accepted时才返回`Err(CommandDispatchError)`。
- `StartScan`以`ScanStarted` domain event后terminal `error: None`；scan session继续存在并产生advertisement。`StopScan`使用新的`CommandId`并携带原`ScanSessionId`。主动stop成功使用`ScanStopped { result: ScanStopResult::Ok { reason: ScanStopReason::Requested { command_id: stop_command } } }`；被动挂起使用`Ok { reason: SystemSuspended }`，被动失败使用`Err { error }`；后二者不携带stop command，也不为已完成的start command生成第二个terminal。
- `AdvertisementObserved.scan_session_id`必须回显start request的scan ID；stop/failed后晚到advertisement仍携带旧ID。同一backend lifecycle中，同一平台peripheral的duplicate advertisement必须复用`PeripheralId`。
- 每个connect intent使用新的`ConnectionId`。v0.1同一peripheral最多一个active connection；违规请求在accepted前可同步拒绝，accepted后必须以`InvalidState` terminal failure结束。`Connected`回显connect `CommandId + ConnectionId`；被动断连可以没有command ID，但必须携带`ConnectionId`。
- discover request携带`ConnectionId + GattSessionId`，每个discover intent使用新的`GattSessionId`；非连接状态同样按accepted边界同步拒绝或terminal failure。duplicate UUID合法，backend必须生成不同GATT ID，不得按UUID去重。
- backend必须校验read/write/notify的characteristic handle属于request指定的connection/GATT session。enable notification前必须校验notify/indicate capability；callback必须回显connection/GATT session/subscription/characteristic typed IDs。enable command与持续notification data分开；对已移除/unknown subscription的重复disable在accepted前同步返回`InvalidState`且零event，不重复native side effect。`dispose/close`单独保持幂等成功。
- 特征访问以同一连接、GATT 会话和特征实例为范围。L0 的 [`GattAccess::conflicts_with`](../crates/bleng-core/src/contract/capabilities.rs) 定义准入规则。L2 根据预留事实以 `OperationBusy` 拒绝冲突，L1 根据原生队列和路由独立检查，接纳前返回 `InvalidState` 且不发事件。排队或执行中的读取与订阅启用、禁用双向互斥。稳定订阅仅在装配时声明 `ValueCallbackMode::IndependentSnapshots` 的后端上允许读取。Android API 33+ 的两个独立回调均携带值快照。Apple 以及旧版 Android 使用 `Exclusive`。写入及普通描述符操作可以按 FIFO 排队，CCCD 仍由订阅流程独占。禁止用下一次值回调猜测来源或自动停订再订阅。
- adapter非`PoweredOn`或当前operation group的authorization不是`Authorized | NotRequired`时不得把operation伪装成成功：request若可accepted，应通过terminal failure报告adapter/authorization state；只有无法进入异步完成通道时才返回`Err(CommandDispatchError)`。adapter离开`PoweredOn`或相关authorization变为不可用时，应在相关`ScanStopped.result`或`ConnectionStateChanged.result`中emit `Err { error }`；由此导致的accepted command失败必须在terminal回显对应`CommandId`。另一authorization group不参与本operation的可用性判断；BackendGate不预先维护这些snapshot状态。

**Sink status与delivery order**

- `InvalidEvent`或`DownstreamFailed`消费当前emission attempt：backend不重试同一event，仍提交terminal/correlation cleanup并继续后续event；只有`Closed`才停止向该ingress push。backend不得通过同一失败sink递归发送diagnostic。
- `EventIngressState.inner` mutex只保证同一BackendGate的`on_event`调用不并发。多个native callback线程并发push时，mutex取得顺序就是实际delivery-attempt顺序，但BackendGate不宣称它是平台因果总序。
- backend必须保持同一command的`domain -> terminal`以及同一session teardown相关事件的程序顺序；不同command/source之间不保证全序。v0.1不携带统一platform timestamp；需要时间线的caller在接纳event时使用自己的clock记录。
- v0.1不分配event sequence，也不提供sink拒绝造成的gap检测。未来增加sequence属于public ABI变更，不能暗示v0.1已有gap语义。
- conformance harness必须验证：相同caller-owned IDs、相同backend attempt order和相同sink acceptance结果产生相同的可观察delivery结果；并覆盖本节全部accepted/rejected、ID回显、domain/terminal、terminal attempt、sink status、delivery order、session/handle validation、completion semantics和平台约束。

backend与BackendGate obligation固定如下，不混入caller projection policy：

| 情况 | backend obligation | BackendGate obligation |
|---|---|---|
| 立即提交拒绝 | 返回`Err(CommandDispatchError)`，不得emit该`CommandId`的任何event | 原样返回`Err`，不合成event |
| accepted command成功 | 返回`Ok(())`；到达completion point后必要时先attempt domain event，再作唯一`CommandCompleted { error: None }` attempt | 对每个attempt返回ingress status，不跟踪command |
| accepted command后续失败 | 返回`Ok(())`；作唯一`CommandCompleted { error: Some(error) }` attempt；真实state变化时可先attempt携带同值`BleEventError`的failure state event | 对每个attempt返回ingress status，不合成错误 |
| 平台/backend确认timeout | 作唯一`CommandCompleted { error: Some(error) }` terminal，`error.category = Timeout` | 不启动timer |
| 平台/backend确认实际取消 | 原operation才可作唯一`CommandCompleted { error: Some(error) }` terminal，`error.category = Cancelled`；stop scan、disconnect、disable notification等cleanup operation使用各自的新`CommandId` | 不合成取消结果 |
| 可归入domain的passive failure | 在对应scan/connection或其他具体domain event中发送显式`Failed { error }` case | 对wire-valid event直接转发 |
| 无法归入domain的passive backend fault | 发送`BackendError { error }`；不得把它当日志通道 | 对wire-valid event直接转发，不合成command结果 |
| passive或晚到event | 保留原有IDs并翻译平台事实 | 对所有wire-valid `BleEvent`一视同仁，不过滤stale/orphan/duplicate |
| duplicate terminal attempt | contract violation | wire-valid时仍转发，不在bridge内修复 |

**v0.1 operation completion semantics**

所有完成点都发生在backend accepted command之后；trait method的同步`Ok(())`仍只表示backend接管。平台API在backend执行上下文中返回`false`、非success status、HRESULT/exception或D-Bus error时，backend发送terminal failure，不把它重新解释成先前trait调用的同步`Err`。

四个平台逐项调用链、官方证据、completion source、不能声称的更强语义、liveness缺口和待验证项只在[`docs/research/platform/cross-platform-command-event-contract.md`](../docs/research/platform/cross-platform-command-event-contract.md)维护；research解释证据但不覆盖本表的规范性决策。

| BackendGate operation | v0.1 terminal success语义 |
|---|---|
| `Initialize` | 初始`AdapterSnapshotChanged`已先尝试交付；snapshot不要求`PoweredOn`或任一authorization已允许，关闭、不可用或未授权状态同样可以成功初始化。 |
| `StartScan` | 平台有positive确认时使用该确认；无completion的平台以“native start call已执行且本`ScanSessionId`已建立”为backend-local成功点。 |
| `StopScan` | 本scan session的主动stop已按平台最强可用证据完成；被动stop使用`Ok(ScanStopReason::SystemSuspended)`或`Err(error)`，不改写已完成的start command。 |
| `Connect` | 本`ConnectionId`已确认进入Connected；不顺带表示完整GATT已发现。 |
| `Disconnect` | 本`ConnectionId`的BackendGate logical lifecycle已结束；不承诺系统物理链路立即消失。 |
| `DiscoverGatt` | v0.1 traversal scope内的完整`GattDatabase`已构造；失败不发布partial database。 |
| `ReadCharacteristic` | `CharacteristicRead(value)`已先尝试交付。 |
| `WriteCharacteristic(WithResponse)` | 平台/ATT等价write response成功；不表示peripheral业务层处理完成。 |
| `WriteCharacteristic(WithoutResponse)` | 平台接受/完成本地发送尝试；绝不表示remote acknowledgement或业务处理。 |
| `SetNotifications(enable)` | 本subscription routing/config按default或strict request成功；event报告可知的`actual_mode`，后续value是passive event。 |
| `SetNotifications(disable)` | 本`SubscriptionId`已关闭并报告`NotificationState::Disabled`；不要求平台全局notification状态为false。 |
| `ReadRssi` | connected one-shot RSSI已取得；capability false的平台accepted后以`NotSupported` terminal failure结束。 |
| `dispose/close` | 不是command；同步关闭本backend lifecycle，不发event，不保证等待所有无线操作完成。 |

平台特例与实现约束：

1. Windows initialize不调用`Radio.RequestAccessAsync()`；该权限只用于改变radio state，枚举和读取state不需要。v0.1不提供打开/关闭系统Bluetooth的command。
2. Windows `ScanStarted`不是OS started callback；`BluetoothLEAdvertisementWatcher::Start()`成功本地返回表示scan request已提交，backend据此尝试`ScanStarted -> CommandCompleted`。不得把紧随`Start()`的同步`Status()`读取作为额外完成gate：2026-08-31实测该读取仍可为`Created`，后续失败、abort或suspend继续由`Stopped`表达。对应开发RF证据见[`2026-08-31 Windows/Android scan smoke`](../docs/testing/reports/2026-08/2026-08-31-windows-android-scan-smoke.md)。
3. Android scan callback固定在main Looper；GATT callback使用调用方提供的`Handler`，未提供时是unspecified background thread。backend应显式提供Handler以固定串行上下文。
4. Android API 33+ style characteristic/descriptor write的`Int SUCCESS`是immediate API acceptance；GATT completion status是另一层，不能混用。
5. Android backend写CCCD时必须显式选择notification/indication：`PlatformDefault`由backend按characteristic capability选择，strict request必须按请求选择或失败；`setCharacteristicNotification`不是CCCD completion，`onCharacteristicChanged`也不是enable completion。
6. Apple connect不自动timeout；write without response的ready callback是背压解除，不是某个write completion。
7. BlueZ method reply/error是D-Bus operation result，不是“先accepted、稍后另有通用completion”；Linux backend把异步D-Bus reply映射为BackendGate terminal event。
8. `CommandCompleted { error: None }`必须按上表对应行解释，不得在公共文档中笼统定义成OS、controller、peripheral和业务应用全部完成。

### 7.2 Rust downstream projection（非 BackendGate API）

本节只是一种Rust application reference projection，**非规范性**。这些状态、transition、event disposition和command tracker都不是public DTO，不由BackendGate保存，也不是Kotlin/Swift/Rust backend内部状态机的实现蓝图；caller可以使用actor、channel、UI loop或其他runtime形成不同但等价的业务视图。

**Adapter projection**

```mermaid
stateDiagram-v2
    [*] --> Unknown
    Unknown --> Unavailable
    Unknown --> PoweredOff
    Unknown --> PoweredOn
    Unavailable --> Unknown
    Unavailable --> PoweredOff
    Unavailable --> PoweredOn
    PoweredOff --> Unknown
    PoweredOff --> Unavailable
    PoweredOff --> PoweredOn
    PoweredOn --> Unknown
    PoweredOn --> Unavailable
    PoweredOn --> PoweredOff
```

adapter state与两个operation-group authorization在snapshot中分开；application按`PoweredOn + (Authorized | NotRequired)`分别判断scan和connection操作组当前是否可用，也可以把`Denied | Restricted`组合投影为未授权UI状态。

**Scan projection**

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Starting: start_scan
    Starting --> Scanning: ScanStarted
    Starting --> Idle: start failed or caller timeout
    Scanning --> Stopping: stop_scan
    Scanning --> Idle: platform stopped or adapter lost
    Stopping --> Idle: ScanStopped or caller timeout
```

**Connection projection**

```mermaid
stateDiagram-v2
    [*] --> Connecting
    Connecting --> Connected
    Connecting --> Failed
    Connecting --> Disconnected
    Connected --> Disconnecting
    Connected --> Disconnected: passive disconnect
    Disconnecting --> Disconnected
    Disconnecting --> Connected: disconnect failed
```

**GATT projection**

```text
Unknown -> Discovering -> Ready
                    \-> Invalidated/Failed
Ready -> Discovering    rediscover
Ready -> Invalidated    service changed or disconnect
```

**Notification projection**

```text
Disabled -> Enabling -> Enabled -> Disabling -> Disabled
                    \-> Failed          \-> Failed
Enabled -> Disabled on disconnect or GATT invalidation
```

**Command projection**

```text
Pending -> Succeeded
Pending -> Failed
Pending -> TimedOut
Pending -> Cancelled
Pending -> Superseded
Pending -> AbandonedByDispose
```

参考caller policy如下：

- caller在调用public command method前分配并登记`CommandId`，以关联method返回前同步到达的callback；同步`Err(CommandDispatchError)`使本地record立即按dispatch rejected终结。
- 每个 owner 同时最多一个活跃扫描，每个外设最多一条连接生命周期。连接终态、断开意图和命令回执独立结算。`Requested` 仅记录意图。宿主须确保已结束的连接被准确报告一次，即使命令失败或等待超时。仅连接成功或权威恢复快照可以建立连接视图。失效会话的迟到回执不得重建视图，重附时丢弃无法重新核实的拓扑。替换 owner 之前须验证该代清理完成且所有计数归零。
- caller deadline与backend result竞争时，先被caller state machine接受的terminal outcome获胜。deadline可先把projection终结为`TimedOut`；原operation的晚到event仍按原ID识别为late，不改写既有outcome。
- v0.1提供受控的`cancel_operation(command_id)`，但它不是伪造完成结果的万能清理命令：`BackendGate`只在线性化backend control request后返回同步接受/拒绝，`Ok`仅表示backend接受了取消请求，不表示native teardown已经完成；原operation仍必须按自己的唯一terminal/domain evidence完成，迟到event保留原`CommandId`。
- `Bleng` 的 typed handle 分离结果与控制。一次只能有一个 `wait`，等待超时可以重试，结果只能领取一次。并发 `cancel` 返回 §16.1.8 的 `CancelOutcome`，取消被拒绝时原 waiter 继续有效。Rust、生成绑定、artifact runtime 与真机证明仍各自独立，不能由接口存在推导全部平台已通过。
- retry是新的intent：caller分配新的`CommandId`，并在创建新scan、connection或GATT session时分配相应的新session ID；旧attempt的结果保持late/stale，不迁移到retry。
- `Superseded`表示caller用新intent替代旧pending intent；`AbandonedByDispose`表示caller在本地dispose/runtime shutdown时放弃等待。二者都只是projection outcome，不作为backend `CommandCompleted`发送。
- 需要可靠terminal的application sink应先可靠入队再返回成功。下游只能对成功接纳的event自行编号并维护state revision，不能依赖v0.1不存在的global sequence或gap detection。

event disposition参考表只描述application消费策略，不反向要求BackendGate内建tracker或过滤：

| 输入/情况 | reference disposition | caller参考行为 |
|---|---|---|
| 首次匹配的domain/terminal event | `Accepted` | 按同一command的delivery order归约；terminal仅在record仍pending时终结，`CommandCompleted { error: Some(error) }`保存其`BleEventError` |
| caller deadline | local `TimedOut` | 可发operation-specific cleanup；后续原ID completion按late处理 |
| duplicate observation | `Accepted`或application-defined coalesce | 决定保留、合并或丢弃，不把正常重复视为backend违规 |
| duplicate terminal | `Duplicate` / `ContractViolation` | terminal set保持第一次已接受outcome，并记录backend violation |
| 旧command/session ID | `Stale` | 忽略业务更新，可保留telemetry |
| caller table未知ID | `Orphan` | 忽略或记录backend/lifecycle diagnostic |
| command target与event IDs不一致 | `ContractViolation` | 不应用业务更新，记录contract diagnostic |

测试支持代码可以定义`ExampleEventDisposition::{Accepted, Duplicate, Stale, Orphan, ContractViolation}`和reference command tracker，用于conformance/proptest；它们不是BackendGate production API或运行时状态。

---

## 8. 详细协议流程

图中 App 表示 L0 的 Rust 调用方，生产路径由 `Bleng` 承担。`BackendGate` 只管理装配和关闭所需的状态。所有 command/session ID 在调用前由 caller runtime 创建并登记；`BackendGate::dispatch` 校验并同步转发并立即返回 `Result<(), CommandDispatchError>`。图中的正常路径使用 `Ok(())`：它仅确认 command 已被接受，不确认 BLE operation 完成。通用 `Err` 分支是“无 event，caller 立即终结本地 record”；accepted command 的最终结果才由事件表达。backend 允许在 `Ok` 返回前同步 emit，因此 caller 不能等 method 返回后才登记 ID。

### 8.1 构造与初始化

```mermaid
sequenceDiagram
    participant App
    participant BackendGate
    participant Backend as Inert backend
    participant Ingress as BackendEventIngressHandle
    participant Output as Rust BleEventSink
    participant OS

    App->>Output: create downstream dispatcher
    App->>Backend: construct inert backend
    App->>BackendGate: new(backend, output)
    BackendGate->>Backend: capabilities()
    Backend-->>BackendGate: capabilities or BackendError
    BackendGate->>BackendGate: validate and cache capabilities or fail assembly
    BackendGate->>BackendGate: create state and direct handle with Weak state
    BackendGate->>Backend: bind_event_ingress(handle)
    alt bind rejected
        Backend-->>BackendGate: Err without retaining handle
        BackendGate->>BackendGate: close state and best-effort dispose backend
        BackendGate-->>App: Err(BackendError)
    else bind accepted
        Backend-->>BackendGate: Ok after retaining handle
        BackendGate-->>App: Ok(BackendGate)
        App->>App: allocate and register CommandId
        App->>BackendGate: dispatch(InitializeCommand)
        BackendGate->>Backend: dispatch(BleCommand)
        Backend-->>BackendGate: accepted or CommandDispatchError
        alt dispatch rejected
            BackendGate-->>App: Err(CommandDispatchError)
            App->>App: terminate local command record and expect no event
        else command accepted
            BackendGate-->>App: Ok(())
            Backend->>OS: query adapter and authorizations
            OS-->>Backend: state callback
            Backend->>Ingress: push(event)
            Ingress->>Ingress: upgrade Weak state
            Ingress->>Output: validate then on_event
            Output->>Output: dispatch to caller-owned execution context
        end
    end
```

初始化规则：

- platform factory只构造inert backend；backend在`bind_event_ingress`成功前不启动BLE工作、不接受command、不调用`handle.push`。
- `BackendGate::new`先调用一次side-effect-free `backend.capabilities()`并校验/cache结果，再创建direct handle并执行唯一一次bind；全部assembly步骤成功才返回完整BackendGate。capabilities/bind任一步失败都best-effort dispose backend并返回typed`BackendError`，不暴露半初始化BackendGate；bind `Err`必须表示backend未retain handle，重复bind必须被backend拒绝。
- initialize是该backend lifecycle唯一一次attempt；它成功建立初始监听并按`AdapterSnapshotChanged(command_id=Some(...)) -> CommandCompleted { error: None }`尝试交付。初始snapshot不要求`PoweredOn`或任一authorization已允许；关闭、不可用或未授权状态仍可成功初始化。initialize成功前其他BLE command同步`InvalidState`；并发/重复initialize同样拒绝；accepted setup failure后backend必须dispose/recreate。
- 应用提供的`BleEventSink`是dispatch adapter，不应在callback栈中执行长业务逻辑。
- `on_event` 可能在公共 command method 返回前同步发生，因此 caller 必须在调用前分配并登记 ID，事件只依赖自身携带的 ID/payload。
- 下游负责把事件送到自己的 channel/Handler/actor，并在那里维护 UI 或业务状态。
- BackendGate 不提供 snapshot/command history；下游若需要可观测状态，由其消费事件后自行建立。

### 8.2 扫描开始与结果

```mermaid
sequenceDiagram
    participant App
    participant BackendGate
    participant Backend
    participant OS
    participant Ingress as BackendEventIngressHandle
    participant Output as Rust BleEventSink

    App->>App: allocate and register CommandId and ScanSessionId
    App->>BackendGate: dispatch(StartScanCommand)
    BackendGate->>Backend: dispatch(BleCommand)
    Backend-->>BackendGate: Ok(())
    BackendGate-->>App: Ok(()) dispatch accepted
    Backend->>OS: invoke platform scan start
    OS-->>Backend: platform-specific start evidence or local return
    Backend->>Ingress: push ScanStarted and completion
    Ingress->>Ingress: upgrade Weak then validate events
    Ingress->>Output: ScanStarted then CommandCompleted
    OS-->>Backend: advertisement callback
    Backend->>Ingress: push AdvertisementObserved
    Ingress->>Ingress: upgrade Weak then validate shape
    Ingress->>Output: AdvertisementObserved
    Output->>Output: dispatch to caller-owned execution context
```

处理 advertisement：

1. backend 在 event 中回显 caller-owned `ScanSessionId`。
2. backend 为新发现的平台 peripheral 生成 opaque `PeripheralId`，duplicate observation 复用该 ID。
3. backend执行6.6定义的公共scan predicate：能下推的条件交给平台，未下推但可由当前observation判断的条件必须在单条callback mapping中补做；不匹配的observation不得emit。downstream只能增加业务过滤。Android/Apple没有scan-start success callback，其`ScanStarted`使用7.1定义的backend-local completion；后续平台失败作为被动`ScanStopped`或仍pending start的terminal failure。
4. bridge 只校验 payload shape，并把同一个 `BleEvent` 调用 downstream sink；不添加序号或其他字段。
5. 下游比较 active `ScanSessionId`，忽略旧 session event。
6. 下游决定是否缓存、合并、排序或丢弃 duplicate observation。

### 8.3 停止扫描

1. caller 分配新的 stop `CommandId`，调用 `stop_scan(command_id, scan_session_id)`。
2. BackendGate 原样转发。
3. backend 停止 watcher 并解除 callback token。
4. 成功且scan lifecycle确实从active转为stopped时，backend发送`ScanStopped { scan_id, result: ScanStopResult::Ok { reason: ScanStopReason::Requested { command_id: stop_command } } }`，随后发送同一command的`CommandCompleted { error: None }`。
5. 若scan已经stopped/aborted，重复stop幂等terminal `error: None`，但不伪造第二个`ScanStopped`状态变化。
6. 平台因system suspend被动停止时发送`result: ScanStopResult::Ok { reason: ScanStopReason::SystemSuspended }`；因adapter lost、scan authorization revoked、platform error或其他异常停止时发送`result: ScanStopResult::Err { error }`。两者都没有stop command，也不为已完成的start command再发completion。
7. 后续晚到 advertisement 仍携带旧 scan ID，由下游忽略。

### 8.4 建立连接

```mermaid
sequenceDiagram
    participant App
    participant BackendGate
    participant Backend
    participant OS
    participant Sink

    App->>App: allocate and register CommandId and ConnectionId
    App->>BackendGate: dispatch(ConnectCommand)
    BackendGate->>Backend: dispatch(BleCommand)
    Backend-->>BackendGate: Ok(())
    BackendGate-->>App: Ok(()) dispatch accepted
    Backend->>OS: invoke platform connect path
    Backend->>Sink: optional backend-local Connecting state
    OS-->>Backend: platform-specific connected evidence
    Backend->>Sink: ConnectionStateChanged Connected then CommandCompleted
    Sink-->>App: dispatch same BleEvent variants
```

连接规则：

- caller 只能使用 backend 先前 advertisement event 给出的 `PeripheralId`。
- backend 使用自己的 private map 查找或创建 native device handle。
- backend 以 caller-provided `ConnectionId` 标记该 native connection lifecycle。
- `Connecting` 可以是 backend-local command lifecycle state；Windows 没有文档化的 connecting callback，不能声称每个平台都由 OS 产生该事件。
- connect成功按`ConnectionStateChanged { result: ConnectionStateResult::Ok { state: ConnectionState::Connected } } -> CommandCompleted { error: None }`交付；Windows不能把`BluetoothLEDevice.FromIdAsync` object创建当成Connected。
- connect failure必须回显同一`CommandId + ConnectionId`；若连接projection确实进入失败state，按`ConnectionStateChanged { result: ConnectionStateResult::Err { error } } -> CommandCompleted { error: Some(error) }`交付，并保证两个event中的`BleEventError`值相等；否则只发terminal failure。
- connect timeout、晚到 Connected 接受/忽略和是否主动 disconnect 都由 caller runtime/state policy 决定。

#### 主动断开

1. caller为disconnect分配新的`CommandId`，并传入当前`ConnectionId`。backend仍拥有active或connecting lifecycle、且能在当前dispatch边界原子取得logical teardown与cleanup ownership时才可accept；已移除/unknown connection返回`InvalidState`，dispatcher/ownership无法接管时返回`BackendUnavailable`，两者都发生在accepted前且该disconnect ID零event，因此重复调用不会产生第二次native side effect或状态事件。
2. connected lifecycle成功断开时，backend先尝试`ConnectionStateChanged { command_id: Some(disconnect_command), result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected }, ... }`，再尝试`CommandCompleted { command_id: disconnect_command, error: None }`。成功只表示BackendGate logical connection lifecycle与owned resources已结束，不承诺系统物理链路立即消失。`Disconnecting`是可选的backend进度事件：Android可以在调用`BluetoothGatt.disconnect()`前发出，Apple因`cancelPeripheralConnection`是nonblocking且以`didDisconnectPeripheral`作为可靠终态，可以不发该中间事件；共享caller/test不得把它作为跨平台必需序列。
3. disconnect针对仍pending的connect时，backend分别保留两个correlation。平台能确认原connect**由该disconnect实际取消**时，原connect command先作唯一`CommandCompleted { error: Some(error), ... }`且`error.category = Cancelled`的attempt，再按上一条完成disconnect；若平台返回的是独立connect failure，则按原证据terminal failed而不是cancelled。Windows等不能确认native connect cancellation的平台不得伪造`Cancelled`：backend可在logical lifecycle与owned resources结束后完成disconnect，原connect仍按其既有completion evidence/liveness规则等待；caller deadline可先终结projection，任何晚到结果保留原connect IDs。
4. passive disconnect与已accepted disconnect竞争时，只emit一次`Disconnected`状态变化；只要disconnect目标已经按7.1语义达到，disconnect terminal succeeded。若平台拒绝且logical lifecycle仍未结束，disconnect terminal failed；真实state同时变化时才先发对应state event。
5. disconnect完成后backend释放active connection/GATT/subscription native object；若native pending connect不能取消，只保留将晚到callback关联到原IDs所必需的最小correlation，直到native completion或BackendGate dispose，且不得让晚到callback重新成为当前logical connection。caller projection按旧IDs忽略该结果。

### 8.5 GATT discovery

1. caller 分配 `CommandId + GattSessionId`，调用 `discover_gatt(command_id, connection_id, gatt_session_id)`。
2. BackendGate 原样转发。
3. backend 校验 native connection 状态并枚举 service、characteristic、descriptor。
4. backend 为每个实例生成 public opaque GATT ID，并保存到 native object 的 private map。
5. backend emit `GattDiscovered { command_id, database: GattDatabase { connection_id, gatt_session_id, services } }`，随后emit`CommandCompleted { error: None }`；connection/GATT session ID只在database中保留一份。
6. bridge 按输入顺序逐个直接交付。
7. caller 决定是否替换自己的 GATT cache，并使旧 GATT session/subscription projection 失效；失败时只消费 terminal failure，不替换 cache。

发现结果必须保留重复 UUID instance，不能使用 UUID map 覆盖。发现采用all-or-error：只在v0.1 `service -> characteristic -> descriptor` flat traversal全部成功后发送一个database；included-service graph不在本阶段遍历或导出。

### 8.6 Characteristic read

读取与通知共存遵守 §7.1 的特征访问规则。通知不能结算读取。主动读取与通知流之间没有原子快照保证，需要连续性的应用应使用外设提供的序列号或版本。

```mermaid
sequenceDiagram
    participant App
    participant BackendGate
    participant Backend
    participant OS
    participant Sink

    App->>App: allocate and register CommandId
    App->>BackendGate: dispatch(ReadCharacteristicCommand)
    BackendGate->>Backend: dispatch(BleCommand)
    Backend-->>BackendGate: Ok(())
    BackendGate-->>App: Ok(()) dispatch accepted
    Backend->>OS: enqueue read
    OS-->>Backend: read callback
    Backend->>Sink: CharacteristicRead then CommandCompleted
    Sink-->>App: dispatch same BleEvent variants
```

read成功按`CharacteristicRead -> CommandCompleted { error: None }`交付；失败默认只发`CommandCompleted { error: Some(error) }`。result必须由backend回显command/connection/GATT session/characteristic ID；BackendGate不保存command record。

### 8.7 Characteristic write

1. caller 分配 command ID，并传 connection/GATT session/characteristic ID、bytes 和 `WriteType`。
2. BackendGate 原样转发，不建立 command record，也不合成 validation event。
3. backend 校验 payload size、handle scope/properties；MTU 最终约束由 backend/OS 决定，失败通过 terminal event 表达。
4. backend 串行或按平台要求调度 write。
5. with response 在平台/ATT 等价确认后成功，但仍不等于业务层处理完成。
6. without response 的“成功”定义为平台接受或完成本地发送尝试，不是 peripheral acknowledgement/receipt/processing。
7. Apple without-response 在 `canSendWriteWithoutResponse == false` 时由 backend 私有队列等待 readiness；ready callback 只解除背压，不完成某个 write。
8. Android characteristic write 使用两阶段结果：`BluetoothStatusCodes.SUCCESS` 只接受请求，`onCharacteristicWrite` 才是 framework completion；两种 write mode 共用 GATT operation queue。
9. backend上报`CharacteristicWritten`后显式上报terminal `CommandCompleted`；失败时只上报`CommandCompleted { error: Some(error) }`，均回显caller-owned ID。

Windows 与 Android conformance 文档必须明确两种 write 的成功语义；Apple 和 BlueZ mapping tests 也必须验证 without-response 不被命名为 peer acknowledgement。

### 8.8 开启 notification

1. caller分配`CommandId + SubscriptionId`，并传connection/GATT session/characteristic ID和`NotificationAction::Enable { mode }`或`Disable`。
2. backend校验handle/property；同一characteristic存在pending read时，enable在accepted前同步返回`InvalidState`且零event。strict request只有能证明满足时才继续，否则terminal `NotSupported`。`PlatformDefault`允许native API选择，成功event尽可能报告`actual_mode`。
3. Android enable固定为：先`setCharacteristicNotification(true)`注册local routing，再按request写对应CCCD；CCCD失败时best-effort回滚local routing。
4. Android disable 固定为：先写 disable CCCD并等待成功，再关闭 local routing；远端已 disabled 但 local unregister 失败时报告 partial failure，不能伪造完整成功。
5. Windows enable 先注册 `ValueChanged` handler 再写 CCCD，避免早到 value 丢失；disable 在 CCCD 成功后撤销 handler。
6. enable成功按`NotificationStateChanged { state: NotificationState::Enabled { actual_mode }, ... } -> CommandCompleted { error: None }`尝试交付并回显enable command与subscription ID；strict request无法证明满足时不得成功，失败默认只发terminal failure。disable成功对应`NotificationState::Disabled`。
7. 后续 `NotificationReceived` 不需要原 enable command ID，但必须携带 connection/GATT session/subscription/characteristic ID，且不产生 command completion；启用/关闭进行中的 value 处理由 conformance scenario 固定，首个 value 绝不是 enable completion。
8. disable使用新的command ID和原subscription ID；active subscription成功时按`NotificationStateChanged { state: NotificationState::Disabled, ... } -> CommandCompleted { error: None }`交付，并从backend active routing中移除该subscription。
9. 已成功disable、因disconnect/GATT session replacement而移除或unknown的subscription再次disable时，backend在accepted前同步返回`InvalidState`且零event；不保留只为重复成功服务的长期subscription tombstone，也不伪造第二个state event。
10. disconnect、GATT session replacement或dispose/close后，caller将相关subscription视为失效；backend停止native callback。
11. 读与订阅的准入遵守 §7.1。禁用后的迟到值不得完成后续读取。无法证明来源的平台可在当前会话内继续拒绝读取。

### 8.9 RSSI read

- RSSI read 是单次 command，不等于 advertisement RSSI。
- backend 不支持时 capability 为 false；若仍收到 command，backend emit 明确 `NotSupported` 类失败并回显 command ID。
- 成功按`RssiRead(rssi: i16) -> CommandCompleted { error: None }`交付；成功事件不使用optional RSSI，无法得到值就是failure。
- Android 与 Apple 支持 connected one-shot RSSI；Windows 与 BlueZ v0.1 capability 为 false。advertisement RSSI 始终只属于 `AdvertisementObservation.rssi`。

### 8.10 被动断连

1. 平台产生可无 command ID、但必须带 `ConnectionId` 的 Disconnected callback。
2. 正常或远端正常结束时，backend emit统一`ConnectionStateChanged { command_id: None, result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected }, ... }`；link loss或其他异常终止使用`result: ConnectionStateResult::Err { error }`。
3. bridge 直接交付。
4. caller 比较当前 connection ID；旧 session event 可忽略。
5. caller projection 使对应 GATT session/subscription 失效。
6. backend 负责释放该 connection 的 native GATT/subscription object，并按 contract 终结其已接受但未完成的 command。

### 8.11 Timeout

`BackendGate` 不拥有 caller clock、caller deadline、caller timer、线程或调度器，也不提供 `expire_command`。Platform backend 可以拥有自己的 native safety watchdog，但它只负责防止 active native operation 无限占用 driver lane，不替代 caller deadline。

- 平台API或 backend safety watchdog 产生 native timeout 时，backend可以emit`CommandCompleted { error: Some(error) }`，其中`error.category = Timeout`；caller deadline不是backend result。
- application-level deadline 由 caller runtime 维护；到期后 caller 在自己的 command table 中标记 terminal，并按 operation 选择显式 cancellation、`stop_scan`、`disconnect` 或只忽略晚到结果。
- backend safety watchdog 超时不能直接释放 active slot 继续 FIFO；backend必须停止受影响 connection lane并执行 best-effort cancellation/recovery，直到旧 native ownership 被隔离。
- 晚到 `BleEvent` 仍携带原 `CommandId` 和 session IDs，caller 可确定性识别。
- v0.1 取消遵循 7.2：caller cancel 与 native cancellation 分层；不可取消 operation 由 caller 本地标记 `Cancelled` 并忽略 late result，不在 `BackendGate` 内启动 caller timer 或伪造 backend acknowledgement。

### 8.12 本地 dispose/close

四个平台都没有统一的“关闭整个 BLE Central backend并异步回调完成”API：Windows/Android 是同步 object close/release，CoreBluetooth 没有整体 shutdown，BlueZ 也没有关闭 daemon/client 的统一方法。因此 v0.1 不定义 `ShutdownCommand`，避免 backend 伪造不可比较的 terminal event。

```mermaid
sequenceDiagram
    participant App
    participant BackendGate
    participant State as EventIngressState
    participant Backend

    App->>App: locally settle or abandon pending command projections
    App->>BackendGate: dispose()
    BackendGate->>BackendGate: claim Open to Closing or wait for cached Closed result
    BackendGate->>BackendGate: release lifecycle mutex and acquire exclusive command gate
    BackendGate->>BackendGate: take backend slot and release command gate
    BackendGate->>State: acquire ingress mutex and drain in-flight on_event
    BackendGate->>State: set phase Closed and release downstream sink
    BackendGate->>Backend: dispose owned native resources
    Backend-->>BackendGate: cleanup result or BackendError
    BackendGate->>BackendGate: release backend and retained handle ownership
    BackendGate->>BackendGate: publish Closed with cleanup result and notify all waiters
    BackendGate-->>App: every disposer observes the same completed cleanup result
```

关闭实现见 [gate.rs](../crates/bleng-core/src/gate.rs)。`Closing`领取唯一cleanup职责，slot取走才关闭command admission，`Closed(result)`才证明drain/cleanup结束；三个时点不能混同。不能因lock poison或backend dispose `Err`提前`?`跳过安全释放或结果发布。显式dispose与并发/重复调用均返回同一缓存结果；`Drop`委托同一路径，不另做cleanup或重复打印foreign文本。装配失败时直接清理 backend。清理成功且资源归零才返回原装配错误。清理失败或资源残留则返回含原始错误与清理详情的 `BackendError::BackendCleanup`。

生命周期不变量：

- `dispose/close` 是本地 lifecycle operation，不是 BLE command：不创建 `CommandId`、不产生 domain event 或 `CommandCompleted`。
- caller在调用前把pending command projection标记为`AbandonedByDispose`；BackendGate不替它批量生成`Cancelled`。dispose取得exclusive command/close gate是本地关闭线性化点，此后撤销尚未到达completion point的backend terminal义务，backend只做correlation/native resource cleanup。
- BackendGate用exclusive gate等待已进入command返回并原子取走backend slot，随后立即释放gate；新command可继续取得read guard，但因slot为`None`只能返回`Closed`。BackendGate再取得ingress mutex；该锁等待已经进入的`on_event`返回，随后BackendGate把phase切换为`Closed`并`take()`/释放sink，再要求局部强持有的backend best-effort stop scan、取消/断开本backend连接、撤销native callback registration并释放native handles及retained ingress handle。command/close ownership锁不跨越ingress drain或native cleanup，从而消除跨边界AB/BA锁序风险。close只drain正在执行的sink调用，不drain downstream自己的queue；dispose前已被接纳的event仍可能在业务层晚于dispose处理。close期间和之后的callback因closed phase或`Weak` upgrade失败返回`Closed`。
- backend `dispose`的同步`Err(BackendError)`只报告清理异常；BackendGate仍释放可安全释放的ownership、发布`Closed { error: Some(error), counts }`并唤醒全部waiter，不能继续发令。backend slot为`None`但lifecycle仍为`Closing`时，任何并发dispose都不得提前返回。
- dispose 幂等表示清理只运行一次。并发调用等待同一清理结果，后续调用返回缓存的成功或失败。Rust `Drop` 走同一路径。RN 和 Flutter 经 `Central` 显式 shutdown，Rust 调用方等待 `Bleng::shutdown`。历史 Tauri wrapper 的 task/emission 关闭属于当时的 integration 职责。
- close 成功表示 BackendGate/backend 持有的逻辑 lifecycle 和 native ownership 已结束，不保证 Windows/Apple 的系统物理链路立即断开，也不关闭 BlueZ daemon 或系统 Bluetooth radio。
- 每个平台`BleBackend::dispose`本身必须幂等。它在返回前（包括cleanup error路径）必须按顺序：标记backend closed；detach/invalidate native callbacks与correlation；原子取走并显式释放root retained ingress wrapper/strong reference；继续其余best-effort native cleanup；永久禁止恢复ingress。即使application另持有一个backend `Arc`，root ingress也必须已经释放。已排队/在途closure可短暂保留自己的handle并安全收到`Closed`。Rust backend 可用 Drop 兜底。Phase 0 的外语 handle 验证属于历史基线。当前 ingress 全程留在 Rust 内。

---

## 9. 事件契约、错误与背压

### 9.1 Bridge 结构校验与 conformance 校验

Rust bridge 对 backend 提供的每个统一 `BleEvent` 只检查：

1. bridge 是否处于`Active` phase；closing/closed时不交付。
2. 完整DTO中契约明确规定、但UniFFI类型系统无法表达的wire invariant是否合法；caller-owned ID使用完整`u64`值域，不额外禁止零值。
3. 通过`EventIngressState.inner` mutex原子完成phase检查并直接串行尝试交付。

`BleEvent` enum的variant/body合法性由Rust类型系统与generated lifting保证。没有平台或协议依据的bytes/string/collection长度不设置任意hard cap；确有协议上限的command输入仍在accepted前按对应契约校验。

Rust bridge不检查 command 是否 pending、哪个 scan/connection 是 current、state transition 是否允许，也不维护 backend key mapping。

共享 backend conformance tests 检查：

- accepted command 是否回显相同 caller-owned IDs。
- 每个accepted command是否至多作一次terminal push attempt；对scenario中到达completion point的operation是否恰好作一次attempt，并正确处理sink拒绝。
- immediate dispatch `Err` 是否严格不产生 event；已同步产生 event 的调用是否必定返回 `Ok(())`。
- advertisement/notification/passive disconnect 是否携带正确 session IDs。
- GATT opaque handle 是否只在声明的 connection/GATT session 中使用。
- close后backend是否停止emit，或其晚到callback是否因weak upgrade/closed phase被安全拒绝；`close()`返回后是否不存在活跃downstream callback。

运行时的 duplicate/orphan/stale/timeout 决策由 downstream state machine 使用显式 ID 完成。

### 9.2 Out-of-band diagnostics

v0.1 不定义 public `Diagnostic` event。invalid event shape/wire value、late callback after close、sink rejection 和 backend contract violation 都不属于 BLE domain state，也没有可移植的 application handling 语义；它们通过 backend/bridge 的 structured tracing、test assertion 和 HIL telemetry 记录。这样也避免 ingress 或 sink 已失败时递归尝试通过同一 event stream 报告失败。

诊断可携带operation/command/session context，但core/assembly的foreign failure默认日志只使用固定`diagnostic`/`error_class`和受控context，不格式化任意foreign error、sink detail或panic payload。公开typed error/ingress result仍保留契约字段与原错误信息；日志脱敏不等于删减公开error或把它改成固定通用错误。contract violation在debug/test中应容易暴露，release不能因单个坏callback破坏进程安全。未来public diagnostic DTO需独立ABI评审。

### 9.3 背压

BackendGate 没有 queue，因此不实现 backpressure。直接调用链是 `backend -> Rust bridge -> downstream sink`：

- downstream sink 必须快速 dispatch，不能阻塞 Android callback、WinRT watcher 或 CoreBluetooth delegate。
- critical event是否使用可靠queue、notification是否允许drop、advertisement如何coalesce，全由downstream runtime决定。需要terminal不丢失的sink必须为terminal提供可靠接纳路径；BackendGate不提供delivery guarantee。
- downstream返回`Err`只拒绝当前attempt。bridge返回`DownstreamFailed`；backend不重试、不把它变成BLE failure、不停止其他event，仍完成本地terminal/correlation cleanup并继续push，直到看到`Closed`。
- downstream queue应有明确容量/try-send/overflow telemetry；这些配置不是BackendGate API。sink delivery failure只能由backend structured log记录，不能通过同一sink递归发送替代 `BleEvent`。
- 如果sink阻塞，平台callback会被阻塞；这是contract violation，可由测试sink注入延迟检测。
- 如果未来需要标准 queue helper，作为独立 optional adapter/helper 提供，不进入 `bleng-core`。

### 9.4 Panic 与 native exception

- Rust FFI导出边界不得让panic穿过FFI；Kotlin/Swift exception/error同样不得越过UniFFI boundary。
- 平台调用在 command 被接受前出现的异常或错误 转换为同步 `Err(CommandDispatchError)`，不得为该 `CommandId` emit event。
- command已被接受后，平台调用或callback completion中发生的exception/error转换为event `CommandCompleted { error: Some(error) }`；若此前已经发出domain event，也必须保持method返回`Ok(())`。
- backend callback数据转换失败时：若对应accepted command，产生terminal `CommandCompleted { error: Some(error) }`；若是passive callback且能映射到具体domain failure，在对应domain event的显式result-like data enum中发送`Failed { error }`；无法归入具体domain但仍能安全构造诊断时发送`BackendError { error }`。无法安全构造wire-valid event时只记录out-of-band structured diagnostic，不发送伪造payload。
- downstream 返回 `Err(EventSinkError)`、sink panic 或 mutex poison 均映射为`DownstreamFailed { message }`。当前attempt被消费且不得重试；backend继续后续event并正常清理correlation，只有`Closed`才停止push。Rust sink panic 是 contract violation，只在 `downstream.on_event(event)` 最窄边界使用 `catch_unwind`。默认trace只记录固定分类，区分普通rejection、unexpected callback与panic，不打印任意foreign文本或panic payload；公开typed error和ingress message保留其契约数据，Rust panic则使用固定containment message。不得把日志脱敏混同为公开错误替换，不得poison ingress mutex、越过ABI或伪装成`Delivered`。

---

## 10. 仓库、文件与模块组织

本节是当前已批准并正在实施的仓库 ownership map。目录位置表达依赖方向和发布责任，而不是按编程语言机械分组；尚未启动的 Phase 只保留规划位置，不创建空壳。任何 production 模块和长期测试都不得依赖 `spikes/`，规范性结构变化必须先更新本 Plan。

### 10.1 计划目录

| 目录 | 归属 |
|---|---|
| `crates/` | `bleng-core`、`bleng-backend-kit`、`bleng`、`bleng-ffi`、`bleng-wire`、`bleng-server`，职责按 §2 |
| `backends/` | `apple`、`android`、`in-memory`，与上述六个 crate 均 `publish = false` |
| `integrations/` | `react-native-bleng`、`tauri-plugin-bleng`、`flutter-bleng` 拥有各自包、生成接线、宿主适配及包内测试 |
| `frontends/` | `dashboard` 等共享前端与 `scene-contract`，可消费包，不反向依赖示例或测试宿主 |
| `examples/` | 可运行样例与桌面 CLI/daemon，不作为发布包或自动化测试宿主 |
| `testkits/` | `bleng-testkit` 仅经 dev-dependencies 使用，只依赖 `crates/`、`backends/in-memory` 和 `testkits/` |
| `tests/` | `conformance`、`consumers`、`peripherals`、`scenes` 分别负责共享验证、独立宿主、测试外设和场景资产 |
| `tools/` | 构建、验证与测试编排；`api-snapshots/` 保存评审过的 API 基线 |

### 10.2 Production、平台与测试模块边界

按 [分层断言](../tools/tests/test_layering.py) 保持单向依赖。任何包层不得依赖 `tests/`，集成不得依赖样例或宿主；`examples/` 与 `tests/consumers/` 互不依赖。测试宿主经包边界调用，不能另建 backend、FFI 镜像或框架协议。共享模型从 `bleng-core`、`bleng-wire` 分别生成；不手写平行 schema、符号锚点或第二份场景注册表。

- `docs/research/` 保存证据与建议，`docs/testing/` 保存会随 runner、fixture、provider 和报告格式演进的执行指南，`docs/platform-api-reference/` 保存生成的官方证据；三者都不形成第二份 Plan。

### 10.3 依赖与工具 ownership

- Cargo 管理 workspace、feature 和 `Cargo.lock`，独立消费者可以自有锁文件。Pixi 管工具环境，Just 组织任务，前端依赖由对应 manifest/lock 管理。`bleng-ffi` 统一生产镜像与生成输入，生成物必须与同一 candidate 锁步。
- Gradle Wrapper 管理 Android build graph，由 Just 调用；版本、distribution hash、集中仓库、dependency verification/lock和国内镜像策略在Phase 4固定。Android SDK/NDK bootstrap 使用显式配置的工具根目录，显式检查所需版本并按用户主动调用安装；普通 build/test 不静默安装 SDK/NDK 或接受 license。
- 不维护 Windows desktop Swift lane 或 Windows 管理的 Swift 工具链。SwiftPM/Xcode 管理 Apple 构建与打包。[GitHub 托管的 macOS CI](../.github/workflows/ci.yml) 运行 Apple 后端单测、桌面链接检查、Dashboard 和 Tauri 检查及离线压力测试。CI 与发布工作流均在 `macos-latest` 上用 `apple-ci` 环境构建、审计、校验无签名 Apple 包，并对打包后的 SwiftPM 工程执行 iOS Simulator 与 macOS 无签名构建。
- 目标 OS 提供 WinRT、Android Bluetooth Framework、CoreBluetooth、BlueZ/D-Bus 等 BLE service/runtime；项目 `doctor` recipe 只检查环境。

### 10.4 Recipe 与执行文档边界

所有项目入口统一经 Pixi 调用：

```text
pixi run just <recipe>
```

- 无硬件测试、共享conformance和active nRF HIL通过对应模块的显式recipe执行；归档Android/BLESS只保留显式兼容入口，不进入默认测试。具体CI lane、runner、provider command、case和报告路径归[`docs/testing/README.md`](../docs/testing/README.md)演进。

---

## 11. 平台实现约束

### 11.1 Windows / `windows-rs`

WinRT backend、HIL 和消费者归档。§7 的兼容语义及[原平台约束](https://github.com/VIDLG/blengine/blob/5140c04f7b5342a44e3d48c83dcff5b1cc3d5def/.plan/PLAN.md#L2726-L2745)只供历史对照；重新准入须独立评审。

### 11.2 Android / Rust + Java/JNI

`backends/android` 独占 BLE 逻辑。`BlengSeam.initialize(Context)` 建立 JVM 和 Context，不用 `ndk-context`。`BlengSeam.java` 只做机械转接，`CompanionDeviceService.java` 承接系统服务。RN/Flutter 由同一个 AAR 交付，Tauri 随插件装配同一 backend。

- 只保存 `applicationContext`，不泄漏 Activity。
- 使用 `BluetoothLeScanner` 和 `BluetoothGatt`；Framework API 由 `BlengSeam` 调用，Android 36 Java source/Javadocs 作为行为证据。
- `BlengSeam.connectGatt` 使用 `TRANSPORT_LE`，不传入 application Handler。Framework 回调经 `GattBridge` 和 JNI 交回 Rust，由 backend 校验连接身份并串行化 GATT I/O。
- 每个 connection 严格串行化 GATT read/write/descriptor operation，并保存最小 pending correlation；correlation至少包含caller `CommandId`、operation kind、target instance ID和backend-private generation，timeout/close后的late callback不得通过可复用boolean flag完成下一条operation。RSSI 至少限制同 connection 单 pending，避免 callback 无 request ID 无法关联。
- characteristic/descriptor write 优先使用返回 `BluetoothStatusCodes` 的新 API；旧 Android 版本使用 Boolean overload adapter，但统一成“immediate acceptance + callback completion”内部模型。
- `ScanCallback.onScanFailed`必须终结仍pending的start或产生被动`ScanStopped`，不能只更新local `scanning` bool；adapter/peripheral/GATT wrapper使用显式dispose与scoped opaque allocation，不使用address hash、raw pointer或process-lifetime native cache作为public handle。
- notification enable/disable 按 7.1 的 local routing + CCCD 两阶段组合，显式区分 notification/indication。Android 在每条连接上独立跟踪[延迟注销](../backends/android/src/io.rs)。若失效或回滚发生在 JNI 提交返回前，由提交方返回后执行本地注销，Binder 回调不等待。该连接的清理全部完成前不得推进下一次原生 I/O 或重新注册，其他连接独立推进。清理票据核对 client、实例和代次，整批共用有界看门狗。
- Android 12+ `BLUETOOTH_SCAN`与旧版本location/scan要求映射到`scan_authorization`，`BLUETOOTH_CONNECT`映射到`connection_authorization`；准确minSdk与API 33 compatibility wrapper在Phase 4固定。
- `BluetoothGattCallback` 只做 native object lookup、最小 correlation、DTO 转换和事件 push，不运行上层业务。
- dispose先解除scanner/GATT callback owner并invalidate pending correlation，再调用`BluetoothGatt.close()`、停止scanner callback并释放Handler/执行scope；所有路径幂等，Android没有close completion event。
- 复用 Windows 已固定的 command/event/conformance 语义。

Android执行层、emulator定位、真机HIL和报告方式由[`docs/testing/README.md`](../docs/testing/README.md)及Phase 4创建的Android测试文档维护。Plan只固定：emulator不能作为真实BLE/RF验收；第15节要求的Android真机必须通过真实RF连接managed peripheral，BLE数据面不得由ADB或控制面伪造。

**2026-10-25用户批准的验收范围调整：** 当前只有一台Android真机，移除“两档Android API真机”和多版本matrix的当前v0.1强制门槛，不要求添置第二台设备，也不因此阻塞推进。使用现有Android真机完成适用的runtime、artifact consumer、native HIL与RF gate，逐次记录型号、系统/API、产物和session；跨Android版本/OEM兼容性保持未验证，不标为通过，也不将此调整解释为仅支持API 36或取消旧API兼容实现。未来有设备及明确需求时再独立评审扩展覆盖，不自动恢复为发布门槛。

### 11.3 iOS/macOS / Rust + CoreBluetooth

`backends/apple` 经 `objc2` 直接调用 CoreBluetooth，不设 Swift backend 或 UniFFI handoff。只有 `UIBackgroundModes` 声明 `bluetooth-central` 时才用 bundle id 请求状态恢复；请求不保证系统恢复。macOS、iOS 共享实现，按系统版本、权限、后台行为与签名分别取证。

- `AppleBackend` 为 CoreBluetooth delegate 创建专用 serial queue，状态锁保护原生对象与回调身份。系统蓝牙恢复后，若仍有隔离中的外设且无活动连接、扫描或待恢复资源，backend 可尝试在同一 owner 内更换 `CBCentralManager` 与 delegate。旧管理器仍被持有时保留隔离。重新获取外设后须显式连接、发现和订阅。见[管理器专项与限制](../docs/testing/reports/2026-12/2026-12-13-apple-manager-recovery.md)。
- initialize 以首次 `centralManagerDidUpdateState` 作为初始 snapshot 证据；`PoweredOff`或authorization未允许仍可完成initialize，不等于`PoweredOn`且两个authorization均为`Authorized | NotRequired`。
- scan start/stop 没有 native completion，使用 7.1 定义的 backend-local completion；connect/cancel、GATT、with-response write、notification 和 RSSI 使用 delegate completion。
- without-response write 遵守 `canSendWriteWithoutResponse`/ready callback 背压，实际调用后只报告平台接受发送尝试。
- 使用 CoreBluetooth peripheral identity，不假设 MAC；service/characteristic/descriptor以native instance-backed opaque ID表示，不用UUID-keyed operation dictionary合并duplicate instance。
- CoreBluetooth 的 `didUpdateValueFor` 同时承载读取和通知，按 §7.1 处理冲突。成功停用或服务失效后，在此连接内按原生对象的弱身份隔离迟到值。重新发现可能分配新逻辑 ID 并复用原对象，读取该对象仍返回 `InvalidState`。同 UUID 的新对象独立判断。允许再次启用通知，回调按当前确认的路由交付。平台未提供每条通知的发送代次。无法获得新对象时，应用可以显式重连并重新发现。
- authorization、state restoration 和 background mode 分阶段支持。
- CoreBluetooth 无整体 shutdown；dispose 在状态锁保护下先detach delegate/event delivery并invalidate correlation，再组合stop/cancel和child-to-parent ARC reference release，不生成command event。mapping/runtime tests必须覆盖delegate queue上的callback-first teardown、command/dispose并发和late callback；这里不要求也不允许`BleEventSink::on_event`同步重入同一个`BackendGate`，后续command必须由downstream交接到caller-owned queue/actor后发出。
- SwiftPM 交付同一个静态 `BlengFfiNative.xcframework`，覆盖 iOS 真机、iOS Simulator 和 macOS 12+（arm64、x86_64）。
- [Apple 验证指南](../docs/testing/apple.zh-CN.md)区分托管软件检查与本地设备门禁。开发签名、真机安装运行、真实 Mac 和 iOS 的 HIL/RF 仅在获授权的私有受管 Mac 上通过本地 Pixi + Just 和 Xcode 执行。使用指定设备、独立受管外设和新租约，分别核验证据。托管构建与模拟器结果不能替代真机验收。

### 11.4 Linux / `dbus-rs`

以下只约束将来经 Phase 6 单独评审的实现，不是当前开发或环境准备指令。

- 对接 BlueZ system bus。
- 使用 ObjectManager、Adapter1、Device1、GattService1、GattCharacteristic1。
- 扫描事件来自 `InterfacesAdded` / `PropertiesChanged`；`StartDiscovery/StopDiscovery` reply 只管理本 D-Bus client 的 discovery session，不要求全局 `Discovering` 必然出现边沿。
- `Connect` D-Bus reply 与 `ServicesResolved` 分层；GATT discovery 通过 `ServicesResolved=true` 后枚举 object tree，不虚构 BlueZ discover method。每个BlueZ object path在一个backend ownership domain内只有一个owning wrapper，避免重复owner竞争或清除callback。
- read/write/notify 以 D-Bus method reply/error 作为 operation result；成功read也可能引发与notification共用的`Value.PropertiesChanged`，该signal不用于read/write command correlation。同一characteristic的read与enable/active/disable-in-flight subscription按7.1在accepted前互斥并返回`InvalidState`，不得用pending read或下一条property change分类source。pending D-Bus call timeout/cancel后先cancel或invalidate其correlation，再释放completion context；late reply或property change不得完成新command。
- BlueZ 只有 inquiry/advertising RSSI：read-RSSI 以 `NotSupported` 拒绝；没有全局 shutdown，不通过 `Powered=false` 关闭系统 adapter。
- Linux 集成方提供/选择 D-Bus connection driver、poll loop 或 worker；`bleng-core` 不创建线程。trait method 只投递任务并立即返回。
- 区分 BlueZ daemon、D-Bus permission、adapter capability、transport 和 BLE protocol error。
- adapter 必须可显式配置；只有恰好一个可用 adapter 时才允许 `OnlyAvailable` convenience selection。
- 不依赖 BlueZ enumeration order，也不把 `hci0` 当成跨重启稳定 identity。
- backend session 启动时解析 adapter selector 并固定本次 lifecycle 使用的 BlueZ object path。
- adapter 消失、BlueZ daemon restart 或 object path 失效时，发出标准 adapter/command failure event；不静默切换到另一 controller。
- BlueZ `StartNotify`无法证明notification/indication mode时按capability和平台语义报告，不伪造区分；`Battery1`等convenience interface不默认合成为GATT database。
- Linux VM 原生构建 target 首选 `x86_64-unknown-linux-gnu`。
- Linux backend 必须依次通过 D-Bus mapping、scripted object-manager、real BlueZ integration 和 Phase 6 评审确定的独立 controller/Peripheral HIL；双 controller 仅在所选拓扑需要时作为前置。

### 11.5 平台测试环境边界

开发与实机控制环境为 macOS。真实 Mac、iPhone、Android 手机各自作为 Central，被测设备和 standalone nRF52840 Peripheral 必须独立；桌面 Windows/Linux 无限期延后，不安装 target 或创建默认 lane。旧 BLESS、QEMU、Android Peripheral、独立 RN macOS 均不在维护矩阵。

不存在能跨Android/iOS/desktop可信覆盖真实controller、平台BLE stack、权限与RF的通用模拟器；确定性行为由`FakeBackend`/共享conformance覆盖，真实验收由各平台DUT连接独立的项目Peripheral完成。当前默认使用standalone nRF；归档Android/BLESS仅作具名历史证据或显式兼容验证，不替代nRF当前candidate gate。Windows QEMU/BLESS控制路径保留但不作为默认provider；任何重新提升为必需gate的决定须单独评审。同一controller不得同时担当Central DUT与Peripheral，RF前必须独占资源并完成fixture preflight。模拟器和设备农场的执行策略见[`docs/testing/README.md`](../docs/testing/README.md)，不替代真实RF。

---

## 12. FFI 与生命周期

### 12.1 装配

[生产边界](../docs/research/cross-cutting/backend-ffi-seams.md)：Rust 通过 `Bleng::open` 接受 `Arc<dyn BleBackend>`。唯一外语镜像 `bleng-ffi` 严格导出两个 UniFFI 组件：`bleng_core` 仅在 `ffi` 下提供纯值 DTO，`bleng_ffi` 提供 `Central` 和 owner 作用域内的能力视图。`BackendGate`、backend、sink、ingress 不是外语 trait 或 JS 入口。

移动宿主通过 `Central::owner_id()` 和 hold/retire 机制在引擎销毁时保留并退役正确的 owner；多槽隔离，禁止裸指针转换。生命周期保留不能充当事件路由。Flutter 以 Dart FFI 绑定接入，iOS 和 macOS 发布包通过 SwiftPM 静态链接同一 XCFramework，均用生成的 `CBlengFfiAnchor` 保留符号。`libbleng_ffi.dylib` 仅供显式指定的独立测试使用。生产路径由 Rust 统一执行准入、资源清理和失败投影规则。适配器可校验传输输入（如类型、编码、窗口句柄），不得据此绕过或改写这些规则。

### 12.2 所有权

- `BackendGate`强持有backend trait object、constructor-cached`BackendCapabilities`和唯一的`Arc<EventIngressState>` owner。
- `EventIngressState`强持有downstream `Arc<dyn BleEventSink>`；它是 Rust 实现，不经过 Swift/Kotlin foreign proxy，并与phase和bind-push违约标记一起由ingress mutex保护，直到close在该mutex下切换`Closed`并将sink `take()`。
- backend retain `Arc<BackendEventIngressHandle>`；handle只持有`Weak<EventIngressState>`，不反向延长BackendGate/downstream生命周期。handle是同进程可信backend的capability object，不是认证、sandbox或不受信任plugin隔离边界；BackendGate v0.1只接受同进程可信backend。
- 一个backend对象只能绑定一个BackendGate。v0.1不承诺同一进程中多个backend安全共享同一physical adapter；platform backend factory必须串行化/拒绝冲突生命周期，默认第二个active owner返回`BackendError::ResourceBusy { detail }`。若未来支持共享，process-scoped coordinator、scan/connection/notification仲裁和dispose引用计数必须在core之外单独评审。OS其他进程造成的共享及BlueZ设备级`Disconnect()`副作用无法由BackendGate隔离，需平台文档明确提示。
- `dispose/close`通过exclusive command/close gate阻止新发令，在ingress mutex下排空callback、切换phase为`Closed`并释放sink，然后调用backend local dispose并释放backend/retained-handle ownership；它不等待或生成BLE command completion，但`BackendGate::dispose()`本身同步等待必要的并发cleanup/backend cleanup完成后返回，`Bleng::shutdown()`以async形式隔离并等待该完成语义。
- 由于 sink 禁止同步重入同一个 BackendGate，close 等待 delivery mutex 不会形成合法路径上的自锁。
- close后platform callback仍可能短暂到达；closed phase或weak upgrade failure必须使其返回`Closed`，不访问已释放sink。

### 12.3 线程安全

- `BackendGate`、`BleBackend`、`BleEventSink` 与 ingress 在 Rust 边界满足 `Send + Sync`，内部同步不向外暴露锁。平台对象的线程亲和性由 backend 维护。

- 不采用 `single_threaded` 逃避线程安全，除非平台强约束且有验证。
- backend trait implementation 在调用方进入 BackendGate command 的线程被同步调用；BackendGate 不指定或创建调用线程。
- `BackendEventIngressHandle::push(event)`可以从WinRT callback、JVM callback、DispatchQueue和D-Bus callback context调用；handle在同一线程upgrade `Weak`并进入per-BackendGate state。
- downstream sink 接受同一 callback context 的同步调用，并负责立即 dispatch；同一 BackendGate 的 delivery 由 backend/bridge contract 串行化。

### 12.4 FFI 数据约束

- 只跨 FFI 传 primitives、String、Vec、Option、data record 和受支持 enum。
- 不跨 FFI 传借用、native pointer、Mutex guard 或 Rust lifetime。
- UUID wire shape初版使用规范字符串；只有Stable UniFFI custom type mapping在Kotlin/Swift均通过generated API snapshot与runtime consumer后，才可映射为native UUID。
- bytes使用`Vec<u8>`/native byte array。一次`WriteCharacteristicCommand`对应一次native characteristic write；BackendGate/backend不做隐式应用层分片、重组或long-write业务协议。超过公共wire hard limit在accepted前返回`InvalidRequest`；wire合法但超过当前connection/platform有效write limit，在accepted后terminal `Gatt/Protocol` failure。
- native callback中的borrowed buffer、`NSData`、JNA/JNI byte array、WinRT buffer或D-Bus message view必须在其native frame/lifetime结束前复制或移动为owned payload，再跨线程、排队或调用Rust ingress；禁止以original length描述已截断的fixed buffer。payload ownership、边界长度与callback返回后的可读性必须有跨语言runtime test。
- ATT attribute上限、negotiated MTU和with/without-response有效write length是不同概念。`MtuCommand`只查询/请示链接参数：`request: None`不触发原生协商，`Some(mtu)`在平台支持时才协商，回执`MtuInfo`的三字段都可缺失且不得以`0`代替未知；它不改变`WriteCharacteristicCommand`的wire hard guard。descriptor write恒为with-response（执行 descriptor 在链路上没有 write type），与 characteristic 的 with-response write 共用同一 ATT attribute 上限约束。实现阶段必须按operation固定bytes/string/collection/GATT-tree hard guard常量和boundary tests，避免超大FFI allocation，但这些guard不能被描述成negotiated MTU。
- native pointer、WinRT object、Android object/address policy、CoreBluetooth object和BlueZ object path留在backend private map；公共边界只传typed opaque ID。默认structured tracing不得记录raw device address、object path、完整advertisement/GATT payload或任意foreign错误文本；使用固定分类和受控context。公开typed error仍保留契约要求的detail/message/platform details，不以默认日志策略截断或替换；错误生产方不得填入secret，原始业务bytes只交付显式downstream。
- 按 [D1–D9 已签决定](../docs/research/abi-freeze/abi-freeze-review-packet.md) 区分开发期与冻结后。D8 允许开发期 0.x 破坏性变更并重建，不承诺旧产物兼容。Rust、平台 backend、生成绑定、生成器和 runtime 必须锁步，不混装；`contract_version` 不能使不兼容的二进制安全。冻结后破坏性变更须重新打开 ABI 评审并按版本策略发布。字段形状和封闭类型受审，错误 `code` 只追加，`message` 仅用于展示。
- 每个平台package recipe必须断言artifact中的expected native library/architecture或ABI目录、contract ABI major、generator/runtime revision和manifest，拒绝missing/duplicate native entry与重复symbol/library；解包检查之后仍必须由artifact-only clean consumer实际运行backend assembly、一次callback ingress和显式close，不能以文件存在代替可消费性。

### 12.5 FFI runtime 与最终 artifact 验证

同一最终候选要分别验证 Rust 装配、真实语言边界和独立包消费。退役的外语 backend/sink 与原生 SDK 测试宿主不再是构建指令。曾由这些宿主覆盖的义务须逐项映射到现行路径；缺少等价证据或适用性未决时保持未关闭，不能凭宿主删除判通过。

- capabilities成功、typed/undeclared failure、invalid `contract_version`/metadata，以及只查询一次并在bind前校验；
- inert backend的一次性bind、bind期间零push、成功retain唯一handle、typed/undeclared bind failure、repeated bind，以及“先retain再返回error”的对抗路径；
- rollback先close/drain再best-effort dispose，cleanup failure不覆盖原assembly error；
- handle只持`Weak<EventIngressState>`，native callback 完整到达 Rust sink 并经正式能力交付，并以BackendGate/state/sink/backend/handle/wrapper计数证明没有隐藏强环；
- backend `dispose()`在所有返回路径主动释放root ingress，即使caller另持有backend `Arc`；queued/in-flight closure只可暂存自己的handle并在close后收到`Closed`；
- command/close、push/close、root-release/queued-callback race，close drain、late callback与10,000次重复lifecycle；
- Rust sink 拒绝、mutex poison 恢复和 panic containment，独立 trace 与 `DownstreamFailed`；真实语言边界另验未声明异常和失败传播；
- Rust 侧完整 `BleEvent`、`Option<BleEventError>`、`ScanStopResult`、`ConnectionStateResult`、`NotificationState`，以及实际导出的 DTO、错误、typed handle、ID、bytes 的生成与 runtime 往返；
- foreign callback frame结束后的payload ownership、绝对throughput、payload/tail/close latency、package size和artifact-only packaging。

任一crash、UAF、double free、永久死锁、stale-event误投、handle/reference泄漏，未声明native exception或Rust panic穿越ABI/伪装为成功，invalid contract metadata被接受，bind failure暴露半成品BackendGate，backend dispose后仍拥有root ingress，close后仍接纳callback，cleanup/final-free执行多次，完整data enum/error无法无歧义生成，或production-image FFI runtime/production artifact-only consumer无法从声明的production产物构建运行，均阻塞production ABI。

[六份快照](../api-snapshots/)覆盖 `bleng-core-{rust,kotlin,swift}.txt` 与 `bleng-{rust,kotlin,swift}.txt`。`binding::snapshot-check`、`binding::freeze-inventory-check`、`binding::api-parity`、ubrn 与 Flutter 生成校验各管不同漂移。只有刻意评审、全部消费者编译并记录报告的公开变更才能随变更更新快照；禁止为消除红灯直接 `snapshot-update`。

---

## 13. 测试与 spike 执行边界

按 [测试分层](../docs/research/cross-cutting/testing-layer-responsibilities.md)、[测试资产](../tests/README.md) 和 [消费者归属](../tests/consumers/README.md) 组织证据：

| 层 | 验证内容 | 不可替代 |
|---|---|---|
| Rust 白盒 | 同级 `*_tests.rs` 或 `src/tests/`，模块底部用 `#[cfg(test)]` 和 `#[path]` 接入；私有竞态、状态转换、容量和清理 | 不给生产类型增加测试分支或公开私有状态 |
| 黑盒契约与跨模块 | `<crate>/tests/*.rs` 仅经公开 API、wire fixture、`bleng-testkit` / `FakeBackend`；共享 conformance 验证 §7 | 不能证明真实 OS 回调或 RF |
| 平台与外语 | mapping、scripted、模拟器、线程、生命周期、生成物、ABI 和异常 | 静态构建不能代替运行时 |
| 包与宿主 | 独立 clean consumer。`packaged` 只安装 RN 与 Tauri guest 两个 npm tarball，验证类型和运行。RN、Flutter、Tauri 各有正式工作台，桌面浏览器另验 daemon | guest 冒烟不覆盖 Rust 插件。示例、源码直连或一个框架的通过不能代替其他包 |
| 实机与压力 | 按平台、candidate、宿主、设备、固件、场景、资源归零和清理证据分别判定；长期 stress 按 §14 后置 | 单次 smoke、离线模型或跳过不能关闭 RF、恢复或长稳门禁 |

**场景归属。** [移动场景指南](../docs/testing/mobile-scene-lanes.md)：`tools.rf` 统一 `scene` / `sequence` / `probe`，按 `rn`、`flutter`、`tauri` 和 `ios`、`android` 分别驱动进程内场景（`--fixture-backend native` 为唯一活跃后端）。`frontends/scene-contract/` 与 `tools/rf/plans.py` 共享契约和计划，`tests/scenes/spec/{handoffs,receipts}.json` 保存跨语言数据，`tests/scenes/*.json` 保存静态 dashboard 计划，`tools/scenes/` 提供纯校验和目录。Layer 1 纯 Rust 直连射频框架（`tests/rf-rust`、`just test::rf-rust-apple`）覆盖 macOS CoreBluetooth 21 个实机协议/故障/恢复/双对端/看门狗场景；iOS 与 Android 序列共用单次安装、启动和租约，`python -m tools.rf.evidence` 联合离线核验 `session.json` 与逐场景 v2 `bundle.json`。完整 bundle 不自动改变 `host_gate_status=pending`。

**夹具职责。** [跨仓边界](../docs/research/peripheral/peripheral-provider-ownership.zh-CN.md)按资源划分。`nrfix` 已彻底纯 Rust 单轨化，统一维护规范全双工 COBS + CRC-32 协议（`crates/nrfix-protocol`）、`#![no_std]` 板端状态机（`embedded/nrfix-board`）、Embassy + TrouBLE DK 固件（`embedded/nrfix-dk`）、跨进程物理锁（`~/.cache/nrfix/resource-locks/`）、原生 Rust SDK/CLI（`crates/nrfix`：`ping`/`inspect`/`gatt`/`flash`/`verify-image`/`project-profile`/`dk inventory`）、`probe-rs` SWD 探针及唯一 PyO3 `abi3` Python 绑定（`bindings/python`）。Zephyr、BTP、AutoPTS、`socat` 与纯 Python `src/nrfix/` 均已正式退役。BLEngine 从 `tests/peripherals/wheels/<sha256>/` 固定受审 PyO3 wheel，维护冻结 Profile、测试宿主、场景协调（`NrfixGattController`）、[驱动编排](../tools/rf/driver.py)与[离线证据核验](../tools/rf/evidence.py)。每块板同时只允许一把物理锁和一条串口会话。发布包不依赖夹具源码。

**外设与安全。** 唯一活跃基线为运行纯 Rust/Embassy `nrfix-dk` 固件的 nRF52840 DK-A / DK-B（`dk_a` / `dk_b` 来自须排除出版本控制的本机配置 `blengine.local.toml`）。双设备须两块独立 DK。非阻塞 READ、response-write、managed CCCD fault、动态 GATT 变更、突发流与 LE 1M/2M PHY 控制均由 `FixtureController` 与 `nrfix gatt` 单轨承载，场景选择经评审的镜像清单并定义时序与判据。历史清点 `historical_inventory_only` 只证明旧封存文件完整性，旧成功记录不能计入新候选。

每次实机运行需当次明确授权、独占新租约、同一物理设备的前后置 `nrfix inspect` 空闲证明与 `image_sha256` / `profile_sha256` 核验。固定 App/进程、boot 和安装身份；漂移即拒绝，不接管未知会话。场景共用绝对 deadline，独立有界清理不得延长场景。分别保存主失败和清理失败，核验退出后 `mode == 0`、`active_connections == 0`、`active_fault_rules == 0`；身份或清理不明时隔离。进程死亡不证明资源归零。不得静默刷写、解锁、复位、切换 radio、关闭未知 App 或终止外部 ADB；破坏性操作须另行明确范围和新租约，签名、钥匙串及系统授权由人完成。

- 本 Plan 是架构、公共契约、backend obligation、阶段退出条件和 v0.1 验收的唯一规范性来源。[测试执行指南](../docs/testing/README.md) 及其平台/spike 文档只说明 fixture、runner、lane、provider、case 和报告如何执行；它们可随实施演进，但不得形成第二份 Plan 或削弱本 Plan。
- 测试必须先完成 contract/thin bridge、`FakeBackend`/共享 conformance、平台 mapping 与 scripted integration 等确定性层，再以 HIL 补充真实 OS、controller、driver、RF 和外设互操作证据。较高层不得替代较低层对失败、重复、乱序、stale、orphan 和 lifecycle race 的覆盖。
- HIL 使用独占资源且默认不阻塞普通 PR；普通 PR 必须通过其适用的无硬件确定性层。达到各阶段退出条件或 release candidate/v0.1 验收时，本 Plan 要求的 HIL smoke、soak、真机和参考外设证据必须执行并保存；skip 或 infrastructure failure 不得记为通过。
- 任何真实 BLE Peripheral/RF 测试开始前，须说明 DUT、fixture 配置、预计时长和独占资源并等待用户确认就绪；不得静默启动或把未准备 fixture 记作 DUT 失败。经 Pixi/Just 显式启动的 RF lane 在场景前须 preflight 广播、GATT shape 与设备独占。历史 LightBlue 人工 smoke 和 Android 开发 Peripheral 仅按实际执行的 provider/candidate 记证据，不替代当前 standalone nRF 或故障/soak gate。
- 每次 spike/HIL 结果先保留原始日志、生成 API、计数器、环境身份与结构化报告，再将 durable 结论写入 `docs/research/`，明确区分 verified、inferred 与 unresolved。只有涉及规范性 contract、gate、表示、依赖或迁移条件的结果，才通过明确 Review 提升回本 Plan。

---

## 14. 实施路线图

### 当前工作顺序与人工 review 边界（2026-10-25 用户批准）

- **人工主控范围是 `crates/bleng-core` 与 `crates/bleng`。** 不得为方便外围测试而擅自改动这两个 crate 的契约、调度或业务语义。用户进一步明确 review 前置条件为既定功能与测试收敛：先按已批准需求逐项核对核心实现、确定性测试和必要的外语/平台接线证据；确认缺项后先写能复现缺口的失败测试，再补最小实现、跑相关回归。未决 public API/行为决策仍须显式评审，不由测试便利性暗中决定，也不自动建立 public RN package 或扩大产品范围。
- **外围工程收口、功能/测试收敛、核心人工 review、最终发布验收是四个不同节点。** 外围具备清晰边界、可靠日常入口、可定位失败的确定性/native 测试、artifact 隔离及适用最小平台 smoke，只完成第一节点。交付人工 review 前，应将已批准功能逐项映射到实现与有意义的测试，补齐影响这些功能的已知实现/测试缺项及必要平台验证；不得仅凭测试总数、接口存在、构建成功或 low-level RN RF 通过宣称 Bleng 功能齐全。缺少实现、缺少测试、平台未验证与已测失败必须分开；无法消除的平台限制需显式交用户决定，不默认为通过或接受。目标是让用户集中 review 功能收敛的候选，避免因已知功能遗漏反复修改和重审；不是承诺审核后零缺陷。ABI freeze、审核后的最终同候选发布闭环、长稳与未承诺功能不因这一前置条件提前执行。必要设备权限/签名人工设置仍独立，不能为绕过它而隐式授权或伪造通过。
- **长期压力后置。** 先完成外围测试基础及已批准 BackendGate/Bleng 功能与对应测试闭环，再由用户 review/打磨核心；项目整体功能和人工 review 收敛、release-shaped candidate 稳定后，再评审长扫描、高频 notification、反复重连的负载、持续时间、资源观察和失败判据，并执行 Phase 5 适用 stress。当前不新建长时间 soak 框架、不临时增加固定小时数、不将长期压力作为开始 Bleng review 的前置条件。已有 bounded lifecycle、watchdog、close/退役安全回归继续维护；后置不是将未执行压力标为通过或删除发布前要求。
- **按改动选测，不把所有入口串行当日常门槛。** RN Jest 以维护中的统一 discovery 为总入口，具名脚本为定向子集；`test::tools` 是 `test::tools-fixture` 的子集，按责任二选一。日常 backend 检查优先使用现有 staged bindings 的局部回归/增量构建；干净 candidate 重建与最终适用验收另行显式执行。full-suite 已覆盖的 baseline/watchdog/RecoveryTen 不再默认额外全跑 standalone；REJECT、engine reload、permission/radio、multi-DK 保持各自独立语义与显式准入。
- **native smoke 验证独立调用路径，而不是复制 RN 场景库。** Android 与 Apple 各自验证正式平台装配、回调和最小真实 BLE smoke，原生验证与框架集成分别取证。复杂故障组合优先由确定性测试与已有具名 RF gate 验证，不为目录对称新增 App、第二 native image 或通用 runner。跨平台/非 RF/物理证据不能互相冒充，硬件验证仍须 lease、live receipt 和显式设备身份。

### Phase 0–2：历史基线

Phase 0 工具链与 FFI 机制选择、Phase 1 平台无关薄契约和 Phase 2 Windows backend 已完成其历史阶段。保留共享契约与回归，不恢复 Windows-first 的构建顺序、外语 backend 或旧外设矩阵。

### Phase 3：统一 Apple backend，macOS先行随后iOS

按 §11.3 及 [Apple 指南](../docs/testing/apple.md) 验证真实 CoreBluetooth、串行交付、扫描与多连接、精确对象与 generation 关联、GATT FIFO、取消、watchdog、断连和 dispose。模拟器覆盖不外推到真机；Apple 各目标必须分别保留系统、签名、产物和回调证据。

退出条件：

- 同一 `bleng-backend-apple` crate同时构建macOS和iOS；平台差异仅限availability、entitlement/permission、application lifecycle、background/restoration与构建签名边界，不复制command/correlation/GATT状态机。
- CoreBluetooth backend不修改核心领域语义即可通过Apple shared conformance、mapping、scripted、simulator与要求的macOS/iOS真实设备HIL验证。
- iOS 与 macOS 分别只使用同一批 staged Apple candidate 完成独立 clean consumer 构建与运行，验证适用 slice、SwiftPM、符号、装配、回调和关闭。任一缺口阻塞对应产物进入 Phase 5，按 §12.5 处理已退役宿主。
- Stable UniFFI Swift lifecycle、ARC、queue、exception、close与packaging blocker全部关闭；Apple native macOS/iOS HIL与active nRF provider证据按适用退出要求独立取得。Tauri 样例单独验收；RN 也不替代Apple backend gate。

### Phase 4：Android backend

按 §11.2 从 JVM/Android 确定性测试、模拟器和 AAR 校验进入独立真机 HIL。验证权限与 adapter、scan failure、连接、串行 GATT、notification/indication 失败原子性、connected RSSI、取消与清理。debug 与 release/minified 产物核验 ABI 目录、ELF、JNI、R8 保留规则、依赖、装载与符号唯一性。RN、Flutter、Tauri 的宿主证据分开记录。


退出条件：

- Android 不修改核心领域语义即可完成 v0.1 闭环。
- JVM/ART thread、lifetime、exception 和 close 验证通过。
- 独立 Gradle consumer 仅以 staged production AAR 和声明依赖完成装配、回调、关闭与资源验证，不得依赖源码树、`project(...)` 或未打包本地产物。原宿主退役后的证据按 §12.5 核对。
- 第15节要求的Android真机HIL已执行并保存可追踪证据。
- Apple + Android maintained ABI candidate已具备Phase 5审计条件，但在Phase 5退出前不冻结production ABI；Windows归档实现不再是前置条件。

### Phase 5：Apple + Android v0.1

工作：

- 对齐 timeout、stop、disconnect、notification 和 close。
- 完善 capability matrix、structured tracing 和平台差异文档。
- 在整体功能、人工 review 与 release-shaped candidate 收敛后，执行长扫描、高频 notification 和反复重连 stress；当前外围收口与开始 Bleng review 不以长期压力为前置条件，具体顺序见本章当前工作边界。
- 审计 panic、native exception、队列溢出和内存所有权。
- 验证并执行12.4的lockstep semver/ABI策略和完整consumer packaging，不允许core/generated backend混装。
- Phase 5冻结由Apple与Android共同退出条件决定。Phase 3 Apple和Phase 4 Android工作基于未冻结candidate，冻结前必须对受最终contract/artifact影响的适用gate重跑，不能把早期通过直接继承到冻结candidate。

退出条件：

- 第15节全部适用的Apple/Android验收项通过；硬件skip、infrastructure failure或未执行项不得记为通过。Windows历史报告不再作为当前退出条件。
- 对同一 release-shaped candidate 按 [冻结准备清单](../docs/research/abi-freeze/abi-freeze-readiness.md) 和 [闭环手册](../docs/research/abi-freeze/abi-freeze-closed-loop-runbook.md) 核验评审、六份 API 快照、人工 inventory（含 D7）、用户文档与示例、绑定和跨框架对齐。记录源码、生成器、运行时、JS bundle、AAR、Apple 二进制、宿主及设备指纹。受影响输入变化须重取证。
- §12.5 的完整适用 runtime、package、独立 clean consumer、macOS/iOS 与 Android ART、native HIL/RF 证据齐备；拒绝版本和产物混装，未关闭的 production blocker 为零。iOS 与 Android 的正式 managed sequence 须分别核验。框架交付仍需各自平台证据，不互相代替，也不把桌面验收并入移动冻结。
- panic/native exception containment、failure-atomic assembly、close drain、10,000次lifecycle、长扫描、高频notification、反复重连和第15节适用HIL/stress报告均可追踪。此项是最终发布/冻结门槛，不是外围工程可 review 或开始 Bleng 人工 review 的门槛；长期 stress 按本章批准顺序后置，不将延期重标为通过。
- 仅在以上条件全部满足后冻结Apple + Android v0.1 production ABI、发布candidate并进入移动端 release 流程。


### Phase 6：Linux

**延后，非默认后续任务。** 仅在 Phase 5 后另行评审准入。下列是届时的约束，不提前建设 Linux Central、VM、工具链或 recipe，不把 hosted pure-core 检查当作平台验证。


工作：

- 实现BlueZ system D-Bus backend，并接入集成方选择的D-Bus driver/poll loop/worker，保持fire-and-forget command dispatch；一个object path只有一个owning wrapper，pending call取消/失效后late reply不误关联，callback-first cleanup，且不默认合成`Battery1` GATT service；`bleng-core`不创建运行时。
- 实现显式 adapter selection；仅单 adapter 环境允许 convenience default。
- 以 `tests/consumers/linux` 的独立 Cargo console consumer 验证 staged Linux crate；不扩展归档的 Tauri example 到 Linux，RN Linux 宿主是否纳入按5.6.1另行评审。
- 完成guest-native build、共享conformance、D-Bus mapping、scripted ObjectManager、real BlueZ integration与真实独立Peripheral RF。Phase 6启动时评审Linux Central的controller隔离与nRF可用性；归档双VM/BLESS路径只是可选兼容复现，不预设为默认门槛。

退出条件：

- Linux backend 不修改核心领域语义即可完成 scan/connect/GATT/read/write/notify/disconnect 闭环。
- Linux 产物由 Pixi + Just 在目标 guest 可复现构建和运行。
- `tests/consumers/linux` 只使用 staged Linux/core crate candidate 构建运行，不依赖 workspace/path source 或 feature unification；失败阻塞 Linux artifact 发布；归档的 Tauri Linux target 不属于该 gate。
- 多 adapter 环境不会因 enumeration order 误用 controller。
- hardware HIL缺失时有明确skip/environment report；硬件具备后通过Phase 6评审确定的独立controller/Peripheral HIL，不把归档双VM拓扑当作默认必需条件。

### Phase 7：桌面端（macOS 优先；Windows/Linux 延后；2026-11-27 用户批准）

按 §5.7、[桌面指南](../docs/testing/desktop.md) 独立评审，不改变 Phase 3–5 顺序。真实 macOS controller 与 standalone DK 取证；窗口、浏览器和 CLI 分别验证，模拟器或 fake 不能替代。

退出条件：

- macOS 桌面宿主不修改核心语义即可完成 scan/connect/GATT/read/write/notify/disconnect 闭环。
- 一次性 CLI 与 `serve` 共用引擎与协议；独立消费验证不回指源码树。Tauri 插件可由多个宿主复用，验证权限、窗口 IPC、运行时和 RF。单例、TCC 归因和局部取消须分别验证。
- daemon 只绑 loopback、带 token/Origin 校验，不默认暴露到 LAN/公网；前端都不直接访问 BLE。
- 客户端断开后按 lease + grace 保留资源，grace 内可 reattach，grace 到期有界拆除；daemon 崩溃后客户端重新 scan/connect，不伪造续接。
- 无已知 callback/handle 泄漏；sleep/wake 与前后台事件不伪造 ID。
- Windows/Linux 桌面不在本阶段；各自 backend 重新纳入后单独评审。

### 后续 Consumer convenience：按产品需求启动


- adapter必须包装同一production BackendGate/command/event/DTO，不定义第二套协议；
- queue、executor、buffer、drop/backpressure与application lifecycle由adapter/调用方拥有，不进入`bleng-core`；
- 为正式发布的adapter补充API snapshot、exception/panic containment、callback线程、重入、close drain、late callback和artifact-only consumer；
- 若需要修改共享command/event/DTO、`BleBackend`或`BleEventSink`，按ABI reopening流程重新审计所有已发布平台。

详细架构约束以5.6为准；Rust consumer始终保留同一canonical定义的direct调用路径。

---

## 15. v0.1 验收标准

Apple（macOS/iOS分别）与Android须完成各自适用的真实BLE外设门槛；Windows历史实现不再属于当前 v0.1 验收门槛，Apple/Android具体退出条件另见Phase 3、Phase 4和Phase 5：

1. 初始化并通过`AdapterSnapshotChanged`报告adapter、scan authorization和connection authorization状态。
2. 扫描只emit满足6.6公共predicate的目标设备并持续收到更新；service any-of、跨category AND、name prefix和manufacturer ID由共享fixture验证，Apple/Android native HIL 至少各有一个组合filter case。
3. 停止扫描后不接受旧 session 结果。
4. 连接并发现 GATT database。
5. 完成 read 和两种 write 中平台支持的行为验证。
6. 开启 notification、收到数据并关闭 notification。
7. 主动断开并处理被动断连；验证成功是BackendGate logical connection lifecycle结束，不误承诺系统物理链路立即消失。pending connect场景必须覆盖：有明确取消证据时原connect terminal cancelled；无取消证据时（如历史Windows实现）disconnect可按logical语义成功，但不得伪造原connect cancelled，晚到结果保持原IDs且不能恢复为当前connection。
8. Android connected RSSI 成功；历史 Windows 的 read-RSSI `NotSupported` terminal failure 保留为兼容语义，不作为当前平台 gate；advertisement RSSI 不被冒充为 connected RSSI。
9. public command 的同步 `Result` 只表达是否接受/投递：immediate `Err` 后零 event，任一同步 event 后只能返回 `Ok(())`。
10. caller projection对已接纳terminal保持唯一outcome；到达completion point的backend operation必须且至多作一次terminal push attempt，sink拒绝时不重试并继续后续event。
11. 晚到旧连接/GATT event 不污染新状态。
12. 主动与被动 scan stop 可区分；无 stop command 的 abort/suspend 不伪造 `CommandId`。
13. 重复stop对同一已停止scan terminal succeeded且不重复`ScanStopped`；已移除connection的重复disconnect和已移除subscription的重复disable同步返回`InvalidState`且零event；重复 dispose 共享首次清理结果，只有首次成功才重复返回 `Ok(())`（§8.12）。
14. Apple与Android按Phase 3、Phase 4和Phase 5既有适用范围通过共享conformance scenario，符合Plan 7.1的统一成功语义，并按cross-platform research matrix验证各自completion evidence；Windows仅保留历史conformance与兼容语义，不要求当前candidate重跑。
15. 没有已知 use-after-free、double-free、引用环泄漏或锁死。
16. 至少一台现有 Android 真机通过 HIL smoke，并记录型号、系统/API、candidate 与真实 Peripheral 证据。多 Android 版本/API 真机 matrix 已按 §11.2 移出当前 v0.1 强制门槛；未验证版本不宣称兼容性已通过。Windows 仅保留历史证据，不新增当前验收要求。
17. Windows的nRF迁移、扫描/连接重复、故障恢复与资源归零RF待办随该lane归档，不再要求当前candidate执行；Phase 2 BLESS的10-cycle历史通过仍不得重标为nRF通过，QEMU/BLESS仅保留历史或显式兼容复现语义。当前Apple（macOS/iOS分别）与Android的适用RF门槛按本节开头及Phase 3、Phase 4和Phase 5既有退出条件执行，不从归档Windows待办新增测试要求。
18. Phase 2 Windows曾通过与BLESS/BlueZ实现独立的Android参考外设smoke；该结论保留原candidate/provider范围，不构成Phase 5同candidate通过。当前active nRF是独立硬件参考外设；如需另设跨GATT Server实现的强制交叉互操作gate，应在具备第二provider时独立评审，不能默默把归档Android/BLESS恢复为默认测试依赖。
19. Apple与Android的artifact-only clean consumers按Phase 3、Phase 4和Phase 5既有适用门槛，只使用同一批 staged/release candidate 构建运行，不依赖源码路径、Gradle project dependency、未打包本地产物或 workspace feature unification；Windows consumer已归档，仅保留历史证据与显式兼容复现，不属于当前packaging/freeze gate。


---

**桌面端（macOS 优先）是独立验收轨**，不计入本节 v0.1 移动端验收，也不改变 mobile ABI freeze 条件；桌面宿主形态（一次性 CLI / 本地 daemon / Tauri 插件共享同一 host core）与多客户端 lease/reconnect 语义详见 §5.7 与 Phase 7。

## 16. 主要风险

| 风险 | 处理方式 |
|---|---|
| 核心被设计成 Windows 专属模型 | pure Rust core + 低成本 hosted Linux portability CI + Android conformance；不提前建设 Linux backend |
| backend在command返回前同步callback导致死锁 | ingress不获取command/close gate；state ingress mutex串行delivery，downstream sink不同步重入BackendGate |
| 晚到 callback 污染调用方新状态 | event 回显 caller-owned scan/connection/GATT/subscription ID；调用方 projection 比较 ID 后忽略 |
| 高频事件或慢 downstream sink 阻塞平台 callback | sink contract 要求只做快速 dispatch；queue 容量、try-send、drop/coalesce 和 telemetry 由下游实现并测试 |
| Android GATT 并发不稳定 | 每connection严格串行operation queue；correlation包含command/operation/target/generation，late callback不能完成下一条operation |
| duplicate native wrapper竞争callback或被另一owner清理 | 同一backend/adapter ownership domain内一个native identity只有一个owning record；重建使旧correlation失效 |
| 平台身份差异 | backend生成session-scoped opaque`PeripheralId`/GATT handle并私有映射native object，不承诺MAC或跨重启稳定 |
| direct handle形成引用环或晚到callback访问已释放state | handle只持`Weak<EventIngressState>`；explicit close/drain、backend release、10,000次lifecycle与race tests |
| 工具链不可复现 | Pixi lock + Just 单入口 + doctor + CI |
| clean consumer 与源码树耦合导致假通过 | 独立manifest/lock/build graph，只消费staged artifact；package先断言native entry/ABI/revision/manifest/duplicate，再实际运行assembly、callback和close；禁止path/project dependency |
| RN/ubrn adapter演变成第二套BLE协议 | RN只做宿主边界装配与投递；BLE command/event继续走统一`BleBackend`、UniFFI与ingress，Bleng高层语义另行验证 |
| RN JS事件交接阻塞平台 callback | sink快速交接到有界队列，由RN宿主线程投递；独立验证overflow、reload/close和late callback |
| RN打包产生重复native image/symbol或生命周期泄漏 | 按5.6.1对每个平台独立验证同candidate最终app、artifact-only consumer、close/reload与single-image；历史Tauri报告不能代替 |
| Apple 只能在 macOS/Xcode 构建 | 托管 macOS 运行软件检查与无签名打包，私有受管 Mac 负责开发签名和本地真机、HIL/RF 门禁 |
| nRF52840角色混淆或固件与共享profile漂移 | standalone Peripheral与可选Windows QEMU HCI固件模式互斥并分别记录；active nRF gate按其BTP/profile/恢复/soak真实能力独立验收，不以BLESS等价与否替代已批准nRF迁移要求 |
| Linux Central 与测试Peripheral误用同一 controller | RF HIL 强制验证Central/Peripheral角色独立；若采用双controller拓扑须doctor校验两者，一个controller且没有外部Peripheral时明确skip |
| 多 adapter 枚举顺序变化导致角色交换 | 显式 selector + object path/address/USB topology 解析；每次 scenario 记录最终绑定 |
| 单 BlueZ daemon 管理双 adapter 不稳定 | 首选明确绑定；必要时切换双 VM、每 VM 单 controller 的隔离拓扑 |
| 单块DK被误用来证明双设备或多设备身份混淆 | 双设备RF至少需要两块独立standalone DK，各自显式选择probe serial/串口、独占BTP session并核验profile/广播identity及connection/GATT作用域；缺少第二块时标为未验证，不以两个service、logical profile、Dongle或历史手机Peripheral替代 |
| 只用单一Peripheral实现造成兼容性盲区 | 保留历史Android/BLESS互操作证据的原candidate范围；新增跨实现release gate须在第二provider具备时显式评审，不把archive旧结果重标为当前candidate通过 |

### 16.1 Platform native operation queue 与 Bleng admission 对齐计划（2026-10-10）

**状态：native Apple/Android queue 第一阶段与 Bleng 对齐实现已完成，端到端验证仍按阶段审查；本节不冻结新的 public ABI，也不改变 Phase 3 → Phase 4 → Phase 5 的平台顺序。** 本计划响应当前对 native BLE 基础设施的重构要求：Apple/Android platform 层已经建立 operation admission、per-connection FIFO、callback correlation、disconnect/dispose 和并发边界；`crates/bleng` 随后完成 `IoReservations` 存储迁移与同一 connection 的有界并发 admission，并保留 discovery、disconnect、subscription route 和 pre-dispatch handoff barrier。剩余工作是针对同一 candidate 完成跨层 deterministic、artifact、runtime/RF 验证，不把单层测试结果扩大解释为端到端通过。

#### 16.1.1 目标和非目标

目标：

1. 同一个 `Connection` 采用一个有界 native operation lane；read、write、CCCD/subscription transition、RSSI 和 discovery barrier 不绕过该 lane。
2. 不同 `Connection` 使用独立 lane，可以独立推进；backend 不人为建立全局 GATT operation queue。
3. scan 是 backend 级独立资源。scan 与 connect、已有连接的 GATT I/O、其他连接的 disconnect 可以并行，但同一 scan session 的 start/stop 仍按 scan lifecycle 排序。
4. disconnect 是 connection-level teardown/supersession：关闭该连接的新 operation admission，结算 active/queued operation，清除 callback route，并安全处理晚到 callback。
5. dispose 是 backend-level close barrier：关闭全局 admission，退休 scan 与所有 connection，重复调用共享一个最终 cleanup 结果。
6. 同步 command `Result` 只表示 dispatch 是否被 native backend 接受；callback/domain event 可以在 dispatch 方法返回前或返回后出现，但一个命令一旦已经产生 event，不得再从 native dispatch 返回普通 `Err`。
7. no-response write 的 public terminal 与 native queue slot release 分离：本地 submission 可以较早完成，但 native driver 仍须等待平台允许继续发送或完成其 flow-control 阶段。

非目标：

- 不强制保证 native 方法返回先于 callback event；这不能单独保证 `BackendGate` actor 先处理 dispatch result。
- 不在 backend trait 中引入 `async fn`、Rust `Future`、Tokio runtime 或新的跨平台 BLE wrapper。
- 不把 React Native library、RxAndroidBle 或其他高层 BLE engine 引入 production backend；它们只作为行为参考。
- `bleng` 不复制 native FIFO，而使用按 `CommandId` 索引的 `IoReservations` 保存独立 evidence；bounded admission 已实现，实际执行顺序仍由各平台 private native FIFO 决定。
- 不承诺多个连接在物理 RF 层面同时传输；只承诺 BackendGate 不对不同连接施加不必要的全局串行化。

#### 16.1.2 规范性并发矩阵

| 组合 | 同一资源 | 不同资源 | 规范策略 |
|---|---|---|---|
| `startScan` / `startScan` | 拒绝第二个 | — | 一个 backend 只有一个 active scan session |
| `startScan` / `stopScan` | 同一 scan lane 排序 | — | stop 不能绕过未完成的 start；旧 session 退休前不能开始新 session |
| scan / connect | 允许 | 允许 | 平台可能因 controller 资源失败，但 backend 不人为互斥 |
| scan / GATT I/O | 允许 | 允许 | scan 不属于某个 connection |
| scan / disconnect | 允许 | 允许 | 停止扫描不自动断开 connection |
| `connect(A)` / `connect(B)` | — | 允许 | 每个 connection 独立 lifecycle |
| `connect(A)` / `connect(A)` | 拒绝第二个 | — | 同一 peripheral 只有一个 active connection lifecycle |
| connect / GATT（同一 connection） | 排序 | — | GATT 仅在连接和 GATT session ready 后 admission |
| connect / disconnect（同一 connection） | disconnect supersede | — | disconnect 可终止 pending connect，不建立第二条独立 native lifecycle |
| GATT / GATT（同一 connection） | bounded FIFO | — | 一个 native callback owner，特征访问遵守 §7.1 |
| 设备清单查询 / 平台身份认领 | 各自最多 32 条活跃预留 | 按命令独立结算 | 超时或放弃等待不会提前释放原生责任 |
| 发现进行中 / 后续 RSSI 或 Android MTU 协商 | 有界排队 | 独立推进 | 发现持有原生槽位及看门狗。旧回调未排空时禁止新入队。反向顺序仍保留发现屏障 |
| MTU 快照或连接优先级回执 / 发现 | 已交接后可重叠 | 独立推进 | 保留调用方容量、交接及取消屏障 |
| GATT(A) / GATT(B) | — | 允许 | 独立 operation lane |
| GATT / disconnect（同一 connection） | disconnect supersede | — | active/queued operation 各自只结算一次 |
| disconnect(A) / disconnect(B) | — | 允许 | 不同 connection 独立 teardown |
| 任意 operation / dispose | dispose supersede | — | dispose 关闭全局 admission 并退休所有资源 |
| dispose / dispose | 一个 coordinator | — | 所有调用方等待同一 cleanup result |
| callback / command return | 可能早或晚 | 可能早或晚 | 通过 native identity、generation 和 operation correlation 处理 |

该矩阵与 [`docs/research/cross-cutting/concurrency-case-matrix.md`](../docs/research/cross-cutting/concurrency-case-matrix.md) 的 BackendGate/ingress 规则共同生效；本节补充 platform native driver 的资源级约束。

#### 16.1.3 共同 native driver 模型

每个平台 backend 最终应能表达如下所有权结构：

```text
BackendCoordinator
├── global lifecycle
├── scan controller（一个 backend 级 scan lane）
└── connection registry
    ├── ConnectionDriver A
    │   ├── connection lifecycle
    │   ├── native identity + generation
    │   ├── GATT session
    │   ├── bounded operation FIFO
    │   └── active native operation
    ├── ConnectionDriver B
    └── ...
```

`BackendCoordinator` 负责 adapter/lifecycle、scan 唯一性、connection registry 和 dispose barrier；`ConnectionDriver` 负责单 connection 的 native handle、generation、GATT session、operation FIFO、callback correlation 和 retirement。平台自己的 Handler/DispatchQueue/state mutex 只负责短状态转换和 driver ownership，不得把所有 connection 的实际 BLE 工作强行汇聚成一个全局 lane。

每次 operation admission 必须在 native 调用前完成：

1. 校验 backend lifecycle、connection、GATT session、target identity 和 queue capacity。
2. 登记 `command_id`、connection/generation、operation kind 和 native correlation。
3. 将 operation 放入 bounded FIFO；如果 driver 空闲，取出 active operation。
4. 释放状态锁后调用 Android/Apple/Windows native API。
5. native API 若在 callback 前同步拒绝，回滚这一次 admission 并返回 `CommandDispatchError`；一旦 acceptance point 已建立，不再把后续 native outcome 转换成同步 dispatch error。

callback 必须重新验证 exact native object、generation、operation kind 和 active owner；成功或失败只释放自己拥有的 active slot，并推进同一 connection 的下一项。disconnect/dispose 先切断公开 correlation，再进行 best-effort native cancel/unsubscribe/close；任何 late callback 都不得重新建立 route 或污染新 generation。不得持有状态锁跨越 native 调用、foreign callback 或 cleanup wait。

Bleng 在 native driver 之上只保存 caller-facing evidence 和 command correlation：`ConnectionReservation` 的 `IoReservations` 对 read/write/RSSI 使用与维护中 native lane 对齐的有界容量，subscription transition 计入同一 lane，active subscription route 不计入；accepted sibling 共享一个 connection 的逻辑生命周期，但每个 command 仍独立 settlement、cancellation 和 retirement。Bleng 不宣称 physical RF parallelism。

#### 16.1.4 分阶段实施顺序

**P0：契约和测试模型先行。**

- 将本节矩阵、dispatch acceptance/event ordering、per-connection FIFO、disconnect supersession、dispose barrier 和 no-response write 双阶段语义补充到 platform research/conformance 文档。
- 明确三类结果：同步 dispatch accepted/rejected、native/domain evidence、public terminal event；不得用其中一类替代另一类。
- 建立跨平台 deterministic driver scenarios：callback-before-return、callback-after-return、queue full、same-connection FIFO、different-connection progress、disconnect with active/queued work、queued cancellation、active cancellation request、safety watchdog、connection recovery、dispose race、late callback 和 repeated close。
- 先验证 queue/driver 纯状态逻辑，不用测试放宽生产 visibility，也不把 `bleng` reservation 私有 API 暴露给 platform tests；随后由 Bleng 自己的 deterministic fake-backend 测试验证 IoReservations、bounded admission、sibling isolation、queued cancellation 和 disconnect retirement。

**P1：Apple native driver（Phase 3）。**

- RSSI 与 discovery 各阶段纳入同一 FIFO；service、characteristic、descriptor 回调按对象与 generation 关联。断开和恢复时的晚到回调须有确定性隔离证据。

- 保留现有 CoreBluetooth native-object identity、connection generation、callback/value-route barrier、notification unsubscribe-before-rediscovery 和 no-response flow-control 语义。
- 明确 discovery 是 barrier；rediscovery 前必须处理已有 subscription route，不能让旧 GATT session 的操作越过 barrier。
- 验证 disconnect、adapter loss、dispose、native unsubscribe callback 和 replacement peripheral object 的 late callback 安全性。
- queue capacity、RSSI FIFO、双 connection 独立推进和 RSSI dispose/late-callback barrier 已有 deterministic Swift tests；仍需补齐 scan/connect 并行、watchdog/recovery 与 macOS/iOS 各自适用的 runtime/HIL gate。

**P2：Android native driver（Phase 4）。**

- 仅队头驱动 native I/O；queued cancel 移除对应项。按 `BluetoothGatt`、特征或描述符实例、操作种类和 generation 关联，验证 active cancel、旧对象回调、watchdog 退役与跨连接隔离。

- 遵守 Android framework 对 GATT read/write/descriptor operation 的 `mDeviceBusy` 约束；不能在 public no-response terminal 后提前释放 native slot。
- RSSI 的串行化是 BackendGate 跨平台策略，不声称 Android `readRemoteRssi()` 使用了 `BluetoothGatt.mDeviceBusy`。

**P3：Windows driver（已归档，不是当前 active phase）。**

Windows backend、HIL、consumer、example 和 recipes 仅保留历史范围，不再作为维护 lane、默认 gate 或本节的实现目标。历史 Windows driver 设计仅保留作兼容参考；若未来恢复，必须重新进行平台/产品评审，不得由本节自动恢复。

**P4：Apple + Android native 退出审查。**

每个平台都必须针对同一 candidate 保存：

- queue admission/overflow 和同步 rejection 零 event 证据；
- queued cancellation、active cancellation request、watchdog timeout、connection recovery 和 late callback barrier 证据；
- callback-before/after-dispatch-return 证据；
- scan 与 connect、scan 与 disconnect 的并行证据；
- 两个不同 connection 交错推进证据；
- 同一 connection FIFO 顺序和 no-response write slot 证据；
- active/queued disconnect retirement 和 passive disconnect 证据；
- dispose 与 command/callback race、重复 dispose、晚到 callback 证据；
- native identity/generation 错配 fail-closed 证据；
- 静态 package/symbol、ART/Swift runtime 和适用 RF/HIL 证据。

P4 退出前不修改或放宽 `crates/bleng` 的 reservation visibility，不把 native queue 直接宣称为 Bleng queue，也不删除 Bleng pre-dispatch reconciliation。Windows archive 不计入当前 P4 active gate。

#### 16.1.5 退出条件、禁止事项和证据边界

退出条件：

1. 每个平台的 native queue 都是有界的，并在 admission 前处理容量耗尽。
2. 同一 connection 没有多个未经 correlation 管理的 native callback owner。
3. 不同 connection 不因共享状态锁而被错误地全局串行化。
4. disconnect/dispose 不会留下 active/queued operation、subscription route 或 waiter 所需的未记账 ownership。
5. late callback 不会恢复已退休的 connection、scan 或 GATT generation。
6. queue 和 callback 的确定性测试通过后，才运行对应 platform package/runtime/RF gate。
7. 所有结果按 tested candidate、platform、host、provider 和 gate 类型记录；一个平台的 queue 通过不替代另一个平台的 runtime/RF 证据。

禁止事项：

- 不以“native 方法通常返回很快”作为 callback 顺序保证。
- 不持锁跨 native API、callback、foreign sink 或 dispose wait。
- 不用全局 operation queue 伪装多 connection 并行。
- 不用无界 queue、无界 callback map 或 caller timeout 假设 native 已取消。
- 不把 `react-native-ble-plx` 的 RxAndroidBle 内部行为、`react-native-ble-manager` 的历史 queue 或 Nitro 的 descriptor-only queue 当作 BackendGate 的平台保证；它们只提供参考和回归问题来源。
- 不在 Bleng 尚未重新评审前修改其 public async semantics、reservation ownership 或 operation concurrency contract。

本节计划本身不表示任何新的 native queue、Android/Apple/Windows runtime、RF、Bleng 或 ABI gate 已通过；实现和证据必须按阶段分别登记。

#### 16.1.6 操作身份、取消和“事务”命名决策

本项目借鉴 `react-native-ble-plx` 的 `transactionId` 思想，但 v0.1 不新增一个同时承担多种含义的公共 `TransactionId`。PLX 中该标识主要用于把异步请求与取消句柄关联起来；它不保证 native operation 已回滚、peripheral 已停止处理、callback 不再到达或多个 BLE 操作具备原子性。BackendGate 必须保留这些边界，不能把 transaction 命名误解为数据库事务。

当前和目标层次固定如下：

| 语义 | 当前/目标实体 | 责任 |
|---|---|---|
| 单个 BLE command 的事件关联 | `CommandId` | 一个 command 一个唯一 ID；native/domain event 原样回显；不得复用 |
| 资源作用域 | `ConnectionId`、`GattSessionId`、`SubscriptionId` | 限定 operation 的 connection、GATT database 或 subscription 生命周期 |
| caller waiter 控制 | `WaiterTicket` / waiter retirement | timeout/drop/caller cancel 终结上层等待；不承诺 native cancel |
| native callback 相关性 | native identity + generation + operation correlation | 防止 replacement object、late callback 和旧 session 污染新状态 |
| 多个 command 的业务分组 | 暂不提供 | 如未来需要，应先定义 group failure/partial success/cancel 语义，再单独评审 `OperationGroupId` 或等价高层概念 |

因此，native queue item 只需要保留 `CommandId`、connection/session/generation、operation kind 和 exact native target；不为了模仿 PLX 再复制一个公共 transaction 字段。除非未来一个高层 Bleng operation 确实展开成多个独立 BackendGate commands，并且调用方需要整体取消/观察，否则 `TransactionId` 只是重复 `CommandId` 或混淆 waiter cancellation。

取消语义必须明确区分三件事：

```text
caller cancel / timeout
    -> waiter 不再等待
native cancellation
    -> backend 尝试移除 queued operation 或请求 active operation 停止
BLE rollback
    -> v0.1 不承诺；外设已经观察到的副作用不能由取消自动撤销
```

native operation 的推荐状态是 `Registered -> Accepted/Queued -> Active -> Completed`；取消可能在任何阶段发生，但 active operation 的 callback 仍可能迟到。disconnect/dispose 可以退休 correlation 和失败 queued work，却不能伪造“远端已回滚”。这条规则同时适用于 Bleng、platform backend 和未来 RN adapter。

同连接有界并发要求逐项验证：被动断开对多个 pending command 的结算、队满拒绝、caller 超时后的 native reservation、discovery barrier、admission 与 dispatch 顺序、无响应写的两阶段完成。仍须以同一候选核对 §16.1.4 的双平台矩阵；不从单层结果推断恢复或并发已通过。多步业务取消若有需要，应在应用或引擎层评审补偿流程，不承诺 native rollback。

#### 16.1.7 Native cancellation 与 safety watchdog 的统一设计（当前 Platform 重构必需能力）

native cancellation 不作为一个孤立的 cancel API 补丁实现，而是和 per-connection operation driver、active-operation watchdog、connection recovery 以及 late-callback barrier 一起设计。它解决的是“如何安全地停止或退休 native operation”，不是“如何回滚已经被 peripheral 观察到的 BLE 副作用”。

推荐的 native operation 状态模型为：

```text
Registered
    -> Accepted
    -> Queued
    -> Active
    -> Terminal

Queued
    -> CancelledQueued

Active
    -> CancelRequested
    -> Terminal
    -> RecoveryRequired

Active watchdog timeout
    -> TimeoutTerminal
    -> RecoveryRequired
```

### 分层取消语义

1. **Caller cancellation**：`WaiterTicket`/Bleng waiter 不再等待；不自动改变 native queue，也不抑制事件。
2. **Queued native cancellation**：如果 operation 仍未进入 native API，driver 可以在自己的串行状态边界内安全移除它，并为已 accepted command 产生一次明确的 cancellation terminal。
3. **Active native cancellation**：backend 向平台发起 best-effort cancel/close/disconnect；在平台给出可靠 completion 或 connection recovery 完成前，不能复用 active slot，也不能启动下一条 operation。
4. **Safety watchdog**：active operation 超过 backend-configured safety deadline 时，产生一次 timeout terminal，退休公开 correlation，停止推进该 connection 的普通 FIFO，并进入 recovery；不能只释放 slot 后盲目执行下一条。
5. **Connection recovery**：取消或 watchdog 使 native stack 状态不再可证明时，关闭该 connection 的 operation admission，结算 queued operations，清理 subscription/CCCD routes，best-effort disconnect，分配新的 generation；所有 late callback 必须被旧 generation barrier 拦截。
6. **BLE rollback**：不承诺。write、CCCD 或其他已经进入 native/peripheral 的副作用不能因为 caller/native cancellation 自动撤销；需要业务补偿时由 Bleng/application workflow 负责。

统一的安全顺序是：

```text
retire public correlation
    -> emit at-most-once cancellation/timeout terminal
    -> stop admitting or advancing the affected lane
    -> request best-effort native cancellation
    -> wait for native completion or enter connection recovery
    -> retire active/queued operations and routes
    -> install generation/late-callback barrier
    -> release connection only after native ownership is no longer reused
```

**Active timeout 不能直接释放 slot。** Android `BluetoothGatt`、Apple CoreBluetooth 和 Windows async GATT 都可能在本地 deadline 之后仍有迟到 completion；若 timer 触发后立即启动下一条 operation，旧 callback 可能消费新 operation 或 native stack 仍处于 busy 状态。timeout 后的安全默认动作是 connection-level fail-closed recovery，而不是普通 FIFO 继续运行。

### 配置和 public 边界

backend 构造时的安全预算必须有限，按 operation kind 区分适用的 safety deadline，例如 connect、discovery、read、write-with-response、write-without-response flow-control、CCCD 和 RSSI。配置必须有安全上下限，不能使用无限等待；它是 backend safety policy，不是 caller-visible operation deadline，也不加入普通 `BackendCapabilities`。生产默认值和测试小值都必须由平台 backend 校验，非法配置在 assembly 前失败。

当前 Platform driver 和 public cancellation contract 都优先以现有 `CommandId` 作为 cancellation target，而不是新增公共 `TransactionId`。第一阶段同时实现 backend-private queued removal、active best-effort request、watchdog recovery 和 caller waiter retirement；BackendGate/Bleng 的 public control shape 见 16.1.8。任何形状都不能承诺 cancel 返回就代表空口操作已经停止。

### 平台实现边界

- **Android**：characteristic/descriptor/GATT busy 状态不提供可任意复用的 active cancel 边界；cancel/watchdog 后优先停止该 connection driver，best-effort `BluetoothGatt` teardown/disconnect，并以新 generation/reconnect 恢复，不在不确定的旧 `BluetoothGatt` 上继续 FIFO。
- **Apple**：CoreBluetooth 不为每类 GATT operation 提供统一的撤销确认；取消先退休 exact peripheral/characteristic route、停止 `GattIoController` driver，再按平台可用路径 unsubscribe/disconnect；late delegate callback 只能进入 retired barrier。
- **Windows**：使用 WinRT operation 的可取消/关闭能力时，仍须等待或验证 driver ownership 的释放；若无法证明 active operation 已退出，采用同样的 connection recovery，不将 task cancellation 当作 native completion。

### 验收要求

每个平台把 native cancellation/watchdog 作为当前 driver 的正式基础设施后，必须通过：

- queued operation 在 active 前取消且只产生一次 terminal；
- active operation 取消请求后 callback 迟到、重复或错 generation；
- watchdog timeout 不复用旧 active slot；
- timeout 后 queued operation 按 connection recovery 结算；
- cancel/disconnect/dispose 的竞态和重复调用；
- no-response write flow-control 卡住后的 recovery；
- 新 generation operation 不被旧 callback 完成；
- caller waiter cancellation 不抑制 native event；
- backend dispose 等待 native ownership 退休而不是只等待 queue 变空。

本节把 native cancellation/watchdog 纳入当前 P1–P4 Platform driver 重构，但不表示代码或 runtime gate 已经通过。P1–P4 的基础 queue、retirement、recovery、BackendGate cancellation 和 Bleng cancellation tests 必须一起完成；public cancellation 不是表面的 `TransactionId` API，而是以现有 command identity 为目标、明确 native stop 边界的控制语义。

#### 16.1.8 BackendGate 与 Bleng 的 public cancellation contract（当前设计范围）

public cancellation 与普通 BLE operation 使用同一个 caller-owned `CommandId`，不额外引入 `TransactionId`。取消请求本身是 control-plane action，不是一个需要再分配第二个 operation ID 的 GATT operation：它的目标就是已有的 `target_command_id`。

**BackendGate 层：** `BackendGate::cancel_operation(target_command_id)` 同步返回 `Result<CancelOutcome, CommandDispatchError>`。`Requested` 表示控制请求已线性化，不证明底层已停止。已完成、无在途目标、不可取消及 owner 不可用分别为 `AlreadyTerminal`、`NotInFlight`、`NotCancellable`、`OwnerUnavailable`；真正的投递故障走错误分支。已发成功 terminal 不能再答 `Requested`。不产生第二个命令或 domain event；取消获胜时原命令至多产生一次：

```text
CommandCompleted {
    command_id: target_command_id,
    error: Cancelled,
}
```

queued operation 可以在 native API 调用前安全移除；active operation 则进入 `CancelRequested`，由平台 best-effort cancel、watchdog 或 connection recovery 完成内部清理。active callback 可能迟到，但不得恢复目标 command、消费新 operation 或产生已经退休的目标 domain event。connection-level state（例如 disconnect/recovery）仍然正常上报。

重复取消一个已经进入 `CancelRequested` 的 target 应是幂等成功，不重复产生 terminal；取消已经完成的 target 不应伪造新的 event。初始化、scan、connect、disconnect、GATT、CCCD、RSSI 的 cancelability 必须由每个 operation 的 driver contract 明确，而不是由调用方猜测。

**Bleng 层：**

- 显式 `handle.cancel()` 才请求 native cancellation；
- foreign task drop、caller timeout 和 waiter retirement 默认不自动变成 native cancel；
- handle 的取消结果表示 cancellation request 被接受/拒绝，最终 operation result 单独返回 `Cancelled`、`Timeout`、`Disconnected` 或具体 operation error；
- handle drop 不得隐藏地创建第二套 cancellation policy；如未来提供 cancel-on-drop，必须是明确的独立 API 语义。
- `wait()` 是 single-consumer，最多成功消费一次最终结果；`cancel()` 可重复调用且幂等；不为普通 operation handle 提供多 waiter/broadcast 语义。
- 同一 handle 必须允许两个并发任务分别调用 `wait().await` 与 `cancel().await`（可以在不同线程，也可以在同一 async runtime）；`wait()` 挂起期间取消入口仍可用。`wait()` 不持有 handle 的同步锁跨 `.await`，也不能通过取走整个 operation ticket 一并取走取消控制。先完成还是先取消，由 actor/backend 的线性化边界决定；`cancel()` 成功不保证已完成的 operation 被改写为 `Cancelled`。

**Typed handle 内部所有权示意（Rust 的只读 `command_id()` 见 §16.1.9）：**

```text
OperationHandle<T>
├── 共享控制：target CommandId + OperationControl（供 cancel 独立使用）
└── 一次性结果槽：Mutex<ResultSlot<T>>
    └── Available(ticket) | Waiting | Consumed（已领取最终结果）
```

`wait` 在短临界区取出 ticket，随后无锁等待。并发等待或已领取结果后再次等待返回 `OperationResultConsumed`。若本次等待超时，或等待任务在消费结果前被丢弃，`ResultClaim` 将 ticket 归还给结果槽，调用方可再次等待。只有领取最终结果才消费 ticket。`cancel` 独立判断目标状态，目标已完成返回 `AlreadyTerminal`。等待超时或任务被丢弃不触发 native cancel。

全部 typed handle 共用私有 `ResultSlot<M>`、`OperationTicket<M>` 和独立 `OperationControl`：`wait()` 只在短临界区取得一次性 ticket，`cancel()` 不消费结果。已完成但未领取、正在 wait、超时或任务 drop 后不应丢失目标完成判定；由既有 `CommandProgress` 的 actor evidence/退役路径确认 handle-local 单调 completion observer，不能依赖仍存活的 caller receiver，也不引入 tombstone registry。正常 shutdown 保留此前已完成结果，pending shutdown 与 transport fault 保持各自错误。取消回执未决时，terminal 可以到达，但不得提前销毁保存回执和原结果的 reservation；收到回执后分别结算控制与结果，再退休。具体红绿证据和各平台范围见 §1.4 链接的报告。

Bleng actor 必须在同一 actor-owned reservation 中线性化 `cancel_operation`：先确认 target 仍处于可取消状态，登记请求，再通过 BackendGate dispatch native control；请求标记不等于取消已接受，拒绝不能撤销原操作的结果或公开证据。回执未决期间，现有 connection/scan owner 以每 scope 64 项有界 publication buffer 保持同 scope 的 domain/terminal/被动 teardown 次序；拒绝释放原证据，接受抑制目标 domain 并保留 terminal，其他 scope 独立推进，溢出 fail closed。释放只发布、不重复记录或结算。actor 不在 mailbox 内等待 native stop；caller waiter、native reservation、public event 和 native recovery 继续分层。

**事件和副作用边界：**

```text
cancel accepted
    -> target operation 的公开完成语义变为 Cancelled
    -> target domain success event 不再发送
    -> native cleanup/recovery 继续在后台执行
    -> late callback 只用于内部 retirement 或被 barrier 丢弃
```

这表示“调用方不再把 target 当作成功 operation”，不表示外设已经撤销此前观察到的 write/CCCD 副作用。需要补偿写入或业务恢复的流程属于 Bleng/application workflow。


**当前验收必须覆盖：**

- BackendGate queued target cancellation：零 native submission、一次 `Cancelled` terminal；
- BackendGate active target cancellation：best-effort native request、slot 不提前复用、迟到 callback 隔离；
- cancellation 与 normal callback、timeout、disconnect、dispose 的竞态；
- Bleng operation handle 的 `wait()` single-consumer 且只完成一次，重复 `wait()` 返回明确的 consumed 错误；一个任务已挂起 `wait()` 时，另一个并发任务仍可 `cancel()`，取消入口不能被结果接收器的所有权转移遮蔽；覆盖 wait/cancel/完成/close 的两种竞争顺序、重复 `cancel()`、wait 任务 drop 后仍可显式 cancel、foreign task drop 不隐式 cancel；
- cancel unknown/completed/non-cancellable target 的精确 error；
- cancellation 后 target domain success event 不泄漏，新 generation operation 不被旧 callback 完成；
- 维护中的 Apple、Android 各自通过适用的 control-plane/conformance matrix；Windows 已归档，仅保留历史形状与证据，不恢复当前 gate。

本节将 public cancellation 与 native queue/watchdog 一起纳入当前 P1–P4 设计和 ABI candidate；它不宣称当前代码已经实现或任何 platform/runtime/RF gate 已通过。

#### 16.1.9 已确认的补充决策

以下决策已经确认，并覆盖本计划中较早的候选表述：

1. **Recovery 不自动重连。** Native cancellation、watchdog timeout 或 connection recovery 只负责停止当前 driver、清理 active/queued operation、撤销旧 routes、建立 generation barrier 并将连接置为 `Disconnected`。不自动重连、不自动重放 GATT/CCCD/写入操作；调用方必须显式调用 `connect()`。
2. **Cancellation 与 disconnect/dispose 按线性化顺序竞争。** 同一 connection driver/actor 的线性化边界决定先后，不额外建立全局优先级：cancel 先赢返回 `Cancelled`；explicit disconnect 先赢则未完成 operation 返回 `OperationAborted`；passive disconnect 先发生则返回 `Disconnected`；dispose 先赢则返回 `Closed`。
3. **旧连接身份永久退休。** Recovery 后不复用旧 `ConnectionId`；generation 只用于 native callback 隔离。显式重新连接创建新的 connection identity，不恢复旧 command。
4. **Native queue 默认有界。** 每个 connection 使用独立 FIFO，生产默认容量为 `1024`，测试可传入 `1` 或 `2`；backend 构造后不可修改。容量耗尽在 acceptance 前同步返回 `ResourceExhausted`，不产生 event、不创建 route、不修改 reservation。
5. **Watchdog 默认值可以平台不同。** 配置结构、毫秒单位、最小/最大边界和不可变性统一；当前 Apple 和 Android 共用 `bleng-backend-kit::DEFAULT_IO_TIMEOUT`（30 s），防丢回调，不因对端合法缓慢而提前退休，不替代 caller deadline。测试可显式使用短时长。具体默认数值不进入 `BackendCapabilities`，也不改变 public ABI shape。
6. **Bleng 对外使用 typed operation handle。** Rust 内部将共享的私有 `OperationControl`/target ID 与一次性结果接收器分开持有，Stable UniFFI 对外按 operation 类型提供 typed handle；一个任务挂起 `wait()` 时另一个任务仍能在同一 handle 上调用 `cancel()`，不持同步锁跨 `.await`。`wait()` 返回对应 typed result，`cancel()` 返回 §16.1.8 的 typed 回执。
7. **重复消费有明确错误。** typed handle 的 `wait()` 是 single-consumer；并发等待或重复领取返回 `OperationResultConsumed`，不提供普通 handle 的多 waiter/broadcast 语义。`cancel()` 幂等，不因并发 `wait()` 取走结果接收器而报 consumed；目标完成后取消返回已完成回执。handle drop 只退休 caller waiter，不自动触发 native cancellation。
8. **Runtime close 终止未完成 handle。** close 前已完成的 operation 保留其结果；因 runtime close 终止的等待返回 `Closed`；取消回执区分 `AlreadyTerminal` 和 `OwnerUnavailable`。handle 不拥有逻辑 runtime lifecycle：最后一个 `Bleng` facade 释放时非阻塞请求现有 close/cleanup，handle 可保活执行器以领取既有结果，但不能隐式保持 owner 开放。仅释放 handle 不关闭仍存活的 Bleng、不发 native cancel。Drop 不保证 cleanup 成功；需要完成与错误保证时仍须显式 `shutdown().await`。
9. **Cancellation 是 control-plane request。** 它不占普通 BLE operation FIFO slot，不分配第二个 `CommandId`，也不产生第二个普通 BLE event；但必须与目标 connection driver 使用同一线性化边界。
10. **取消结果关联目标身份。** 按原 `CommandId` 关联 §16.1.8 的回执，不另分配 ID；`ResourceExhausted` 携带诊断 detail。`BleErrorCategory::Cancelled` 表示目标主动取消，`BleErrorCategory::OperationAborted` 表示因 disconnect/recovery 被动终止的其他 operation。
11. **Native cancel 失败不改写已获胜的取消语义。** 如果 cancellation 已在线性化边界获胜，即使平台 best-effort cancel 调用失败，目标仍只产生一次 `Cancelled` terminal；connection 进入 recovery，其他被连带终止的 operation 使用 `OperationAborted`。
12. **公共 trait 不隐藏取消能力。** `BleBackend::cancel_operation(CancelOperationRequest)` 是强制 trait 方法，不提供默认实现。尚未具备 native cancellation driver 的 backend 必须显式返回 `NotCancellable`，不能用默认实现掩盖能力缺口。
13. **ABI 仍未冻结。** 上述 cancellation contract 立即纳入当前未冻结 ABI candidate，并同步 Rust、Swift、Kotlin binding/conformance；只有维护中的 Apple、Android 的 queue、cancellation、watchdog、recovery 和适用跨平台 gate 全部通过后，才进入 Phase 5 ABI freeze；归档 Windows 不构成当前门槛。

**同步提交（2026-10-26 用户明确批准，不保留旧 async begin 兼容入口）：** 下表为最初 11 类 typed operation，非完整 API 清单。此类 `begin_*` 均为同步、非阻塞、有界提交，只有操作参数，不带 timeout，返回 `Result<Arc<具体 handle>, BlengError>`。成功表示请求进入 Bleng submission mailbox，不表示 actor 已准入、backend 已接受或 BLE 已完成。backend 尚未装配、Closed、TransportFault、submission queue full 和 command ID 耗尽可同步拒绝；状态相关的 Busy、NotInitialized、失效 connection/GATT/subscription、actor waiter 容量及 backend/BLE outcome 由结果交付。队列满只拒绝本次请求，不把正常 backpressure 升为 owner fault。

每个 handle 提供同步、只读、无失败的 `command_id() -> CommandId`，以及 async `wait(timeout_ms)` 和 `cancel()`，不提供通用无类型结果。`command_id()` 复用提交时已有身份，用于将 operation 与 canonical event/error/log 关联，不分配第二个 ID、不查询 actor/runtime，也不证明 actor 准入、backend 接受或 BLE 完成。ID 在所属 Bleng lifecycle 内唯一、不可变，wait 消费、cancel、正常 shutdown 后仍可读取；不同 Bleng 实例的相同数值不表示同一操作，日志和跨 owner 聚合仍需 owner 上下文。begin 同步拒绝时没有可领取的 operation。未来 connection/GATT/subscription ID 仍按 actor admission/typed result 产生，不因公开 command ID 提前预测。eager submission 仍可能在 begin 返回前发布事件，getter 不新增 listener 注册屏障、replay 或 broadcast；调用方负责早到事件的关联策略，操作结果仍以 typed wait 为准。`wait` 的预算从调用方首次 poll 开始，包含 private-runtime 调度延迟与尚未完成的 admission；不调用 wait 也会推进已提交请求。无效等待时限或等待超时均不消费结果，不撤回提交，也不请求 native cancel。

handle 的 predispatch `cancel()`、actor admission 拒绝和 dispatch claim 共用原子线性化点：取消先赢则返回接受回执、结果为 Cancelled，不建 native reservation、不发 native 命令/伪造 BLE terminal；拒绝先赢则保留拒绝结果、取消返回 `AlreadyTerminal`；claim 先赢则沿 actor/native control path 等待真实回执。claim 之后初始化与 disconnect 保持既有 `NotCancellable` 策略，其余操作仍可能被 backend 拒绝。持有 handle 不代表 active native cancellation 必然可用。公开 command ID 不新增控制机制；优先使用 handle 的 `cancel()`，保留其 predispatch 能力及完成观察。既有 `Bleng::cancel_operation(id)` 仍是所属实例的 actor-routed control，不等同于 handle 的本地 predispatch shortcut，不能将别的 owner 的 ID 传入。

| `begin_*` | 具体 handle | `wait` 结果 |
|---|---|---|
| `begin_initialize` | `InitializeOperation` | `AdapterSnapshot` |
| `begin_start_scan` | `StartScanOperation` | `ScanSessionId` |
| `begin_stop_scan` | `StopScanOperation` | `()` |
| `begin_connect` | `ConnectOperation` | `ConnectionId` |
| `begin_disconnect` | `DisconnectOperation` | `()` |
| `begin_discover_gatt` | `DiscoverGattOperation` | `GattDatabase` |
| `begin_read_characteristic` | `ReadOperation` | bytes |
| `begin_write_characteristic` | `WriteOperation` | `()` |
| `begin_enable_notifications` | `EnableNotificationsOperation` | `SubscriptionId`；actual mode 仍在 canonical event |
| `begin_disable_notifications` | `DisableNotificationsOperation` | `()` |
| `begin_read_rssi` | `ReadRssiOperation` | `i16` |

外语层使用显式 structs/impl，内部只共用一个私有泛型 operation 机制，不建立每种操作各自的 task、结果 channel 或状态机。facade 的每个操作只保留一个私有 `submit_*` 参数映射，公开同步 `begin_*` 与 convenience 均复用它；convenience 随后使用同一个 absolute deadline 领取结果，不在 runtime owner 重建一套逐操作包装。同步提交直接使用 bounded `try_send`，不 spawn admission task 或阻塞等待 actor；command ID 在提交时由唯一共享 allocator 分配，拒绝允许留下间隙、永不回绕/复用。提交记录只共享身份、一次性结果 sender 与 actor 写入的 resource/completion metadata，不拥有第二套 BLE 状态。显式 handle 保留已完成结果跨正常 close 可领取，convenience 保留既有 in-flight close/fault 优先级；两者是同一 ticket/slot 的交付策略，不是两套 BLE 状态机。`next_event`、assembly 和 shutdown 属于 stream/lifecycle，不强行包装成可取消 BLE operation。`runtime/operation.rs` 管 caller ticket、取消 control、一次性结果和解码；`owner.rs` 管执行器、同步有界提交、事件出口与唯一 shutdown coordinator；actor/reservations 继续唯一拥有 BLE 证据及 native retirement。Rust handle/error reason 类型均公开 re-export；Tokio 和内部提交消息不成为产品 API。新增对象和方法改变当前未冻结候选的生成 ABI，需重生成并锁步消费 bindings/artifacts，不宣称兼容旧二进制或 ABI freeze。

这些决策和已实现的 typed surface 不表示 native cancellation、queue、watchdog、recovery 或各平台 foreign/runtime/RF gate 已齐全。当前红绿与包验证范围见 §1.4 的报告；Windows 实现切片只保留归档历史，不恢复维护门槛。

#### 16.1.10 社区生态复用边界

本项目优先复用已经存在且与当前 owner/线程模型一致的 Tokio 基础设施，不引入会接管 BLE 生命周期、重试、timer 或 operation ordering 的高层 BLE 框架。

**直接复用：**

- `tokio::sync::mpsc`：backend/actor 的 bounded mailbox、每个 connection driver 的 bounded FIFO 和 public event FIFO。现有 Tokio channel 已提供明确的容量、关闭和 backpressure 语义，不再引入 `flume` 或 `async-channel`。
- `tokio::sync::oneshot`：单个 operation 的 caller completion；它天然适合 single-consumer `wait()`，不提供普通 handle 的 broadcast 语义。
- `tokio::sync::watch`：lifecycle/cleanup wake-up，而不是事件日志。
- `tokio_util::sync::CancellationToken`：适合 Bleng private task、runtime close 和 parent/child task cancellation propagation。它只唤醒或结束 Rust async task，不能证明 Android/Apple/Windows native operation 已停止，也不能替代 actor-owned cancellation state、native callback correlation 或 recovery。
- `tokio::time`：caller-visible wait deadline 和 backend safety watchdog 的计时基础设施；两者仍由不同 owner 管理，不能用一个 token/timeout 混淆语义。

**测试专用复用（2026-10-26 用户授权）：** `Proptest` 仅作为 Bleng dev-dependency，关闭默认 feature、仅启用 `std`，为既有协议 oracle 提供有界长序列生成、失败缩减和 seed 重放。短序列穷举与具名资源/结果/FIFO 回归保留各自独有断言；不新建通用测试框架，不把属性测试当成 native 调度、取消能力或 RF 证明。具体依赖版本以 Cargo manifest/lockfile 为准，候选覆盖和预算见 [取消覆盖审计](../docs/testing/reports/2026-10/2026-10-26-bleng-cancellation-coverage.md)。

**有意不引入：**

- `futures::FuturesUnordered`、`JoinSet` 或通用 future pool：它们管理 task collection，却不表达每个 connection 的 FIFO、native identity、generation barrier、queue-full admission 或 disconnect supersession；当前 actor/driver owner 必须保留这些语义。
- `flume`、`async-channel`、`crossbeam-channel`：不能减少当前边界复杂度，反而会引入第二套 channel close/backpressure 模型；Tokio runtime 内使用 Tokio primitives 更一致。
- `dashmap`、`slotmap`、`generational-arena`：actor 已经独占 mutable connection map，public typed IDs 与 native generation 也不是 collection key 的替代品；并发 map 会削弱单 owner 线性化，slotmap 也不能替代 exact native-object correlation。
- `tower`、通用 retry/backoff crate 或高层 BLE wrapper：middleware/retry 不能安全表达 BLE cancellation、disconnect recovery、no-response write flow-control 或 native callback late barrier；高层 BLE wrapper 会重新接管本项目明确交给 backend/Bleng 的生命周期和状态。
- state-machine macro/crate：当前状态之间包含 callback 顺序、dispatch acceptance、domain evidence、late event 和 recovery side effects。手写私有 enum/方法虽然较长，但更容易审计 FFI、ownership 和 fail-closed 路径；宏不会消除这些语义。

**结论：** 当前不新增生产依赖；上述 Proptest 是测试专用复用，不进入生产 native image 的依赖图。`tokio-util` 已在 Bleng 中使用，后续可直接采用 `CancellationToken` 做 task-level cancellation propagation；native cancellation 必须继续由各平台 driver 的显式 control path 实现。新的生产依赖只有能提供可验证的 native operation ownership/cancellation/recovery 语义，并且不接管 BackendGate 的 caller-owned execution model 时，才值得重新评估。

## 历史归档索引（非规范性）

[精简前的计划原文](https://github.com/VIDLG/blengine/blob/5140c04f7b5342a44e3d48c83dcff5b1cc3d5def/.plan/PLAN.md)保留早期批准记录、迁移步骤和已替代的组件树。它不是第二份有效计划。历史报告沿用各自的名称、工具、设备、固件和候选范围，旧指令不授予执行权限。

- [候选报告总索引](../docs/testing/reports/README.md)：[9 月](../docs/testing/reports/2026-09/)、[10 月](../docs/testing/reports/2026-10/)、[11 月](../docs/testing/reports/2026-11/)、[12 月](../docs/testing/reports/2026-12/)。
- [固件机制与策略分离](../docs/testing/reports/2026-10/2026-10-18-nrf-fault-mechanism-policy.md)、[系统丢失缺口](../docs/testing/reports/2026-10/2026-10-26-platform-loss-closure-readiness.md)、[移动宿主工具分层](../docs/testing/reports/2026-11/2026-11-24-host-tooling-test-architecture.md)。
- [桌面链接限制](../docs/testing/reports/2026-11/2026-11-29-desktop-bundle-host-ld.md)、[四层与 ABI 重构](../docs/testing/reports/2026-12/2026-12-05-second-pass-architecture-and-abi-refactor.md)、[同候选闭环记录](../docs/testing/reports/2026-12/2026-12-06-single-candidate-closed-loop.md)、[Flutter 候选](../docs/testing/reports/2026-12/2026-12-07-flutter-android-ios-rf-candidate.md)。

以下为原计划独有的历史运行引用，保留供 `tools/clean_work.py` 识别，不代表通过：

```text
db72d8de-0541-4a02-bbdd-297078dc7664
70570775-2e3d-4406-bad9-181581f8da08
1526022e-1821-41fb-a0f9-f5996aaf53ff
9fc83b4f-c30b-407b-a935-0d07a76df444
9e86c6eb-4f61-473f-a1f2-cff7e25b3804
cdc26b89-3903-498f-ba38-bfebe7b84759
0f1fe63f-2444-4a80-8e7d-2cea287ef03e
69f3aef6-865d-46fb-ba20-4d9397a295d8
bd0dc5ba-4da6-47de-8afd-f299da364767
69544c81-9bf9-48be-ad9e-73a16b9884d3
cabfe2e6-ec92-4cdc-b792-bc5bb7c23d5a
```
