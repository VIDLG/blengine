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

React Native、Flutter 与 Tauri 2 共享 `tools/rf/plans.py` 中的 18 场景声明式计划、[`frontends/scene-contract/`](../../frontends/scene-contract/README.zh-CN.md) 定义的 38 字段 `run-status` + `action-ledger` 机器面词表，以及原子文件 IPC（`bleng-scene.json` / `bleng-scene-result.json`），全程零 Appium、零 WebDriverAgent、零外部 UI 注入服务。

| 表面（`--surface`） | 测试宿主目录 | 托管真机 RF 入口 | 进程内执行器 |
|---|---|---|---|
| **React Native**（`rn`） | [`tests/consumers/react-native-bleng`](../../tests/consumers/react-native-bleng/README.zh-CN.md) | `just react-native::formal-host-{android,ios}-managed-{scene,sequence}` | `src/sceneRunner.ts` + `SceneBridgeModule.kt` / iOS `Documents/` |
| **Flutter**（`flutter`） | [`tests/consumers/flutter-bleng`](../../tests/consumers/flutter-bleng/README.zh-CN.md) | `just flutter::consumer-{android,ios}-managed-{scene,sequence}` | `lib/scene/scene_runner.dart` + 原子文件 IPC |
| **Tauri 2**（`tauri`） | [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.zh-CN.md) | `just tauri::{android,ios}-managed-{scene,sequence}`（另有离线模拟门 `just tauri::{android,ios}-scenes`） | Tauri WebView + `tauri-plugin-bleng` + 原子文件 IPC |

严格区分三类证据边界：

1. **软件与模拟器门禁（`in-memory` 模拟后端）**：证明命令路由、序列化与前端状态流转正确，**绝不是 RF 证据**。
2. **真机射频门禁（`tools.rf`）**：真实手机蓝牙控制器 + 经实时鉴证的物理 nRF52840 v2 BTP 外设 + 每场景独立封存证据包（`result.json`、`manifest.json`、外设回执与手机日志）。
3. **ABI 冻结与发版准出**：仅由受审 `api-snapshots/`、`just binding::closed-loop` 与 `.plan/PLAN.md` 阶段准出条件管辖；任何单次真机通过仅作为候选事实归档于 `docs/testing/reports/`，绝不自动推导当前代码已通过或已冻结。

## 3. 上机前硬性前置条件

- **会话授权与硬件安全**：任何真机安装与射频运行均须在当前对话获得用户明确授权。严禁隐式刷写固件、复位开发板、切换被测手机蓝牙开关、强杀外部 `adb` 守护进程或关闭未知第三方应用。
- **Android 手机**：
  - USB 调试仅连接目标手机（或显式传入 `--device <serial>`），**屏幕保持点亮且已解锁**，且被测包处于停止状态（`adb -s <serial> shell am force-stop <app-id>`；驱动拒绝接管已在运行的残留进程）。
  - 候选 APK 已基于最新原生产物构建（`just ffi::android-bleng-build`；Tauri 若改过 `frontends/dashboard` 须重新打包 APK，且使用系统 `rustup` 工具链编译 Android 目标）。
  - 运行期 `BLUETOOTH_SCAN` 与 `BLUETOOTH_CONNECT` 权限已就绪（或显式传入 `--authorize-bluetooth-permissions --use-root`）。
- **iPhone 真机**：
  - 屏幕点亮且已解锁（可先跑只读预检 `pixi run just apple::ios-device-doctor`）。
  - 已用本机 Xcode 开发者证书签名构建真机 `.app`（Team ID 配置于本地未跟踪的 `blehub.local.toml` `[apple].development_team`；钥匙串解锁始终由人工完成）。
- **nRF52840 Multifunction Fault v2 + BTP 外设（`dk_a` / `dk_b`）**：
  - 串口与 J-Link 序号映射在本地 `blehub.local.toml`，对应 `tests/peripherals/nrf52840/firmware/{contracts,profiles}/` 下受审的 v2 契约与 Profile。
  - 每次运行的 `--output` 必须指向**尚未存在的新目录**（同一天重跑可递增 `-a`、`-b` 后缀），驱动拒绝覆盖旧证据目录。

