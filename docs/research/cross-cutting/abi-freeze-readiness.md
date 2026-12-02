# ABI 冻结准备：清单与当前状态

ABI 未冻结。本文只回答三件事：冻结在机械上依赖什么、今天哪些已经通过、哪些只能由人决定。
它不是冻结公告，也不改变 Phase 退出条件。

## 1. 机械门禁（今天实跑）

| 门禁 | 命令 | 结果 |
|---|---|---|
| BleHub 已审公共 API 形状 | `pixi run just binding snapshot-check` | `verified 3 reviewed API snapshots` |
| BLeng + supervisor 已审形状 | `pixi run just binding bleng-snapshot-check` | `verified 6 reviewed API snapshots` |
| Android managed 场景（历史上 20 条，一次运行） | `formal-host-android-managed-sequence` | **20/20 通过**（2026-11-26，11.9 min，20 份 bundle 离线 `integrity=passed`、`cleanup_errors=[]`）；**2026-11-29 已按当前候选重跑 21/21**（含 `adopt`，12.3 min，21 份 bundle `cleanup_errors=[]`，`host_gate=pending`） |
| iOS managed 场景（历史上 20 条，一次运行） | `pixi run -e apple-ci python -m tools.react_native.run_bleng_ios_scenes` | **20/20 通过**（2026-11-26，33.4 min，App 树 `662451e7…`，20 份 bundle 离线 `integrity=passed`、`cleanup_errors=[]`）；`devices-kinds` 一次 553 s（自动化通道降级，见闭环报告）；本候选未重跑，`adopt` 无 iOS 运行 |
| 两端 artifact consumer（5 个） | `ffi android-bleng-build`、`apple consumer-ios`、`consumer-macos`、`consumer-bleng-macos`、`consumer-bleng-ios-unsigned` | 2026-11-30：Android 侧只剩 `android-bleng-build`（Kotlin 后端及其 `android-backend-consumer` 已退役）；其余四条于 2026-11-26 通过 |
| Android native contract | `formal-host-android-native-test <device>` | 2026-11-26 通过 |
| Android native lane（7 次运行） | `formal-host-android-native-*` | **2026-11-26 全过**：`notification`（single/sequence/overflow）、`adapter-transition`（radio OFF→ON，`radio=restored`）、`permission-transition`（`death_reason=8`、`hold=held`）、`multi-link`（2 peers，1 轮与 2 轮）；同一 App/测试 APK（`a1fcb8ef…` / `0578d9b2…`），见 [`2026-11-26-android-native-lanes.md`](../../testing/reports/2026-11-26-android-native-lanes.md) |
| 包文档与示例契约 | `tools/tests/react_native/test_api_docs.py`、`pixi run just react-native quickstart-typecheck` | 2026-11-26：6 条契约通过；示例类型层通过 |
| Freeze inventory 与源一致 | `pixi run just binding freeze-inventory-check` | 2026-11-27：`freeze_inventory=fresh`。D7 的 async/await JS 面不再是人手写死的字面量，而是由 `pending.ts` 的导出 + `index.ts` 的非 Nitro 再导出派生（`tools/tests/test_freeze_inventory.py` 同时断言二者一致） |
| 公共面不变量守卫 | `pixi run python -m unittest tools.test_api_snapshots` | 2026-11-29：33 tests OK。含「每个 `timeout_ms: f64` 方法必须先过 `normalize_timeout`」的源码扫描（现状 25 个方法），以及每个记录逐语言的字段钉死（`PRODUCT_RECORD_FIELDS`） |
| iOS 模拟器 native contract | `react-native::formal-host-ios-native-test <simulator>` | 2026-11-29：**48/48**（两个 `BlengHostReload` 用例原本是测试资产把「fulfilled 的 `{failure}` 臂」当成成功启动，已修；模拟器通过不是 RF 证据），见 [`2026-11-29-ios-native-contract-48.md`](../../testing/reports/2026-11-29-ios-native-contract-48.md) |

全部证据、候选哈希与未做项见
[`2026-11-24-freeze-closure.md`](../../testing/reports/2026-11-24-freeze-closure.md)，最新一轮序列见
[`2026-11-26-android-sequence-20.md`](../../testing/reports/2026-11-26-android-sequence-20.md)。

