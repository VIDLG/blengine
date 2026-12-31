# ABI 冻结准备：清单与当前状态

ABI 未冻结。本文列出机械门禁、历史候选证据和人工复核项。核对当前接口请使用[生成清单](abi-freeze-inventory.md)。
它不是冻结公告，也不改变 Phase 退出条件。

## 1. 机械门禁与历史运行记录

| 门禁 | 命令 | 结果 |
|---|---|---|
| `bleng_core` + `bleng_ffi` 已审公共 API 形状 | `pixi run just binding snapshot-check` | `verified 6 reviewed API snapshots` |
| Android managed 场景（历史上 20 条，一次运行） | `formal-host-android-managed-sequence` | **20/20 通过**（2026-11-26，11.9 min，20 份 bundle 离线 `integrity=passed`、`cleanup_errors=[]`）；**2026-11-29 已按当前候选重跑 21/21**（含 `adopt`，12.3 min，21 份 bundle `cleanup_errors=[]`，`host_gate=pending`） |
| iOS managed 场景（统一进程内 harness） | `pixi run just rf::sequence rn ios`（`python -m tools.rf sequence --surface rn --platform ios --fixture-backend native`） | 历史 20/20（2026-11-26）后，2026-12-04 批处理 22/22 通过（1 143 s，见 [`2026-12-04-ios-rf-gate-passed.md`](../../testing/reports/2026-12/2026-12-04-ios-rf-gate-passed.md)）；冻结前须在同一最终候选重跑 |
| 两端预编译二进制与混淆守卫 | `ffi android-bleng-build`、`ffi apple-bleng-package`、`react-native formal-host-android-minify` | 2026-11-30 退役 Kotlin 后端；2026-12-04 删除 Swift backend 与 BleHub-only consumer；2026-12-06 随跨平台包形态收敛退役独立原生 Swift/Kotlin artifact consumer，保留双端预编译二进制构建/ELF 符号审计与 R8 dex seam 校验 |
| Android native contract | `formal-host-android-native-test <device>` | 2026-11-26 通过；2026-12-03 该 Nitro 门禁随 Android Nitro 实现一起退役，改由 managed sequence 与 `ubrn` JSI 桥覆盖 |
| Android native lane（7 次运行） | `formal-host-android-native-*` | **2026-11-26 全过**：`notification`（single/sequence/overflow）、`adapter-transition`（radio OFF→ON，`radio=restored`）、`permission-transition`（`death_reason=8`、`hold=held`）、`multi-link`（2 peers，1 轮与 2 轮）；同一 App/测试 APK（`a1fcb8ef…` / `0578d9b2…`），见 [`2026-11-26-android-native-lanes.md`](../../testing/reports/2026-11/2026-11-26-android-native-lanes.md)。这些 Nitro lane 已于 2026-12-03 随实现删除；保留的 Android 设备覆盖是 companion presence / engine reload 与 managed sequence（`ubrn` 路径） |
| 包文档与示例契约 | `tools/tests/react_native/test_api_docs.py`、`pixi run just react-native quickstart-typecheck` | 2026-11-26：6 条契约通过；示例类型层通过 |
| Freeze inventory 与源一致 | `pixi run just binding freeze-inventory-check` | `freeze_inventory=fresh`。D7 的 async/await JS 面由 `operation.ts` 与 `index.ts` 的公共导出机械派生（`tools/tests/abi/test_freeze_inventory.py` 同时断言二者一致） |
| 公共面不变量守卫 | `pixi run python -m unittest tools.tests.abi.test_api_snapshots` | 校验 6 份快照（`bleng-core` + `bleng` × Rust/Kotlin/Swift）、两组件声明账本，以及「每个导出 `timeout_ms: u32` 方法均经 `validate_timeout` 校验」源码扫描 |
| iOS 模拟器 native contract | `react-native::formal-host-ios-native-test <simulator>` | 2026-11-29：Nitro 契约套件 48/48；2026-12-03 随 ubrn 迁移被 3 条 ubrn 契约实验替代（生成 host objects 装入真实 Hermes、image 的 retention 契约、`nativeApple` 启停），模拟器通过不是 RF 证据 |

全部证据、候选哈希与未做项见
[`2026-11-24-freeze-closure.md`](../../testing/reports/2026-11/2026-11-24-freeze-closure.md)，最新一轮序列见
[`2026-11-26-android-sequence-20.md`](../../testing/reports/2026-11/2026-11-26-android-sequence-20.md)。

六份快照是冻结的**机械替身**：任何生成产物或 Rust 公共形状的漂移都会让 CI 失败，除非有人跑
`snapshot-update` 并因此留下一次显式评审。所以「冻结」在这套工具里等于「不再无评审地更新快照」。

