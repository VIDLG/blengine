# 移动端 3×2 进程内射频场景链路（React Native / Flutter / Tauri × Android / iOS）

[English](mobile-scene-lanes.md) · [简体中文](mobile-scene-lanes.zh-CN.md)

本文说明三大跨端框架在 Android 与 iOS 上的统一 **3×2 进程内真机射频（RF）场景链路**如何运作、各层验证证明什么边界，以及接上物理手机与 **nRF52840 Rust/Embassy（`nrfix`）** 外设后的标准执行顺序。

## 1. 标准执行顺序总览

```mermaid
flowchart LR
    S1["1. 离线门禁与 R8 审计"] --> S2["2. 亮屏解锁与外设预检"]
    S2 --> S3["3. 单场景 scan 冒烟"]
    S3 --> S4["4. 核心序列 (17 场景)"]
    S4 --> S5["5. 十轮断链恢复验证"]
    S5 --> S6["6. 离线证据验签 (just rf::verify)"]
```

## 2. 三条跨端表面共用一套 `tools.rf` 18 场景内核

React Native、Flutter 与 Tauri 2 共享 `tools/rf/plans.py` 中的 18 场景声明式计划、[`frontends/scene-contract/`](../../frontends/scene-contract/README.zh-CN.md) 定义的 42 字段 `run-status` + `action-ledger` 机器面词表，以及原子文件 IPC（`bleng-scene.json` / `bleng-scene-receipt-<run_id>.json`），全程零 Appium、零 WebDriverAgent、零外部 UI 注入服务。