九份快照是冻结的**机械替身**：任何生成产物或 Rust 公共形状的漂移都会让 CI 失败，除非有人跑
`snapshot-update` 并因此留下一次显式评审。所以「冻结」在这套工具里等于「不再无评审地更新快照」。

快照文件：`api-snapshots/{rust,kotlin,swift}.txt`（BleHub）、`bleng-{rust,kotlin,swift}.txt`（BLeng）、
`supervisor-{rust,kotlin,swift}.txt`（supervisor）。

## 2. 只有人能关闭的项

这些都是**现在改便宜、冻结后改贵**的语义决定，必须由 review 拍板，代码无法自证：

1. **哪两个 component 是产品面。** 当前生产候选是 `blehub` + `bleng`；`bleng-supervisor` 与 candidate-only
   feature 仍在收敛。冻结前要确认没有任何 candidate 脚手架漏进默认产物。
2. **错误 taxonomy。** `BleErrorCategory` / `BlengError` 的分类与文案是否稳定到可以承诺跨语言一致；
   新增分类在冻结后是破坏性变更。
3. **deadline 表示。** 绝对 monotonic 时间戳进入 foreign 面之后不可回退，必须确认这是长期表示。
4. **取消语义。** `begin_*` 同步有界提交、独立 cancel、取消回执与「被动终止」的区分是文档承诺。
5. **单 reader 事件面。** `nextEvent` 只有一个逻辑 reader；这是 API 形状，不是实现细节。
6. **资源归零与 owner 生命周期。** close/fault 的终态、backend 资源计数、cleanup 错误如何上报。
7. **名称与展示。** `BLEngine`/`blehub`/`bleng` 的命名决定（展示名与 crate/component 标识不一致）需要一次
   明确确认，避免冻结后再改名。

以上每一项在 `.plan/PLAN.md` 与 `docs/research/bleng/` 下都有候选评审记录，冻结时以那些记录为准。