快照文件：`api-snapshots/bleng-core-{rust,kotlin,swift}.txt`（`bleng-core`）、`bleng-{rust,kotlin,swift}.txt`（`bleng_ffi`）。

## 2. 只有人能关闭的项

这些都是**现在改便宜、冻结后改贵**的语义决定，必须由 review 拍板，代码无法自证：

1. **哪两个 component 是产品面。** 2026-12-05 四层架构大一统后，唯一 FFI 镜像严格导出两个 UniFFI component：`bleng_core` + `bleng_ffi`（原 `blehub` / `bleng-supervisor` 已合并或清理）。冻结前要确认没有任何 candidate 脚手架漏进默认产物。
2. **错误 taxonomy。** `BackendError` / `OperationFailure` / `BlengFfiError`（历史评审名 `BleErrorCategory` / `BlengError`）由 `crates/bleng/src/failure.rs` 单表跨 RN、Tauri 与 Flutter 投影；新增分类在冻结后是破坏性变更。
3. **deadline 表示。** 显式 `timeout_ms: u32` 与绝对 monotonic 时间戳语义必须确认是长期表示。
4. **取消语义。** `begin_*` 同步有界提交、独立 cancel、取消回执与「被动终止」的区分是文档承诺。
5. **单 reader 事件面。** 观察/事件游标只有一个逻辑 reader；这是 API 形状，不是实现细节。
6. **资源归零与 owner 生命周期。** close/fault 的终态、backend 资源计数、cleanup 错误如何上报。
7. **名称与展示。** `BLEngine` / `bleng-core` / `bleng` 的命名决定已收敛并在冻结前确认，避免冻结后再改名。

以上每一项在 `.plan/PLAN.md` 与 `docs/research/bleng/` 下都有候选评审记录，冻结时以那些记录为准。

