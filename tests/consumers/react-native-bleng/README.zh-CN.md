# `tests/consumers/react-native-bleng` — 正式 React Native 消费者与真机射频宿主

[English](README.md) · [简体中文](README.zh-CN.md)

面向 [`@blengine/react-native-bleng`](../../../integrations/react-native-bleng/README.zh-CN.md) 的唯一自包含下游测试工作台与真机射频（RF）宿主。它严格通过公开包边界与预编译原生二进制通道（iOS `BlengFfiNative.xcframework`、Android `dev.blengine:bleng` AAR）接入，不依赖任何内部 Rust crate 或已退役的过渡探针。

## 架构与四层验证职责

```mermaid
flowchart LR
    subgraph Host["Python 宿主 (tools.rf)"]
        DRV["进程内场景驱动"]
        FIX["NrfixGattController (nrfix gatt)"]
    end

    subgraph App["正式 RN 宿主应用"]
        IPC["文件 IPC 与身份挑战"]
        SCN["src/sceneRunner.ts"]
        UI["固定视口机器面 UI"]
        PKG["react-native-bleng"]
    end

    DRV -->|"bleng-scene.json"| IPC
    IPC --> SCN
    SCN --> UI
    UI --> PKG
    FIX <-->|"真实蓝牙射频"| PKG
```

| 验证层 | 执行入口 | 验证内容与证据边界 |
|---|---|---|
| **1. 前端 UI 与状态机单测（Jest）** | `just react-native::formal-host-test` | 仅 Mock 公开入口 `createBlengCentral()`（`src/**/*.test.[jt]s?(x)`）：覆盖非就绪蓝牙快照、扫描/连接独立授权、生命周期点击互斥、`Tests → Current run → Evidence` 切页状态隔离、32 条有界证据摘要、单次扫描回执消费与 `closedWithError` 诚实呈现。 |
| **2. 离线编译、R8 混淆与 SwiftPM 门禁** | `formal-host-check`、`formal-host-android-minify`、`formal-host-ios-build` | TS 类型与 Android Autolinking 校验、强制开启 R8 混淆构建 Release APK 并扫描 DEX 校验 `BlengSeam` 30/30 个 JNI 入口存活、RN 0.89+ SwiftPM 离线自动链接同步（`setup-apple-spm.js update`）及无签名 iOS 模拟器 `build-for-testing`。 |
| **3. 原生 JSI 桥接与引擎重载门禁** | `formal-host-android-engine-reload`、`formal-host-android-companion-presence`、`formal-host-ios-native-test`、`formal-host-ios-ui-test` | 验证真实 `ReactHost.reload()` / `RCTHost` 销毁时旧 Owner 在 10 秒预算内退役且不阻塞新会话、Android `CompanionDeviceService` 在场状态流转，以及 Hermes JSI 宿主对象挂载。 |
| **4. 托管 18 场景真机射频链路** | `formal-host-{android,ios}-managed-{scene,sequence}` | 物理 Android 手机或签名 iPhone 对接经实时鉴证的 **Rust/Embassy `nrfix` nRF52840** 外设，通过进程内原子文件 IPC 驱动（零 Appium / WebDriverAgent / XCTest UI 服务），每场景产出可离线复核的 v2 封存证据包（`bundle.json` / `session.json`）。 |

## 工作台 UI 与固定视口机器面契约

`App`、`CommandConsole`、`ProbeConsole` 和 `ManualScan` 使用[共享 React Strict DOM 组件](../../../frontends/workbench-ui/README.zh-CN.md)
展示会话导航、初始化快照、固定状态、命令行、操作结果和观察历史。JSI、Owner 重置与退役、命令准入和注册仍归宿主。
样本文本不会产生第二条连接路径。安全区、收起键盘的标题、不合并子节点的无障碍容器、`TextInput` 和有界滚动视口保持原生。

Metro 和 Jest 都使用 RSD 原生入口。测试用 `await userEvent.press(button)` 走原生按压序列，包括禁用控件。
原生 `testID`、选中态、紧凑标签和命令顺序的断言与进程内注册表测试相互独立。

- **单一会话高于导航切换（`Tests → Current run → Evidence`）**：页面切换仅改变展示视图，绝不隐式创建 Owner、提交蓝牙命令、取消等待或清空当前证据。非终态关闭失败保留同一 Owner 供显式重试；终态清理异常显示 `closedWithError`，绝不伪装成资源归零。
- **有界内存态证据保留**：`Evidence` 最多保留最近 32 条动作记录（附显式省略计数）并在 `close()` 后保留初始化快照；`Current run` 最多持有 8 个特征能力句柄与 16 字节负载前缀，防止 UI 状态钉死无界原生对象。
- **跨端共享控件词表（`src/ids.ts` 与 `frontends/scene-contract/`）**：所有自动化断言节点（`run-status`、`action-ledger`、`notify-latest` 等）固定渲染在首屏视口内，绝不依赖手势滚动（由离线测试 `tools/tests/rf/test_workbench_ids.py` 与 Android 运行时视口溢出检查双重守卫）。

## 原生候选身份绑定与硬件租约组合