**签署进度（2026-11-24）**：九项已全部拍板，记录在
[`abi-freeze-review-packet.md`](../bleng/abi-freeze-review-packet.md#已签署的决定2026-11-24)：
其中 D7 追加“`begin*` 之外可加一层可移植 async/await 便捷接口（底层只调 `begin*`/`wait`/`cancel`）”，
D8 明确“开发阶段不承诺版本兼容性”。第 4/5/6 项的语义未变，只是多了 D7 这一条派生面；
冻结前该层必须已经存在并且纳入快照。

## 2.1 已签取舍（冻结时随行，不再讨论形状）

这些不是待办，而是**已经拍板、冻结后必须被理解为承诺**的编码选择。每一条都写明了它的替代方案为什么更差，以及今天由什么机械地挡住漂移。

| 项 | 形状 | 为什么不是别的 | 机械保证 |
|---|---|---|---|
| 超时预算 | foreign 面 `timeout_ms: f64`，`normalize_timeout` 是唯一转换，内部一律 `u64` 毫秒 | Kotlin `Double` / JS `number` 只能安全地接收 `f64`；`u64` 在 JS 上会变成 BigInt。转换点有上界（1 ms–24 h）、整数与有限性校验 | `tools/test_api_snapshots.py::test_every_exported_timeout_goes_through_one_gate` 扫描 FFI 源码，漏调 `normalize_timeout` 即失败（现状 25 个方法全部通过） |
| 结果记录的双臂 | `{ <payload>: Option<...>, failure: Option<ForeignOperationFailure> }`，**恰好一臂存在**；观察流用 `value`/`ended`/`advertisement`/`snapshot`/`presence` 替代单一 payload | D5 已签「缺省字段即该分支」：加判别字段会把每条记录再拆一层，而 native 侧本来就按臂取用 | `PRODUCT_RECORD_FIELDS` 把每个记录的字段名与类型逐语言钉死；RN 四份 bridge（`HybridBlengGatt.{swift,kt}`、`HybridBlengConnection.{swift,kt}`）对不可能组合（两臂或零臂）一律映射为 `bridgeFailure`，不会静默成功或漏出 handle |
| 恢复链身份 | `ForeignRecoveryLink { connection_id, gatt_session_id, subscription_id }` 全是 `String`，**不透明** | 它们只是调用方已持有 id 的字符串形式：只做相等比较与非空校验，从不解析回数字。写成 `u64` 会把外部语言的整数精度写进 ABI | `TryFrom<ForeignRecoveryLink>` 统一走 `RecoveryLink::new`（空字段 → `RecoveryError::InvalidLinkField`），没有任何数字解析路径 |
| 恢复失败的可编程答案 | `SupervisorFfiError` 的恢复类变体各自成形；`RecoveryRejected { reason }` 的 `reason` 是 `RecoveryError` 的稳定 snake_case 标签（**开集** code），`Platform { detail }` 只留给真正无法分类的原生失败 | 恢复动作天然有「不是待办那一步 / 平台做不到 / 目标缺失 / 目标非法 / 计划代次不匹配」这些可编程答案；折成字符串等于让每个消费者自己解析 | `bleng-supervisor/tests` 的 `supervisor_error_tests`（6 例）逐变体断言映射，并断言只有原生/BLeng 失败才落进 `Platform` |
| lane 拉取命名 | `next_state` / `next_event` / `next_observation` / `next_adapter_observation` / `await_end` | `next_adapter_observation` 与它返回的 `ForeignAdapterObservation` 同名同形；`await_end` 不是改名遗漏，它与 RN 的 `connection.awaitEnd` 逐字对齐，改名要动已评审的 JS 面而收益低 | 九份快照 + `PRODUCT_OBJECT_METHODS`（每条方法三语言签名） |

## 3. 明确不属于冻结条件的项

- **压力/长稳**：仍后置，冻结前只要求功能收敛的真机证据。
- **第二台 OEM 设备**：`expected_local_name` / service UUID 已经让 fixture 与机型解耦，但一台三星或
  一加之外的设备从未跑过；这属于覆盖缺口，不是冻结阻塞。
- **Windows / Linux backend**：延后（用户 2026-11-28 决定：本机只有 macOS，未装 target），不因冻结复活；
  **桌面样例 lane（macOS）是活的**，但它是样例不是发布，`tauri::quickstart-bundle` 在门禁之外。
- **并行执行**：两条 lane 可以并行（两台 DK），这是执行效率，不改变任何证据含义。

## 4. 冻结前建议的收尾顺序

1. 关掉 §2 的七项评审（人）—— 2026-11-24 已全部签署，见
   [`abi-freeze-review-packet.md`](../bleng/abi-freeze-review-packet.md#已签署的决定2026-11-24)。
2. 在**同一份候选**上跑一个完整闭环：两端 managed 场景各 20 条 + 4 条 Android native lane +
   两端 artifact consumer 编译 + 九份 `snapshot-check` —— **2026-11-26 已重建一次**，见
   [`2026-11-26-closed-loop.md`](../../testing/reports/2026-11-26-closed-loop.md)。冻结前需在同一份
   产物上重做一次，并保留该报告的形状。有序清单与每条命令见
   [`abi-freeze-closed-loop-runbook.md`](abi-freeze-closed-loop-runbook.md)；机读形式是
   `pixi run just freeze::closed-loop`，离线部分一条命令跑完
   `pixi run just freeze::closed-loop-offline`（设备/产物步骤只打印、不自动执行；跳过不等于通过）。
3. 「更新快照需要什么评审」已写进 `AGENTS.md`（`Architecture guardrails` → 「API snapshots are the
   freeze's mechanical stand-in」）：允许的只有「被评审过的公共面变更 + 全消费者编译 + 报告」，
   不允许为了绿灯跑 `snapshot-update`。
4. 冻结之后仍允许新增场景（场景不是 ABI），但任何 DTO/handle/错误面的变化都要走解冻流程。

## 5. 当前未做的事（诚实清单）

- **同一份候选上的完整闭环已有一次**（2026-11-26，两端各 20/20 + 4 条 native lane 共 7 次运行
  + 六个 artifact consumer + 九份快照；产物指纹与逐场景耗时见
  [`2026-11-26-closed-loop.md`](../../testing/reports/2026-11-26-closed-loop.md)）。同一轮修掉了两处
  会造成假失败的缺陷：`background` 的 pull 等待被上一轮的值满足、`auto-connect` 的 fixture 把
  「立刻连上」当失败。iOS 的 `devices-kinds` 花了 553 s（同一计划别处为 13 s），原因是设备侧
  XCTest 自动化通道成片卡在 60 s 单位上（[报告](…/2026-11-26-closed-loop.md)），无代码层根因；
  计划已不再依赖该瞬态。冻结那天需要在同一份产物上重做一次。
- **iOS 已有两条 20 条序列**（均 2026-11-26，均全部离线 `integrity=passed`）：`47.4 min`（树
  `7e56a50d…`，其中 `link-facts` 1407 s）、`33.4 min`（树 `662451e7…`，其中 `devices-kinds` 553 s）。
  另有新树上的一次 19/20（`recovery-ten` 的 `announce:9`），它暴露了真正的环境根因：**iPhone
  屏幕熄灭**（设备截图为全黑，亮度 0）而 `lockState` 仍报未锁屏。`run_ios_scan` 现在有
  `phone.display` 门：lease 前读一次截图，黑屏直接拒绝并指向「自动锁定 → 永不」。三次慢（1407 s /
  1168 s / 553 s）都是同一形状：`press≈120.6 s`、`hittable≈0.1 s`、`setText` 取元素时多出约 61 s
  —— 设备侧 XCTest 自动化通道成片卡在 60 s 单位，无代码层根因；驱动已记录 `hittable=`/`press=`，
  慢阶段保留 XCTest 控制台尾部，计划不再依赖该瞬态。两轮详见
  [`2026-11-26-ios-sequence-20.md`](2026-11-26-ios-sequence-20.md)。
- **4 条 Android native lane 已在 2026-11-26 重跑**（`notification` single/sequence/overflow、
  `adapter-transition`、`permission-transition`、`multi-link`），全部通过，证据见
  [`2026-11-26-android-native-lanes.md`](../../testing/reports/2026-11-26-android-native-lanes.md)。
  其中 radio 与权限变更在这台机器上是安全的：HANS 解析证明 App 只在后台持有 `connectedDevice`
  前台服务且 `freezer_cutoff_adj` 不覆盖它（[`2026-11-26-hans-rescope.md`](../../testing/reports/2026-11-26-hans-rescope.md)）。
- **artifact consumer 已在 2026-11-26 重做**：两端六个消费者全部通过，其中 Android BleHub 消费者
  还跑了设备生命周期测试。本轮它们在编译时真暴露了两处漂移（10 个新 `BleBackend` 成员没人实现；
  消费者把资源清单数量写死成 11），见
  [`2026-11-26-artifact-consumers.md`](../../testing/reports/2026-11-26-artifact-consumers.md)。
- **2026-11-28 闭环：消费者已移植，17/18 步同候选通过；iOS 卡在设备侧（需人工重启手机）**。
  `consumer-bleng-macos` / `consumer-bleng-ios-unsigned` 原先调用已移除的 scan proxy，现在已改到
  reviewed 面（`beginScanView` + `startResult`/`cancelStartResult`/`nextObservation`/`beginStopView`），
  两处失去载体的断言（取消错误里的 command 身份、stop 的 commandId）改为从后端自己的 dispatch
  与 domain reader 收据取身份，逐条记录在报告里；另外新增一条 detach-only lane 证明
  `delivery.detached`，并证明 `detach()` 不会覆盖更早的终态。同一次
  `freeze::closed-loop-execute` 里 1–17 步通过（含 Android 20/20，每个 bundle 离线
  `integrity=passed`、`cleanup_errors=[]`、`host_gate_status=pending`），第 18 步 iOS 序列在场景准入处
  失败：`The test runner failed to initialize for UI testing … Timed out while enabling automation mode.`
  host 三个开关均为 unattended、屏幕亮度 237、设备已启动、App 为本轮重建（树
  `70d70dcc…`），因此这不是代码或产物问题；同一错误上次是靠**重启手机**清除的，而重启后需要人
  解锁。**闭环因此不绿**（skip ≠ pass，iOS 未跑完）。详见
  [`2026-11-28-freeze-loop-second-pass.md`](../../testing/reports/2026-11-28-freeze-loop-second-pass.md)。
- 没有做压力/长稳。
- 没有第二台非一加/非三星设备。
- adapter 状态流已按 2026-11-24 的决定实现到 JS 面（lane + 快照），Android 后端缺少被动
  adapter 事件发布，修复前该面在 Android 上收不到真实变化
  （[报告](../../testing/reports/2026-11-24-adapter-state-stream.md)）。这一条也解释了为什么
  `adapter-control` 场景只证明“平台答案被如实上报”，不声称 radio 状态变化。
- 另两个 API 面问题（`waitUntilEnabled` 联合的判别字段、广告不带设备身份）仍待人工确认，列在
  闭环报告 §7。