| 表面（`--surface`） | 测试宿主目录 | 托管真机 RF 入口 | 进程内执行器 |
|---|---|---|---|
| **React Native**（`rn`） | [`tests/consumers/react-native-bleng`](../../tests/consumers/react-native-bleng/README.zh-CN.md) | `just rf::{scene,sequence} rn {android,ios}` | `src/sceneRunner.ts` + `SceneBridgeModule.kt` / iOS `Documents/` |
| **Flutter**（`flutter`） | [`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.zh-CN.md) | `just rf::{scene,sequence} flutter {android,ios}` | `lib/scene/scene_runner.dart` + 原子文件 IPC |
| **Tauri 2**（`tauri`） | [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.zh-CN.md) | `just rf::{scene,sequence} tauri {android,ios}`（另有离线模拟门 `just tauri::{android,ios}-scenes`） | Tauri WebView + `tauri-plugin-bleng` + 原子文件 IPC |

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
- 移动端托管 RF 通过 `publish`、`hold-arm`、`hold-verify`、`hold-release`、`hold-reject`、`drop`、
  `withdraw` 和 `resume` 控制外设。平台宿主负责 `background` 与 `activate`。命令须等待匹配的 `.ack`
  （旧格式为 `<action>-applied`）。若 `background` 合并了 `publish` 与 `activate`，宿主在后台驻留、
  发布、等待稳定及回到前台全部完成后只回复一次 ACK。
- 未知或已退役的交接动作名称会在写入请求前被 RN 与 Flutter 直接拒绝。

## 3. 上机前硬性前置条件

- **会话授权与硬件安全**：任何真机安装与射频运行均须在当前对话获得用户明确授权。严禁隐式刷写固件、复位开发板、切换被测手机蓝牙开关、强杀外部 `adb` 守护进程或关闭未知第三方应用。
- **Android 手机**：
  - USB 调试仅连接目标手机（或显式传入 `--device <serial>`），**屏幕保持点亮且已解锁**，且被测包处于停止状态。若发现运行中的进程，停止本次操作并核实其归属。
  - 候选 APK 已基于最新原生产物构建（`just ffi::android-bleng-build`；Tauri 若改过 `frontends/dashboard` 须重新打包 APK，且使用系统 `rustup` 工具链编译 Android 目标）。
  - 所有 Android 表面（`rn`、`flutter`、`tauri`）均须传入 `--authorize-bluetooth-permissions`、`--app-id` 和 `--activity`。仅在获授权后使用 `--use-root`，限测试宿主权限和场景 IPC。
  - 单场景、探针和批处理均以普通 shell 身份执行 `adb shell pm install -r` 安装宿主 APK。若 Android 阻止安装或要求确认，须交由操作人员处理，禁止以 root 重试或关闭系统提示。即使请求已授权使用 root 管理权限和执行 IPC，场景和批处理复核仍要求安装回执明确记录 `use_root=false`、`test_only=false` 和 `grant=false`。
- **iPhone 真机**：
  - 屏幕点亮且已解锁（可先跑只读预检 `pixi run just apple::ios-device-doctor`）。
  - 已用本机 Xcode 开发者证书签名构建真机 `.app`（Team ID 配置于本地未跟踪的 `blengine.local.toml` `[apple].development_team`；钥匙串解锁始终由人工完成）。
- **nRF52840 Rust/Embassy（`nrfix`）外设（`dk_a` / `dk_b`）**：
  - 串口与 J-Link 序号映射在本地 `blengine.local.toml`，对应固定固件 manifest 与 `tests/peripherals/nrf52840/firmware/profiles/` 下冻结的 Profile。
  - 每次运行的 `--output` 必须指向**尚未存在的新目录**（同一天重跑可递增 `-a`、`-b` 后缀），驱动拒绝覆盖旧证据目录。

### 核对宿主与运行身份

三个宿主的串行监听器均在执行前将最近接纳的场景运行编号写入 `bleng-scene-claim.txt`。重启时会跳过与该编号匹配的遗留计划以及已有回执的运行。每次尝试需使用新的运行编号。接纳标记只说明开始执行，判定通过仍需核验回执和清理结果。

本机配置写入 Git 已忽略的 `blengine.local.toml`，模板名为 `blengine.local.example.toml`。签名覆盖项为 `BLENG_APPLE_DEVELOPMENT_TEAM`。广播名和读回值取自[本次会话的 profile](../../tests/peripherals/nrf52840/README.zh-CN.md)。镜像契约描述已安装的二进制。RN 和 Flutter 双设备探针、RN iOS 系统探针由 `open` 步骤接收外设名、读取 UUID 和期望字节，使用新计划前需重新构建测试宿主。RF 测试宿主不得硬编码 UUID、广播名或句柄，一律从本次会话的 profile 派生。

iOS 驱动以 `--bleng-test-run-id <uuid>` 启动宿主，在 `Documents/bleng-test-identity/<uuid>/` 核验原生挑战响应。批处理共用启动身份，每个场景按自身 run ID 核验回执。RN 工程位于 `tests/consumers/react-native-bleng/ios/`，scheme 为 `BlengHost`，真机产物为 `BlengHost.app`。`BLENG_TEST_NAV` 和 `BLENG_TEST_CLOSE` 是诊断日志，不能代替回执。

排查 RF 协调问题时，Apple 后端测试从 `BLENG_RF_COORDINATION` 读取协调目录。多外设配置使用 `BLENG_RF_MULTI_LINK`、`BLENG_RF_MULTI_PEERS` 和 `BLENG_RF_MULTI_FAULT`。取消控制通知使用 `dev.blengine.rf.control.` 前缀。由对应驱动生成本轮协调数据，勿复用旧令牌。

## 4. 分步执行命令

### 选择受管夹具

`scene` 和 `sequence` 必须显式指定 `--fixture-backend native` 与 Rust DK 输入（`zephyr-v2` 与 `--reference-only` 已正式退役），不提供默认后端。A 板运行 Rust 镜像时使用[原生制品参数](../../tests/peripherals/README.zh-CN.md#使用-rust-cli-的受管场景)。核验失败立即停止，不自动切换协议。

原生批次只安装、启动一次 App 并持有一份手机租约。每个场景有独立运行 ID 和 DK 所有者。会话开始前与收尾后各执行一次 `nrfix inspect` 空闲鉴证，每个子场景在 `WireInspection` 归零后封存 `<scene>/bundle.json`。释放手机会话并完成整批自检后，封存 `session.json` 并打印 `managed_native=passed`。日常反馈使用 `--tier quick`（三个场景），它明确不算门禁；合并前使用 `--tier gate`，完整验收使用 `--tier full`。[提速报告](reports/2026-12/2026-12-20-managed-speed.md)记录了六宿主 quick/full 的实测时间和独立保留的失败。

### 第 1 步 — 先跑零硬件离线门禁与 R8 混淆接缝审计

在申请手机与开发板租约前，先离线拦截所有代码、绑定漂移与 R8 裁剪问题：

```sh
pixi run just test::tools                              # 场景计划词表、nrfix 外设协议与驱动守卫单测
pixi run just binding::api-parity                      # RN / Tauri / Flutter 三端 API 与错误码对齐
pixi run just react-native::formal-host-android-minify # RN R8 混淆 APK：审计 33/33 个 BlengSeam JNI 方法
pixi run just flutter::gate                            # Flutter 绑定新鲜度 + 静态分析 + 单测与组件测试
pixi run just flutter::consumer-android-minify         # Flutter R8 混淆 APK：审计 33/33 个 BlengSeam JNI 方法
pixi run just tauri::gate                              # Tauri 插件、工作台、快速开始与场景控件对齐门禁
```

### 第 2 步 — Android 真机射频（`--platform android`）

Android 系统对同一应用施加 **30 秒内最多启动 5 次扫描** 的节流限制：若背靠背手动连续触发扫描场景，第 6 次扫描会被系统静默丢弃（列表出现 0 条广播）。`just rf::sequence` 已自动在高频扫描场景间插入安全冷却间隔。注意 `just rf::{scene,sequence}` 会自动注入 `--fixture-backend native`，直接调用 `python -m tools.rf {scene,sequence}` 时仍须显式传入。

```sh
# 1. 日常 quick 档（io + disconnect + write-reject；每个 Surface 分别执行）
pixi run just rf::sequence flutter android \
  --tier quick \
  --output .work/flutter-android-managed/$(date +%F)-quick-a <准入参数>

# 2. 单场景 scan 冒烟（--surface 可选 rn | flutter | tauri）
pixi run python -m tools.rf scene --surface flutter --platform android \
  --fixture-backend native --scene scan \
  --output .work/flutter-android-managed/$(date +%F)-scan \
  <设备 / 候选哈希 / 外设 / --authorize-* 参数，详见 --help>

# 3. 无人值守核心门禁序列（--tier gate：17 个自动化场景，不含 recovery-ten）
pixi run just rf::sequence rn android \
  --tier gate \
  --output .work/android-native-sequence/$(date +%F)-rn-a <准入参数>

pixi run just rf::sequence flutter android \
  --tier gate \
  --output .work/flutter-android-managed/$(date +%F)-gate-a <准入参数>

pixi run just rf::sequence tauri android \
  --tier gate \
  --output .work/tauri-android-managed/$(date +%F)-gate-a <准入参数>

# 4. 十轮被动断链恢复耐力验证（--only recovery-ten，或直接用 --tier full 一次跑满 18 场景）
pixi run python -m tools.rf sequence --surface flutter --platform android \
  --fixture-backend native --only recovery-ten \
  --output .work/flutter-android-managed/$(date +%F)-rec10 <准入参数>
```

### 第 3 步 — iOS 真机单会话批处理射频（`--platform ios`）

在 iOS 上，生产 `just rf::sequence` 采用**单会话批处理架构**（`open_ios_session`）：整条序列只冻结、安装并启动一次签名 `.app`，只获取一次 `IosRadioLease`（`SCAN_OBSERVATION_SCOPE`）并完成一次原生身份挑战握手；随后每条场景由单轨 `NrfixGattController`（`nrfix gatt`）打开独立 DK 会话并写出封存证据包（`<scene>/bundle.json`）；序列收尾时记录后置 `nrfix inspect` 空闲证明与单次手机释放到 `session.json`。双端离线复验见第 5 节。

```sh
# 在单一批处理会话内跑完 18 场景完整套件（--tier full）或 17 场景核心套件（--tier gate）：
pixi run just rf::sequence rn ios \
  --tier full \
  --output .work/ios-native-sequence/$(date +%F)-rn-a <准入参数>

pixi run just rf::sequence flutter ios \
  --tier full \
  --output .work/flutter-ios-managed/$(date +%F)-full-a <准入参数>

pixi run just rf::sequence tauri ios \
  --tier full \
  --output .work/tauri-ios-managed/$(date +%F)-full-a <准入参数>

# 按依赖拓扑顺序仅补跑指定场景子集（--only）：
pixi run just rf::sequence flutter ios \
  --only inventory-adopt,cancel-connect,recovery \
  --output .work/flutter-ios-managed/$(date +%F)-subset-a <准入参数>
```

若 iOS 序列在链路尚未断开时被人工中断（`Ctrl-C`），iOS `bluetooth-central` 后台模式可能继续维持物理连接，导致下一轮外设启动报 `fixture startup refuses an unowned connected peer` 拒绝启动。此时请仅终止本仓库测试 App（`just react-native::formal-host-ios-release-app`）、归档中断的观察租约（`python -m tools.platform.ios.radio_lease archive-observation … --authorize-archive`），待外设侧确认 `peer_present=false` 后再发起新运行。

## 5. 结果判读与封存复核规则

- **场景通过**要求应用达到计划声明的状态、单轨 `nrfix gatt` 结束后的 `WireInspection` 归零空闲（`mode == 0`、`active_connections == 0`、`active_fault_rules == 0`）且 `cleanup_errors=[]`。`managed_native` 完成封存与自检后打印 `managed_native=passed`。
- **首屏固定视口不得溢出**：自动化计划绝不执行手势滚动；`action-ledger` 是首屏固定视口的最底部锚点，若新增控件将其挤出屏幕，Android 驱动会立即报 `PlanError: the pinned surface overflows the screen` 失败，此时必须压缩 UI 布局而非修改计划。
- **超时绝不是合法能力回答**：平台可选能力（`auto-connect`、`request-mtu`、`phy-query`、`phy-request`、`connection-priority`、`gatt-cache-refresh`、`bond`）必须明确结算为 `done` 或携带 `*.not_supported` 错误码的 `unsupported`，任何超时或未分类报错均按缺陷排查。

在 `docs/testing/reports/YYYY-MM/YYYY-MM-DD-<topic>.md` 中记录候选产物摘要、手机与固件信息、逐场景结果和未执行范围。

### 离线复验

运行 `pixi run python -m tools.rf.evidence <scene_or_session_dir>`（或 `just rf::verify <dir>`）即可对**单个封存场景**（`bundle.json`）或**整批序列**（`session.json` + 全部子场景 `bundle.json`）执行失败即闭环（fail-closed）离线复验，校验内容包括：

- 通过 `tools.fixture_runtime.rf_runtime()` 校验当前固定的纯 Rust PyO3 `nrfix` wheel；
- 逐场景核对由 SHA-256 固定的 `driver/record.json`、应用回执与 `fixture.json`，以及运行身份、标准观测轨迹和关闭时的空闲证明；
- 整批复验还要核对子场景 `run_id` 互异、执行顺序符合选择、手机已释放，以及前置检测、各场景关闭检测与后置检测的 `image_sha256` 和 `profile_sha256` 一致；
- 故障场景还要核对下述单连接及操作证据。单个场景包不能证明整批的前后置检测或手机释放。

### 故障证据

四类故障场景都要按摘要匹配冻结 Profile，重建预期计划，核对完整 App 执行步骤，从原始回执重新切出阶段并复用在线逻辑推导观察结果，最后与封存内容比较。只核对哈希和拓扑快照，不能证明实际发生了拒绝、恢复或收值。

**每个故障场景只允许一次连接。** 仅 `cancellation`、`write-reject`、`ccc-enable-reject` 和 `ccc-disable-reject` 使用 `nrfix gatt --persistent false`。按 `nrfix` 默认的持续会话行为，DK 断链后会恢复广播，新连接可在同一 `generation` 内复用 `conn_id`。这两个字段只能标识租约中的连接槽，不能唯一标识一次连接。关闭持续广播后，DK 断链即回到空闲态；即使两个编号完全相同，[控制器](../../tests/peripherals/nrf52840/nrfix_controller.py)也拒绝第二个 `peer-connected`。其他场景（包括 `recovery` 和 `recovery-ten`）保留自动恢复广播的行为。`fixture.json` 中的 `persistent: false` 是 JSON 布尔值，记录宿主启动选项，不是外设回传的字段。

[运行时检查](../../tools/rf/peer_hold.py)与[离线核验器](../../tools/rf/evidence.py)对 `driver/record.json` 中的 `peer_hold` 使用同一套规则：

- 脱敏的 `connected`、`held` 和 `terminal` 必须对应同一 `conn_id` 和租约 `generation`，`timestamp_us` 不得倒退。挂起事件、完成事件与宿主的 hold 动作必须使用同一 `seq`。`arm-fault` 与 `resolve-fault` 各自需要 ACK；ACK 只标识命令，不能证明射频结果，解决命令的 ACK 和终态允许任一先到。
- 核对 `fault-held.operation` 的实际操作，按本轮检测的 `handles` 将角色映射到目标句柄。CCC 写入的目标是 CCCD，不是特征值。核对 `value_len`：读取为零，写入为声明的载荷长度，CCC 为两字节。`requested_hex` 仅表示请求意图（`value_capture: "length-only"`），`nrfix-gatt-v1` 事件不回传挂起请求的实际字节。
- `fault-completed` 的 `decision`、数字 `outcome` 和 `att_code` 必须一致。`cancellation` 中，外设提交第一笔读取（`commit`、`1`、`0`），应用取消排队的第二笔读取。三个拒绝场景要求 `reject`、`2`、`14`。超时不能证明外设拒绝了操作。

[场景观测模块](../../tools/rf/observations/)单独核对应用的分阶段回执和 `action-ledger`。在 `write-reject` 中，首次挂起的写等待必须以外设给出的 ATT 状态失败，原值保持不变；重试必须成功，且读回值与写入内容一致。

离线复验核对 `session_id`，将 `completed_handoffs` 与 `fixture.json` 中有序的 `host_actions` 逐项核对，将冻结的 `fault_target` 与应用拓扑及写入场景的输入对照，并检查 `advertising_event` 与 `closing_inspection` 的 `generation` 和 `database_epoch` 一致。包含故障场景的批次还要求前置检测、故障场景关闭检测与后置检测的句柄表一致。每个场景开启一个 DK 租约，代次递增一次（回绕跳过零）；`inspect` 不推进代次。

失败记录和历史候选证据原样保留。缺少必要证据的旧包不能通过当前核验，不得补写字段或复用输出目录。

## 6. 独立移动端 RF 探针

使用 `python -m tools.rf probe` 单独验证一项行为。`scene` 和 `sequence` 从 18 场景目录中选取场景。探针独立运行，不计入 `smoke`、`gate` 或 `full`。

| `--probe` | 支持的宿主 | 通过时验证的行为 |
|---|---|---|
| `pair` | Android 和 iOS 上的 RN、Flutter、Tauri | 建立两条不同的连接。读取 A 并断开 A 后，应用仍能通过 B 的原连接读取数据。全程不涉及系统蓝牙配对。 |
| `overlap` | 同上，覆盖六种组合 | 外设挂起 B 的读取操作期间，A 能完成读取。解除挂起后，B 的原读取操作无需重试即可完成。断开 A 后 B 仍保持连接。 |
| `permission` | 仅 Android 上的 Tauri | A 已连接且读取操作挂起时，撤销 `BLUETOOTH_CONNECT` 会使 Android 终止本次绑定的测试进程。 |

单场景真机验证直接通过 `python -m tools.rf scene --fixture-backend native --scene <name> …` 运行（完整支持全部 18 个目录场景，含 `recovery` 与 `recovery-ten`）。

使用[两块原生 DK](../../tests/peripherals/README.zh-CN.md)时，在 `blengine.local.toml` 中配置 `dk_a` 与 `dk_b`，并传入 `--native-cli <cli> <sha256>` 以及两套冻结清单（`--manifest-a <path> <sha256>` 与 `--manifest-b <path> <sha256>`）。

运行 `pair` 和 `overlap` 时，RN 和 Flutter 都会生成含 `dualProbe` 阶段的 harness 计划（`pair` 对应 `dual-link-survival`，`overlap` 对应 `dual-att-progress`）。`tools/rf/probe_native.py` 生成计划，并按运行 ID 严格核对步骤顺序与回执。Tauri 使用 `tools/rf/probe_tauri.py` 生成的 Dashboard 步骤。`tools/scenes/plan_schema.py` 校验常规场景计划。动态探针单独校验，常规场景（包括 Tauri harness 计划）仍不能使用 `dualProbe`。

### 运行探针

先满足第 3 节的前置条件，再将引号内的占位符替换为获授权的设备、候选产物及固定 `nrfix` CLI / manifest 摘要（DK 串口与 J-Link 序号从 `blengine.local.toml` 或 `--config` 解析）。每次使用新的输出目录。双链路探针（`pair`、`overlap`）要求两块不同的 DK 分别租用独立串口（同时传入 `--manifest-a` 与 `--manifest-b`）。所有 Android 探针均须传入 `--app-id`、`--activity` 以及 `--authorize-bluetooth-permissions --use-root`（权限范围限于测试宿主权限管理与场景 IPC）。所有 iOS 探针均须传入 `--team` 与 `--identity`。`permission` 只使用 DK A。

```sh
pixi run python -m tools.rf probe --surface rn --platform ios --probe pair \
  --device "<udid>" --app "<host.app>" --app-tree-sha256 "<tree-hash>" \
  --team "<team-id>" --identity "<Apple Development: ...>" \
  --native-cli "<nrfix>" "<cli-sha256>" \
  --manifest-a "<manifest-a.json>" "<manifest-a-sha256>" \
  --manifest-b "<manifest-b.json>" "<manifest-b-sha256>" \
  --authorize-install --authorize-fixture-start --output .work/probes/rn-ios-pair-a

pixi run python -m tools.rf probe --surface flutter --platform android --probe overlap \
  --device "<serial>" --apk "<host.apk>" --apk-sha256 "<apk-hash>" \
  --app-id "<app-id>" --activity "<activity>" \
  --native-cli "<nrfix>" "<cli-sha256>" \
  --manifest-a "<manifest-a.json>" "<manifest-a-sha256>" \
  --manifest-b "<manifest-b.json>" "<manifest-b-sha256>" \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/flutter-android-overlap-a

pixi run python -m tools.rf probe --surface tauri --platform android --probe permission \
  --device "<serial>" --apk "<host.apk>" --apk-sha256 "<apk-hash>" \
  --app-id "<app-id>" --activity "<activity>" \
  --native-cli "<nrfix>" "<cli-sha256>" \
  --manifest-a "<manifest-a.json>" "<manifest-a-sha256>" \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/tauri-android-permission-a
```

### 判读探针证据

将 `plan.json`、`receipt.json` 与 `probe-result.json`（含 DK-A/DK-B 干净关闭的 `WireInspection`）一并保留。探针独立于 18 场景 `smoke` / `gate` / `full` 序列之外运行，均保留 `host_gate_status=pending`，第 5 节的场景复验命令不用于认证探针。

- 对于 `pair` 和 `overlap`，`receipt.json` 必须与运行 ID、场景、驱动及步骤顺序一致，能区分两条连接并确认 B 存活，同时证明只读值与冻结的 profile 一致且关闭后资源归零。`overlap` 还要求外设记录同一张 B 端票据的 `hold-arm`、`hold-verify` 和 `hold-release`。
- 对于 `permission`，核对 A 端读取挂起记录、`system-start.json` 和 `permission.json`，确认原进程身份、CONNECT 已被拒绝及系统退出原因 8（`PERMISSION CHANGE`）。执行器在应答挂起确认前停止 IPC，随后在清理阶段恢复权限。常规 IPC 回执、超时、强制停止或替换进程都不能证明此次退出。进程死亡本身也不能证明资源归零。