## 4. 分步执行命令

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
# 1. 单场景 scan 冒烟（--surface 可选 rn | flutter | tauri）
pixi run python -m tools.rf scene --surface flutter --platform android --scene scan \
  --output .work/flutter-android-managed/$(date +%F)-scan \
  <设备 / 候选哈希 / 外设 / --authorize-* 参数，详见 --help>

# 2. 无人值守核心门禁序列（--tier gate：17 个自动化场景，不含 recovery-ten 与配对弹窗）
pixi run just react-native::formal-host-android-managed-sequence --tier gate \
  --output .work/android-native-sequence/$(date +%F)-rn-a <准入参数>

pixi run just flutter::consumer-android-managed-sequence --tier gate \
  --output .work/flutter-android-managed/$(date +%F)-gate-a <准入参数>

pixi run just tauri::android-managed-sequence --tier gate \
  --output .work/tauri-android-managed/$(date +%F)-gate-a <准入参数>

# 3. 十轮被动断链恢复耐力验证（--only recovery-ten，或直接用 --tier full 一次跑满 18 场景）
pixi run python -m tools.rf sequence --surface flutter --platform android \
  --only recovery-ten --output .work/flutter-android-managed/$(date +%F)-rec10 <准入参数>
```

### 第 3 步 — iOS 真机单会话批处理射频（`--platform ios`）

在 iOS 上，`managed-sequence` 采用**单会话批处理架构**（`open_ios_session`）：整条序列只冻结、安装并启动一次签名 `.app`，只获取一次 `IosRadioLease`（`SCAN_OBSERVATION_SCOPE`）并完成一次原生身份挑战握手；随后在同一进程内依次跑完所选场景（每条场景仍拥有独立的 `DirectFixture` 外设会话与独立封存证据包，标记 `phone_status=borrowed`），结束时统一释放并写出 `session.json`，由 `verify_ios_session(session, bundles)` 联合校验会话与全部子场景证据包。

```sh
# 在单一批处理会话内跑完 18 场景完整套件（--tier full）或 17 场景核心套件（--tier gate）：
pixi run just react-native::formal-host-ios-managed-sequence --tier full \
  --output .work/ios-native-sequence/$(date +%F)-rn-a <准入参数>

pixi run just flutter::consumer-ios-managed-sequence --tier full \
  --output .work/flutter-ios-managed/$(date +%F)-full-a <准入参数>

pixi run just tauri::ios-managed-sequence --tier full \
  --output .work/tauri-ios-managed/$(date +%F)-full-a <准入参数>

# 按依赖拓扑顺序仅补跑指定场景子集（--only）：
pixi run just flutter::consumer-ios-managed-sequence \
  --only inventory-adopt,cancel-connect,recovery \
  --output .work/flutter-ios-managed/$(date +%F)-subset <准入参数>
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

- **`scene=passed` / `scene_sequence=passed`**：表示应用机器面精确到达计划声明的每一步状态、BTP 外设侧回执（含 `write-reject`、`ccc-*-reject`、`cancellation` 与 `recovery` 的故障钩子命中记录）完全吻合，且宿主清理阶段 `cleanup_errors=[]`。
- **首屏固定视口不得溢出**：自动化计划绝不执行手势滚动；`action-ledger` 是首屏固定视口的最底部锚点，若新增控件将其挤出屏幕，Android 驱动会立即报 `PlanError: the pinned surface overflows the screen` 失败，此时必须压缩 UI 布局而非修改计划。
- **超时绝不是合法能力回答**：平台可选能力（`auto-connect`、`request-mtu`、`connection-priority`、`gatt-cache-refresh`、`bond`）必须明确结算为 `done` 或携带 `*.not_supported` 错误码的 `unsupported`，任何超时或未分类报错均按缺陷排查。
- **离线证据包复核与报告归档**：运行 `pixi run python -m tools.rf.evidence <attempt_dir>`（或 `just react-native::formal-host-scan-verify <attempt_dir>`）可在零硬件条件下离线复核哈希与回执完整性。实测完成后按规范写入 `docs/testing/reports/YYYY-MM/YYYY-MM-DD-<topic>.md`，记录候选二进制哈希、手机与固件信息、逐场景结果以及**明确未执行的范围**。
