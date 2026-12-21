# 移动端 3×2 进程内射频场景链路（React Native / Flutter / Tauri × Android / iOS）

[English](mobile-scene-lanes.md) · [简体中文](mobile-scene-lanes.zh-CN.md)

本文说明三大跨端框架在 Android 与 iOS 上的统一 **3×2 进程内真机射频（RF）场景链路**如何运作、各层验证证明什么边界，以及接上物理手机与 **nRF52840 Multifunction Fault v2 + BTP** 外设后的标准执行顺序。

## 1. 标准执行顺序总览

```mermaid
flowchart LR
    S1["1. 离线门禁与 R8 审计"] --> S2["2. 亮屏解锁与外设预检"]
    S2 --> S3["3. 单场景 scan 冒烟"]
    S3 --> S4["4. 核心序列 (17 场景)"]
    S4 --> S5["5. 十轮断链恢复验证"]
    S5 --> S6["6. 交互式系统配对专项"]
```

## 2. 三条跨端表面共用一套 `tools.rf` 18 场景内核

React Native、Flutter 与 Tauri 2 共享 `tools/rf/plans.py` 中的 18 场景声明式计划、[`frontends/scene-contract/`](../../frontends/scene-contract/README.zh-CN.md) 定义的 38 字段 `run-status` + `action-ledger` 机器面词表，以及原子文件 IPC（`bleng-scene.json` / `bleng-scene-receipt-<run_id>.json`），全程零 Appium、零 WebDriverAgent、零外部 UI 注入服务。