托管 RF 驱动（`tools/rf/android_session.py` 与 `tools/rf/ios_runner.py`）同时组合独占手机租约、单轨 `NrfixGattController`（`nrfix gatt`）以及失败即封闭的原生候选身份绑定（`*CandidateOwner.bind_native()`）：

| 平台 | 宿主如何证明被测进程确系当前受审二进制 |
|---|---|
| **Android** | 每次检查实时读取唯一包 UID、`--user 0` 与已安装单文件 `base.apk` 的 SHA-256 并比对 `--apk-sha256`（权限拒绝、Split APK、哈希不符或已有残留进程均直接失败拒绝接管）。 |
| **iOS** | 绑定受管 `devicectl` 安装/启动回执（`--app-tree-sha256`）、CoreDevice PID/可执行路径与纯原生挑战-响应随机数（启动参数 `--bleng-test-run-id <UUID>`，经 `Documents/bleng-test-identity/<runId>/` 与命名空间 Darwin 通知握手，不向 JS 暴露且跨 RN 重载保持不变）。批量序列开启单一 `IosRadioLease`（`SCAN_OBSERVATION_SCOPE`），结束时由 `verify_ios_session` 联合核验会话与各场景证据包。 |

## 托管 18 场景真机射频目录

通过 `pixi run just react-native::formal-host-{android,ios}-managed-{scene,sequence}` 执行（与 Flutter、Tauri 共用 `tools/rf/plans.py` 同一套 18 场景规格）：

| 场景名 | 验证的蓝牙与引擎契约 |
|---|---|
| `scan` | 有界手动扫描启动回执、单次拉取一条广播与显式停止回执 |
| `notification` / `indication` | 订阅使能回执携带平台真实生效模式，以及外设主动发包送达 App |
| `background` | 物理连接与活跃通知订阅跨越系统退后台/回前台周期不丢失 |
| `io` | 特征读 → 写（带响应与无响应）→ 读回校验（区分本地写回执与对端存储值）→ RSSI 读取 |
| `link-facts` | MTU 查询/请求、连接优先级与 GATT 缓存刷新（或平台诚实返回 `not_supported`） |
| `disconnect` | 调用方主动断链（`requested` 归因）、关联订阅自动退役与链路控件撤回 |
| `descriptor-io` | 订阅完整生命周期内对端 CCCD 描述符的独立读写验证（`off → on → cleared → written back`） |
| `inventory-adopt` | `connected`/`bonded`/`companion` 设备清点、`adoptPeripheral` + `adoptPlatform` 认领、断链与免扫描直接重连 |
| `connect-failure` | 对端无法应答的连接明确结算为类型化失败，而非挂起至超时 |
| `cancel-connect` | 对端静默期间取消在途连接，恢复广播后静默观察窗口内绝不产生幽灵连接 |
| `auto-connect` | 常驻自动连接仅在撤回的外设重新广播后建链（不支持的平台诚实返回 `not_supported`） |
| `cancellation` | `nrfix` 故障钩子挂起在途读请求时取消排队中的第二条读请求，随后验证链路正常恢复 |
| `write-reject` | 固件精准拒绝指定写请求（`ATT 0x0E`），对端原值不变，解除后重试写入成功 |
| `ccc-enable-reject` | 固件拒绝 CCCD 使能时订阅干净失败；解除故障后重试订阅并正常收包 |
| `ccc-disable-reject` | 固件拒绝 CCCD 关闭时原订阅继续收包不断流；解除故障后重试关闭成功 |
| `recovery` / `recovery-ten` | 同一 Owner 连续执行 3 / 10 轮：扫描 → 建链 → GATT 发现 → 读取 → 对端主动断链（`unrequested` 归因）并重广播恢复 |

涉及系统配对弹窗的 `CreateBond` / `RemoveBond`（iOS 验证 `not_supported` 拒绝）独立由 `formal-host-{android,ios}-manual-bonding` 执行，避免阻塞无人值守序列。

## 常用构建与验证命令

```sh
# 1. 显式安装锁定的 npm 依赖（首次检出或锁文件更新时执行）：
pixi run just react-native::formal-host-install

# 2. 日常离线检查、Jest 测试、R8 混淆审计与模拟器编译门禁：
pixi run just react-native::formal-host-check
pixi run just react-native::formal-host-test
pixi run just react-native::formal-host-android-build          # 构建 debug APK + androidTest APK
pixi run just react-native::formal-host-android-build release  # 构建内置 JS Bundle 的 release 候选 APK
pixi run just react-native::formal-host-android-minify         # R8 混淆构建 + BlengSeam 30/30 JNI 方法审计
pixi run just react-native::formal-host-ios-build              # 传 true 允许刷新 SwiftPM 产物缓存

# 3. 模拟器 / 真机原生契约与引擎热重载门禁（需显式传入目标设备 ID）：
pixi run just react-native::formal-host-ios-native-test <SIMULATOR_UDID>
pixi run just react-native::formal-host-ios-ui-test <SIMULATOR_UDID>
pixi run just react-native::formal-host-android-companion-presence <ADB_SERIAL>
pixi run just react-native::formal-host-android-engine-reload <ADB_SERIAL>

# 4. 真机 18 场景射频序列与封存证据包离线复核：
pixi run just rf::sequence rn android --help
pixi run just rf::sequence rn ios --help
pixi run just rf::verify <ATTEMPT_DIR>
```