2026-11-24 的九项设计决定记录在
[`abi-freeze-review-packet.md`](abi-freeze-review-packet.md#已签署的决定2026-11-24)：
其中 D7 追加“`begin*` 之外可加一层可移植 async/await 便捷接口（底层只调 `begin*`/`wait`/`cancel`）”，
D8 明确开发阶段不承诺版本兼容性。生成清单包含 D7 的 JS 导出。冻结前还须复核 D6 历史描述与当前开放诊断字符串之间的差异。

## 2.1 已签取舍（冻结时随行，不再讨论形状）

这些不是待办，而是**已经拍板、冻结后必须被理解为承诺**的编码选择。每一条都写明了它的替代方案为什么更差，以及今天由什么机械地挡住漂移。

| 项 | 形状 | 为什么不是别的 | 机械保证 |
|---|---|---|---|
| 超时预算 | foreign 面 `timeout_ms: u32`，`validate_timeout` 是唯一转换与上界校验入口，内部一律毫秒预算 | 2026-12-05 ABI 收敛后由 `u32` 直接表达有界毫秒超时（无 JS BigInt 问题，无无效 NaN/负数浮点），经 `validate_timeout` 统一检验 | `tools/tests/abi/test_api_snapshots.py::test_every_exported_timeout_is_u32_and_validated` 扫描 FFI 源码，漏调 `validate_timeout` 即失败 |
| 统一抛错与值返回（替代旧 Option-soup 双臂记录） | 所有可失败 FFI 操作直接返回 payload 或抛出 `BlengFfiError::Operation(OperationFailure)`；观察流用 tagged enum（`ForeignScanObservation`、`ForeignNotificationObservation`、`ForeignAdapterObservation` 等） | 2026-12-05 ABI 收敛移除旧 Nitro Option-soup 包装记录与 Swift/Kotlin Hybrid 桥，RN 侧统一为 `ubrn` JSI 桥直接调 `crates/bleng-ffi` C-ABI，避免手写双端解包分支 | 6 份 `api-snapshots/bleng-{core-,}{rust,kotlin,swift}.txt` + `tools/tests/abi/test_api_snapshots.py` + `just binding::api-parity` |
| 失败投影单一真源 | 全部操作失败经 `crates/bleng/src/failure.rs` 单表投影至 `BlengFfiError::Operation` 与 Tauri 错误体（历史 `bleng-supervisor` / `SupervisorFfiError` 已于 2026-12-05 架构收敛中移除） | RN（`ubrn` JSI）、Flutter（`uniffi-dart`）与 Tauri 插件共享同一错误 taxonomy 与机器可读错误码，不各自维护映射表 | `crates/bleng` failure 投影测试 + `tools/tests/abi/test_api_parity.py` |
| lane 拉取命名 | `next_state` / `next_observation` / `next_adapter_observation` / `await_end` | `next_adapter_observation` 与它返回的 `ForeignAdapterObservation` 同名同形；`await_end` 与 RN 的 `connection.awaitEnd` 逐字对齐，改名会动已评审 JS 面而收益低 | 6 份快照（`bleng-core` + `bleng` × Rust/Kotlin/Swift）+ `just binding::snapshot-check` |

## 3. 明确不属于冻结条件的项

- **压力/长稳**：仍后置，冻结前只要求功能收敛的真机证据。
- **第二台 OEM 设备**：`expected_local_name` / service UUID 已经让 fixture 与机型解耦，但一台三星或
  一加之外的设备从未跑过；这属于覆盖缺口，不是冻结阻塞。
- **Windows / Linux backend**：延后（用户 2026-11-28 决定：本机只有 macOS，未装 target），不因冻结复活；
  [macOS arm64 CLI](../../../apps/bleng-cli/README.zh-CN.md) 是正式发布归档，不属于 UniFFI 冻结面。Tauri 快速入门仍是示例，`tauri::quickstart-bundle` 在门禁之外。
- **并行执行**：两条 lane 可以并行（两台 DK），这是执行效率，不改变任何证据含义。

## 4. 冻结前建议的收尾顺序

1. 关掉 §2 的七项评审（人）—— 2026-11-24 已全部签署，见
   [`abi-freeze-review-packet.md`](abi-freeze-review-packet.md#已签署的决定2026-11-24)。
2. 在**同一份候选**上跑一个完整闭环：两端 managed 场景序列 + 预编译 AAR/XCFramework 与混淆守卫 +
   六份 `snapshot-check`（`bleng-core` + `bleng`）—— 历史上 **2026-11-26** 曾以当时的 9 份快照与
   Android native lane 重建一次，见
   [`2026-11-26-closed-loop.md`](../../testing/reports/2026-11/2026-11-26-closed-loop.md)。冻结前需在同一份
   最终产物上按当前闭环清单重做一次，并保留该报告的形状。有序清单与每条命令见
   [`abi-freeze-closed-loop-runbook.md`](abi-freeze-closed-loop-runbook.md)；机读形式是
   `pixi run just binding::closed-loop`，离线部分一条命令跑完
   `pixi run just binding::closed-loop-offline`（设备/产物步骤只打印、不自动执行；跳过不等于通过）。
3. 「更新快照需要什么评审」已写进 `AGENTS.md`（`Architecture guardrails` → 「API snapshots are the
   freeze's mechanical stand-in」）：允许的只有「被评审过的公共面变更 + 全消费者编译 + 报告」，
   不允许为了绿灯跑 `snapshot-update`。
4. 冻结之后仍允许新增场景（场景不是 ABI），但任何 DTO/handle/错误面的变化都要走解冻流程。

## 5. 历史候选与尚需重做的取证

- **同一份候选上的完整闭环已有一次**（2026-11-26，两端各 20/20 + 4 条 native lane 共 7 次运行
  + 六个 artifact consumer + 九份快照；产物指纹与逐场景耗时见
  [`2026-11-26-closed-loop.md`](../../testing/reports/2026-11/2026-11-26-closed-loop.md)）。同一轮修掉了两处
  会造成假失败的缺陷：`background` 的 pull 等待被上一轮的值满足、`auto-connect` 的 fixture 把
  「立刻连上」当失败。iOS 的 `devices-kinds` 花了 553 s（同一计划别处为 13 s），原因是设备侧
  XCTest 自动化通道成片卡在 60 s 单位上（[报告](../../testing/reports/2026-11/2026-11-26-closed-loop.md)），无代码层根因；
  计划已不再依赖该瞬态。冻结那天需要在同一份产物上重做一次。
- **iOS 已有两条 20 条序列**（均 2026-11-26，均全部离线 `integrity=passed`）：`47.4 min`（树
  `7e56a50d…`，其中 `link-facts` 1407 s）、`33.4 min`（树 `662451e7…`，其中 `devices-kinds` 553 s）。
  另有新树上的一次 19/20（`recovery-ten` 的 `announce:9`），它暴露了真正的环境根因：**iPhone
  屏幕熄灭**（设备截图为全黑，亮度 0）而 `lockState` 仍报未锁屏。`run_ios_scan` 现在有
  `phone.display` 门：lease 前读一次截图，黑屏直接拒绝并指向「自动锁定 → 永不」。三次慢（1407 s /
  1168 s / 553 s）都是同一形状：`press≈120.6 s`、`hittable≈0.1 s`、`setText` 取元素时多出约 61 s
  —— 设备侧 XCTest 自动化通道成片卡在 60 s 单位，无代码层根因；驱动已记录 `hittable=`/`press=`，
  慢阶段保留 XCTest 控制台尾部，计划不再依赖该瞬态。两轮详见
  [`2026-11-26-ios-sequence-20.md`](../../testing/reports/2026-11/2026-11-26-ios-sequence-20.md)。
- **4 条 Android native lane 已在 2026-11-26 重跑**（`notification` single/sequence/overflow、
  `adapter-transition`、`permission-transition`、`multi-link`），全部通过，证据见
  [`2026-11-26-android-native-lanes.md`](../../testing/reports/2026-11/2026-11-26-android-native-lanes.md)。
  其中 radio 与权限变更在这台机器上是安全的：HANS 解析证明 App 只在后台持有 `connectedDevice`
  前台服务且 `freezer_cutoff_adj` 不覆盖它（[`2026-11-26-hans-rescope.md`](../../testing/reports/2026-11/2026-11-26-hans-rescope.md)）。
- **artifact consumer 已在 2026-11-26 重做**：两端六个消费者全部通过，其中 Android BleHub 消费者
  还跑了设备生命周期测试。本轮它们在编译时真暴露了两处漂移（10 个新 `BleBackend` 成员没人实现；
  消费者把资源清单数量写死成 11），见
  [`2026-11-26-artifact-consumers.md`](../../testing/reports/2026-11/2026-11-26-artifact-consumers.md)。
- **2026-11-28 闭环：消费者已移植，17/18 步同候选通过；iOS 卡在设备侧（需人工重启手机）**。
  `consumer-bleng-macos` / `consumer-bleng-ios-unsigned` 原先调用已移除的 scan proxy，现在已改到
  reviewed 面（`beginScanView` + `startResult`/`cancelStartResult`/`nextObservation`/`beginStopView`），
  两处失去载体的断言（取消错误里的 command 身份、stop 的 commandId）改为从后端自己的 dispatch
  与 domain reader 收据取身份，逐条记录在报告里；另外新增一条 detach-only lane 证明
  `delivery.detached`，并证明 `detach()` 不会覆盖更早的终态。同一次
  `binding::closed-loop-execute`（历史上命令名为 `freeze::closed-loop-execute`）里 1–17 步通过（含 Android 20/20，每个 bundle 离线
  `integrity=passed`、`cleanup_errors=[]`、`host_gate_status=pending`），第 18 步 iOS 序列在场景准入处
  失败：`The test runner failed to initialize for UI testing … Timed out while enabling automation mode.`
  host 三个开关均为 unattended、屏幕亮度 237、设备已启动、App 为本轮重建（树
  `70d70dcc…`），因此这不是代码或产物问题；同一错误上次是靠**重启手机**清除的，而重启后需要人
  解锁。**闭环因此不绿**（skip ≠ pass，iOS 未跑完）。详见
  [`2026-11-28-freeze-loop-second-pass.md`](../../testing/reports/2026-11/2026-11-28-freeze-loop-second-pass.md)。
- **2026-12-06 同候选闭环（`5140c04f`）：离线门禁、双端产物与 RN 双端 17/17 真机 RF Gate 全部通过**。
  在四层架构收敛、ABI 重构与切换至 `VIDLG/uniffi-bindgen-react-native@0.32.2-vidlg.1` 后的同一提交
  `5140c04f` 上：6 份 `api-snapshots`、`freeze_inventory=fresh`、`api-parity`、`just lint`、`dist/` 5 包严格新鲜、
  Android AAR 双架构 ELF 审计、Apple XCFramework 符号审计、Android R8 `BlengSeam` 30/30 混淆守卫、
  Android `engine-reload` 与 `companion-presence`、iOS 模拟器 native contract，以及 **RN Android
  （R8 混淆 Release APK，`5e6667e4…`）17/17** 与 **RN iOS（签名真机 App，`74780b4c…`）17/17**
  均已同候选通过（`host_gate_status=pending`，ABI 仍未冻结）。详见
  [`2026-12-06-single-candidate-closed-loop.md`](../../testing/reports/2026-12/2026-12-06-single-candidate-closed-loop.md)。
- 没有做压力/长稳。
- 没有第二台非一加/非三星设备。
- adapter 状态流已按 2026-11-24 的决定实现到 JS 面（lane + 快照），Android 后端缺少被动
  adapter 事件发布，修复前该面在 Android 上收不到真实变化
  （[报告](../../testing/reports/2026-11/2026-11-24-adapter-state-stream.md)）。这一条也解释了为什么
  `adapter-control` 场景只证明“平台答案被如实上报”，不声称 radio 状态变化。
- 另两个 API 面问题（`waitUntilEnabled` 联合的判别字段、广告不带设备身份）仍待人工确认，列在
  闭环报告 §7。