| 表面（`--surface`） | 测试宿主目录 | 托管真机 RF 入口 | 进程内执行器 |
|---|---|---|---|
| **React Native**（`rn`） | [`tests/consumers/react-native-bleng`](../../tests/consumers/react-native-bleng/README.zh-CN.md) | `just react-native::formal-host-{android,ios}-managed-{scene,sequence}` | `src/sceneRunner.ts` + `SceneBridgeModule.kt` / iOS `Documents/` |
| **Flutter**（`flutter`） | [`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.zh-CN.md) | `just flutter::consumer-{android,ios}-managed-{scene,sequence}` | `lib/scene/scene_runner.dart` + 原子文件 IPC |
| **Tauri 2**（`tauri`） | [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.zh-CN.md) | `just tauri::{android,ios}-managed-{scene,sequence}`（另有离线模拟门 `just tauri::{android,ios}-scenes`） | Tauri WebView + `tauri-plugin-bleng` + 原子文件 IPC |

严格区分三类证据边界：

1. **软件与模拟器门禁（`in-memory` 模拟后端）**：证明命令路由、序列化与前端状态流转正确，**绝不是 RF 证据**。
2. **真机射频门禁（`tools.rf`）**使用真实手机和经实时鉴证的 nRF52840 外设。按实装镜像选择夹具后端，两条路径分别封存原始证据。
3. **ABI 冻结与发版准出**：仅由受审 `api-snapshots/`、`just binding::closed-loop` 与 `.plan/PLAN.md` 阶段准出条件管辖；任何单次真机通过仅作为候选事实归档于 `docs/testing/reports/`，绝不自动推导当前代码已通过或已冻结。

### Handoff 动作与处理方

[`handoffs.json`](../../tests/scenes/spec/handoffs.json) 定义协议名称与 ACK 标志。
`tools/tests/scenes/test_handoff_vocabulary.py` 逐项核对 RN 与 Flutter 支持的名称和标志。

- `subscription-enabled`、`subscription-disabled` 和 `connected` 只通告状态。RN 与 Flutter 写入
  `handoff/NNN-<action>.req`（旧格式为 `handoff/<action>`）后立即继续。场景回执生成后文件仍可读取，
  直到下一份计划启动时清空目录。移动端宿主不派发这些状态标记，也不回复 ACK。步骤通过仅证明应用已写入标记。
  桌面端的 `radio-indication`、`radio-ccc-disable-reject` 和 `radio-recovery` 计划使用这些标记。
- 移动端托管 RF 通过 `publish`、`hold-arm`、`hold-verify`、`hold-release`、`hold-reject`、`drop`、
  `withdraw` 和 `resume` 控制外设。平台宿主负责 `background` 与 `activate`。命令须等待匹配的 `.ack`
  （旧格式为 `<action>-applied`）。若 `background` 合并了 `publish` 与 `activate`，宿主在后台驻留、
  发布、等待稳定及回到前台全部完成后只回复一次 ACK。
- `peer-withdraw` 和 `peer-return` 需要直连外设夹具回复 ACK。RN 与 Flutter 在写入请求前拒绝这两项及未知名称，
  移动端宿主不会为它们回复 ACK。

## 3. 上机前硬性前置条件

- **会话授权与硬件安全**：任何真机安装与射频运行均须在当前对话获得用户明确授权。严禁隐式刷写固件、复位开发板、切换被测手机蓝牙开关、强杀外部 `adb` 守护进程或关闭未知第三方应用。
- **Android 手机**：
  - USB 调试仅连接目标手机（或显式传入 `--device <serial>`），**屏幕保持点亮且已解锁**，且被测包处于停止状态。若发现运行中的进程，停止本次操作并核实其归属。
  - 候选 APK 已基于最新原生产物构建（`just ffi::android-bleng-build`；Tauri 若改过 `frontends/dashboard` 须重新打包 APK，且使用系统 `rustup` 工具链编译 Android 目标）。
  - 驱动要求 `--authorize-bluetooth-permissions`。RN 还需提供 `--app-id` 和 `--activity`。仅在获授权后使用 `--use-root`，限测试宿主权限和场景 IPC。
  - 单场景、探针和批处理均以普通 shell 身份执行 `adb shell pm install -r` 安装宿主 APK。若 Android 阻止安装或要求确认，须交由操作人员处理，禁止以 root 重试或关闭系统提示。即使请求已授权使用 root 管理权限和执行 IPC，场景和批处理复核仍要求安装回执明确记录 `use_root=false`、`test_only=false` 和 `grant=false`。
- **iPhone 真机**：
  - 屏幕点亮且已解锁（可先跑只读预检 `pixi run just apple::ios-device-doctor`）。
  - 已用本机 Xcode 开发者证书签名构建真机 `.app`（Team ID 配置于本地未跟踪的 `blengine.local.toml` `[apple].development_team`；钥匙串解锁始终由人工完成）。
- **nRF52840 Multifunction Fault v2 + BTP 外设（`dk_a` / `dk_b`）**：
  - 串口与 J-Link 序号映射在本地 `blengine.local.toml`，对应 `tests/peripherals/nrf52840/firmware/{contracts,profiles}/` 下受审的 v2 契约与 Profile。
  - 每次运行的 `--output` 必须指向**尚未存在的新目录**（同一天重跑可递增 `-a`、`-b` 后缀），驱动拒绝覆盖旧证据目录。

### 核对宿主与运行身份

三个宿主的串行监听器均在执行前将最近接纳的场景运行编号写入 `bleng-scene-claim.txt`。重启时会跳过与该编号匹配的遗留计划以及已有回执的运行。每次尝试需使用新的运行编号。接纳标记只说明开始执行，判定通过仍需核验回执和清理结果。

本机配置写入 Git 已忽略的 `blengine.local.toml`，模板名为 `blengine.local.example.toml`。签名覆盖项为 `BLENG_APPLE_DEVELOPMENT_TEAM`。广播名和读回值取自[本次会话的 profile](../../tests/peripherals/nrf52840/README.zh-CN.md)。镜像契约描述已安装的二进制。RN 和 Flutter 双设备探针、RN iOS 系统探针由 `open` 步骤接收外设名、读取 UUID 和期望字节，使用新计划前需重新构建测试宿主。

iOS 驱动以 `--bleng-test-run-id <uuid>` 启动宿主，在 `Documents/bleng-test-identity/<uuid>/` 核验原生挑战响应。批处理共用启动身份，每个场景按自身 run ID 核验回执。RN 工程位于 `tests/consumers/react-native-bleng/ios/`，scheme 为 `BlengHost`，真机产物为 `BlengHost.app`。`BLENG_TEST_NAV` 和 `BLENG_TEST_CLOSE` 是诊断日志，不能代替回执。

排查 RF 协调问题时，Apple 后端测试从 `BLENG_RF_COORDINATION` 读取协调目录。多外设配置使用 `BLENG_RF_MULTI_LINK`、`BLENG_RF_MULTI_PEERS` 和 `BLENG_RF_MULTI_FAULT`。取消控制通知使用 `dev.blengine.rf.control.` 前缀。由对应驱动生成本轮协调数据，勿复用旧令牌。

## 4. 分步执行命令

### 选择受管夹具

`scene` 和 `sequence` 必须显式指定 `--fixture-backend`；下方所有生产、quick、gate 和 full 示例均使用 `native` 与 Rust DK 输入。现在不再提供默认值，新的运行不会静默选择旧后端。`zephyr-v2` 仅保留为带 `--reference-only` 的明确标注 reference/history 回放，不属于 release 或 ABI closed-loop 门禁。A 板运行 Rust 镜像时使用[原生制品参数](../../tests/peripherals/README.zh-CN.md#使用-rust-cli-的受管场景)，省去 Zephyr 契约和端口参数。两条路径共用场景目录与 `--tier`、`--only` 顺序。核验失败立即停止，不自动切换协议。

原生批次只安装、启动一次 App 并持有一份手机租约。每个场景有独立运行 ID 和 DK 所有者。每个场景前后都通过 UART → SWD → UART 只读检查。下一个场景从已核验的关闭快照开始。释放手机会话并完成整批复验后，才发布 `index.json` 并打印其 SHA-256。保留失败时的 `failed.json` 和同级私有目录。日常反馈使用 `--tier quick`（三个场景），它明确不算门禁；合并前使用 `--tier gate`，完整验收使用 `--tier full`。[提速报告](reports/2026-12/2026-12-20-managed-speed.md)记录了六宿主 quick/full 的实测时间和独立保留的失败。

### 第 1 步 — 先跑零硬件离线门禁与 R8 混淆接缝审计

在申请手机与开发板租约前，先离线拦截所有代码、绑定漂移与 R8 裁剪问题：

```sh
pixi run just test::tools                              # 场景计划词表、BTP 外设协议与驱动守卫单测
pixi run just binding::api-parity                      # RN / Tauri / Flutter 三端 API 与错误码对齐
pixi run just react-native::formal-host-android-minify # RN R8 混淆 APK：审计 28/28 个 BlengSeam JNI 方法
pixi run just flutter::gate                            # Flutter 绑定新鲜度 + 静态分析 + 单测与组件测试
pixi run just flutter::consumer-android-minify         # Flutter R8 混淆 APK：审计 28/28 个 BlengSeam JNI 方法
pixi run just tauri::gate                              # Tauri 插件、工作台、快速开始与场景控件对齐门禁
```

### 第 2 步 — Android 真机射频（`--platform android`）

Android 系统对同一应用施加 **30 秒内最多启动 5 次扫描** 的节流限制：若背靠背手动连续触发扫描场景，第 6 次扫描会被系统静默丢弃（列表出现 0 条广播）。`managed-sequence` 已自动在高频扫描场景间插入安全冷却间隔。

```sh
# 1. 日常 quick 档（io + disconnect + write-reject；每个 Surface 分别执行）
pixi run just flutter::consumer-android-managed-sequence \
  --fixture-backend native --tier quick \
  --output .work/flutter-android-managed/$(date +%F)-quick-a <准入参数>

# 2. 单场景 scan 冒烟（--surface 可选 rn | flutter | tauri）
pixi run python -m tools.rf scene --surface flutter --platform android \
  --fixture-backend native --scene scan \
  --output .work/flutter-android-managed/$(date +%F)-scan \
  <设备 / 候选哈希 / 外设 / --authorize-* 参数，详见 --help>

# 3. 无人值守核心门禁序列（--tier gate：17 个自动化场景，不含 recovery-ten 与配对弹窗）
pixi run just react-native::formal-host-android-managed-sequence \
  --fixture-backend native --tier gate \
  --output .work/android-native-sequence/$(date +%F)-rn-a <准入参数>

pixi run just flutter::consumer-android-managed-sequence \
  --fixture-backend native --tier gate \
  --output .work/flutter-android-managed/$(date +%F)-gate-a <准入参数>

pixi run just tauri::android-managed-sequence \
  --fixture-backend native --tier gate \
  --output .work/tauri-android-managed/$(date +%F)-gate-a <准入参数>

# 4. 十轮被动断链恢复耐力验证（--only recovery-ten，或直接用 --tier full 一次跑满 18 场景）
pixi run python -m tools.rf sequence --surface flutter --platform android \
  --fixture-backend native --only recovery-ten \
  --output .work/flutter-android-managed/$(date +%F)-rec10 <准入参数>
```

### 第 3 步 — iOS 真机单会话批处理射频（`--platform ios`）

在 iOS 上，生产 `managed-sequence` 采用**单会话批处理架构**（`open_ios_session`）：整条序列只冻结、安装并启动一次签名 `.app`，只获取一次 `IosRadioLease`（`SCAN_OBSERVATION_SCOPE`）并完成一次原生身份挑战握手；随后由 Rust native fixture owner 提供受管 DK 会话，在同一进程内依次跑完所选场景，每条场景生成独立封存证据包并标记 `phone_status=borrowed`。legacy `zephyr-v2` runner 是单独的 reference/history 路径，不属于生产序列。结束时统一释放并写出 `session.json`。两个平台的整批复验见第 5 节。

```sh
# 在单一批处理会话内跑完 18 场景完整套件（--tier full）或 17 场景核心套件（--tier gate）：
pixi run just react-native::formal-host-ios-managed-sequence \
  --fixture-backend native --tier full \
  --output .work/ios-native-sequence/$(date +%F)-rn-a <准入参数>

pixi run just flutter::consumer-ios-managed-sequence \
  --fixture-backend native --tier full \
  --output .work/flutter-ios-managed/$(date +%F)-full-a <准入参数>

pixi run just tauri::ios-managed-sequence \
  --fixture-backend native --tier full \
  --output .work/tauri-ios-managed/$(date +%F)-full-a <准入参数>

# 按依赖拓扑顺序仅补跑指定场景子集（--only）：
pixi run just flutter::consumer-ios-managed-sequence \
  --fixture-backend native --only inventory-adopt,cancel-connect,recovery \
  --output .work/flutter-ios-managed/$(date +%F)-subset-a <准入参数>
```

若 iOS 序列在链路尚未断开时被人工中断（`Ctrl-C`），iOS `bluetooth-central` 后台模式可能继续维持物理连接，导致下一轮外设启动报 `fixture startup refuses an unowned connected peer` 拒绝启动。此时请仅终止本仓库测试 App（`just react-native::formal-host-ios-release-app`）、归档中断的观察租约（`python -m tools.platform.ios.radio_lease archive-observation … --authorize-archive`），待外设侧确认 `peer_present=false` 后再发起新运行。

### 第 4 步 — 交互式系统配对弹窗专项（`manual-bonding`）

`CreateBond` / `RemoveBond` 在 Android 上会弹出系统级蓝牙配对确认框并持久化配对记录，因此独立于无人值守序列之外，通过 `manual-bonding` 显式执行：

```sh
# Android：开启 BTP Just Works 可配对模式，弹窗出现后由操作者在 60 秒内点击允许配对。
# 自动完成闭环：create-bond (bonded) -> devices-bonded (yes) -> remove-bond (removed) -> devices-bonded (no)。
pixi run just react-native::formal-host-android-manual-bonding <设备与外设参数> --authorize-manual-bonding
pixi run just flutter::consumer-android-manual-bonding <设备与外设参数> --authorize-manual-bonding
pixi run just tauri::android-manual-bonding <设备与外设参数> --authorize-manual-bonding

# iOS：验证 Apple 平台对编程式 CreateBond / RemoveBond 诚实返回 bond=unsupported 与 *.not_supported 错误码。
pixi run just react-native::formal-host-ios-manual-bonding <设备与外设参数> --authorize-manual-bonding
pixi run just flutter::consumer-ios-manual-bonding <设备与外设参数> --authorize-manual-bonding
pixi run just tauri::ios-manual-bonding <设备与外设参数> --authorize-manual-bonding
```

## 5. 结果判读与封存复核规则

- **场景通过**要求应用达到计划声明的状态、外设证据吻合且 `cleanup_errors=[]`。Zephyr v2 路径在两个平台上都会在最终会话校验前打印 `scene_sequence=passed`，整批通过还要确认 `session=released` 且退出码为零。
- **首屏固定视口不得溢出**：自动化计划绝不执行手势滚动；`action-ledger` 是首屏固定视口的最底部锚点，若新增控件将其挤出屏幕，Android 驱动会立即报 `PlanError: the pinned surface overflows the screen` 失败，此时必须压缩 UI 布局而非修改计划。
- **超时绝不是合法能力回答**：平台可选能力（`auto-connect`、`request-mtu`、`connection-priority`、`gatt-cache-refresh`、`bond`）必须明确结算为 `done` 或携带 `*.not_supported` 错误码的 `unsupported`，任何超时或未分类报错均按缺陷排查。

在 `docs/testing/reports/YYYY-MM/YYYY-MM-DD-<topic>.md` 中记录候选产物摘要、手机与固件信息、逐场景结果和未执行范围。

### 离线复验

Rust 夹具会话使用 `python -m tools.rf.verify_native_mobile ROOT --managed` 和[原生复验参数](../../tests/peripherals/README.zh-CN.md#使用-rust-cli-的受管场景)。下方 `tools.rf.evidence` 命令用于 Zephyr v2 证据包。

运行 `pixi run python -m tools.rf.evidence <attempt_dir>` 复验**单个封存场景**。若 Android 或 iOS 子场景借用了批次会话，追加 `--session-root <output>/session/<session_id>`。独立场景也可用 `just react-native::formal-host-scan-verify <attempt_dir>`。
`manifest.json` 中的 `nrfix` 版本和 wheel SHA-256 必须与当前固定值一致。封存的失败记录也可能返回 `integrity_status=passed`，请另查 `status`。复验不会改变宿主门禁状态。

- **用 Python 手动复验**时，在新进程中先进入 [`tools.fixture_runtime.rf_runtime()`](../../tests/peripherals/README.zh-CN.md) 上下文，再导入依赖 SDK 的模块，并在该上下文内调用 `verify_scan_bundle()` 或会话校验函数。导入后再检查文件无法确认内存中的代码来源。
- **整批复验**时，将会话目录和所有成功子场景的证据包传给 `verify_android_session()` 或 `verify_ios_session()`。校验函数核对会话释放记录，并在同一截止时间内逐包复验。各子场景的 `run_id` 必须互异，且须借用同一会话，设备、应用和候选产物摘要均须与会话一致。仅有 `result.json` 无法证明子场景通过。
- **历史记录**缺少 wheel 身份或与当前固定值不符时，可用 `read_historical_scan_bundle()` 核对封存清单和文件哈希，无需当前 SDK。结果标为 `historical_inventory_only`，不核验现行规则或借用的会话。

### 故障证据

复验 `cancellation`、`write-reject`、`ccc-enable-reject` 和 `ccc-disable-reject` 时，查看 `driver/record.json` 中的 `peer_hold` 和 `completed_handoffs`。
[复验程序](../../tools/rf/fault_evidence.py)结合冻结的会话和被动关闭回执，核对原始 ARM 票据、挂起请求、处理决定及固件终态 STATUS，确认目标、字节和启动标识一致。
有序交接记录、分阶段回执和应用的 `action-ledger` 必须指向同一次操作。`cancellation` 中，外设完成挂起的第一笔读取（`COMMIT`），应用取消排队的第二笔读取。`write-reject` 中，首次挂起的写等待必须收到 ATT 拒绝，重试必须成功。超时或残缺记录无法证明外设拒绝了操作。

## 6. 独立移动端 RF 探针

使用 `python -m tools.rf probe` 单独验证一项行为。`scene` 和 `sequence` 从 18 场景目录中选取场景。探针独立运行，不计入 `smoke`、`gate` 或 `full`。

| `--probe` | 支持的宿主 | 通过时验证的行为 |
|---|---|---|
| `pair` | Android 和 iOS 上的 RN、Flutter、Tauri | 建立两条不同的连接。读取 A 并断开 A 后，应用仍能通过 B 的原连接读取数据。全程不涉及系统蓝牙配对。 |
| `overlap` | 同上，覆盖六种组合 | 外设挂起 B 的读取操作期间，A 能完成读取。解除挂起后，B 的原读取操作无需重试即可完成。断开 A 后 B 仍保持连接。 |
| `permission` | 仅 Android 上的 Tauri | A 已连接且读取操作挂起时，撤销 `BLUETOOTH_CONNECT` 会使 Android 终止本次绑定的测试进程。 |
| `native` | Android 和 iOS 上的 RN、Flutter、Tauri | 使用 DK A 和固定的 Rust 夹具制品。通过 `--scene` 从下列场景选择一项。 |

候选 17 和 19 的原生探针都支持以下场景。

- GATT 操作和生命周期包括 `io`、`descriptor-io`、`link-facts`、`disconnect`、`background`。
- 投递和 ATT 决定包括 `notification`、`indication`、`cancellation`、`write-reject`、`ccc-enable-reject`、`ccc-disable-reject`。
- 广播和连接管理包括 `scan`、`connect-failure`、`cancel-connect`、`auto-connect`、`inventory-adopt`。

候选 19 配合支持 `end-link` 的 CLI 还可执行 `recovery` 和 `recovery-ten`。App 在同一所有者下连续执行三轮或十轮，每轮读取成功后由夹具明确结束连接。见[恢复验证报告](reports/2026-12/2026-12-19-native-mobile-recovery.md)。

做[跨栈对照](../../tests/peripherals/README.zh-CN.md#原生矩阵与-zephyr-的对照)时，固定同一批 App 制品、手机和 DK A，将原生第六版矩阵与六份 Zephyr 受管序列配对。[候选 22 报告](reports/2026-12/2026-12-19-native-mobile-parity.md)解释了为什么两边的 `link-facts` 各自通过后，仍需比较实际写入上限。

使用[两块原生 DK](../../tests/peripherals/README.zh-CN.md#两块原生-dk)时传入两套冻结输入。[候选 23 报告](reports/2026-12/2026-12-20-native-mobile-dual-rust.md)覆盖两个独立 CLI 进程，以及两侧宿主分别退出后的复测。

Rust A 板与 Zephyr B 板并发时，参照[混合双板探针说明](../../tests/peripherals/README.zh-CN.md#混合双板探针)运行 `native-pair` 和 `native-overlap`。这两个入口复用下方的 App 计划，[12 项双板矩阵](reports/2026-12/2026-12-19-native-mobile-dual.md)与单板矩阵分别验收。

运行 `pair` 和 `overlap` 时，RN 和 Flutter 都会生成含 `dualProbe` 阶段的 harness 计划（`pair` 对应 `dual-link-survival`，`overlap` 对应 `dual-att-progress`）。`tools/rf/probe_native.py` 生成计划，并按运行 ID 严格核对步骤顺序与回执。Tauri 使用 `tools/rf/probe_tauri.py` 生成的 Dashboard 步骤。`tools/scenes/plan_schema.py` 校验常规场景计划。动态探针单独校验，常规场景（包括 Tauri harness 计划）仍不能使用 `dualProbe`。

### 运行探针

先满足第 3 节的前置条件，再将引号内的占位符替换为获授权的设备、候选产物及 `dk_a` / `dk_b` 映射对应的规范 USB 标识。每次使用新的输出目录。两种双链路探针都要求两块不同的 DK，分别租用独立串口，且禁止传入 `--authorize-revoke-connect`。所有 Android 探针均须传入 `--authorize-bluetooth-permissions --use-root`，权限范围限于测试宿主权限管理与场景 IPC。仅 `permission` 要求显式授权撤权。`permission` 和 `native` 都只使用 DK A。运行 `native` 前请按[原生移动端探针说明](../../tests/peripherals/README.zh-CN.md#使用-rust-cli-的移动端探针)核验 CLI 和镜像。

```sh
pixi run python -m tools.rf probe --surface rn --platform ios --probe pair \
  --device "<udid>" --app "<host.app>" --app-tree-sha256 "<tree-hash>" \
  --dk-a-identity "<identity-a>" --dk-b-identity "<identity-b>" \
  --authorize-install --authorize-fixture-start --output .work/probes/rn-ios-pair-a

pixi run python -m tools.rf probe --surface flutter --platform android --probe overlap \
  --device "<serial>" --apk "<host.apk>" --apk-sha256 "<apk-hash>" \
  --dk-a-identity "<identity-a>" --dk-b-identity "<identity-b>" \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/flutter-android-overlap-a

pixi run python -m tools.rf probe --surface tauri --platform android --probe permission \
  --device "<serial>" --apk "<host.apk>" --apk-sha256 "<apk-hash>" \
  --dk-a-identity "<identity-a>" --authorize-revoke-connect \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/tauri-android-permission-a
```

### 判读探针证据

将 `plan.json`、`result.json`、`manifest.json` 与会话及外设记录一并保留。失败也会封存。对于 `scope=mobile-rf-probe`，须检查 `result.json` 中的 `status=passed` 和 `cleanup_errors=[]`。`native` 的范围为 `scope=nrfix-native-mobile-probe-v1`，使用 `tools.rf.verify_native_mobile` 核对同一次启动的 Python 参考会话及前后两次 SWD 回读。详见[六个宿主的基线](reports/2026-12/2026-12-18-native-mobile.md)、[36 项探针矩阵](reports/2026-12/2026-12-19-native-mobile-rejections.md)和 [96 项整体复验](reports/2026-12/2026-12-19-native-mobile-reconnect.md)。所有探针均保留 `host_gate_status=pending`。第 5 节的场景回放命令不能认证探针结果。

- 对于 `pair` 和 `overlap`，`receipt.json` 必须与运行 ID、场景、驱动及步骤顺序一致，能区分两条连接并确认 B 存活，同时证明只读值与冻结的 profile 一致且关闭后资源归零。`overlap` 还要求外设记录同一张 B 端票据的 `hold-arm`、`hold-verify` 和 `hold-release`。
- 对于 `permission`，核对 A 端读取挂起记录、`system-start.json` 和 `permission.json`，确认原进程身份、CONNECT 已被拒绝及系统退出原因 8（`PERMISSION CHANGE`）。执行器在应答挂起确认前停止 IPC，随后在清理阶段恢复权限。常规 IPC 回执、超时、强制停止或替换进程都不能证明此次退出。进程死亡本身也不能证明资源归零。
