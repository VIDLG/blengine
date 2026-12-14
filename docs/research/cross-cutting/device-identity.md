# 设备持久身份与"免扫描重连"：理想设计与取舍

> **2026-12 API 口径更新：** 本提案已完整落地并完成跨端命名收口——三端统一为异步操作 `beginAdoptPlatform` / `begin_adopt_platform`（返回 `BlengOperation<BlengPeripheral>` / `Capability<{ peripheral }>`，直接 `await ...wait()`，不再有 `requireAccepted`），外设持久身份暴露为只读属性 `peripheral.platformId`。当前身份及调用边界见[维护者手册](../../architecture/README.zh-CN.md)和 [`DeviceRecord`](../../../crates/bleng-core/src/contract/types.rs)。

## 历史提案（2026-11）

以下保留当时的实现状态、类型名与评审上下文。

本文回答三个问题：应用重启/手机重启后，今天的 API 还能做什么；理想情况下应该暴露什么；为什么
**不**应该把 MAC/平台 UUID 直接当作寻址原语。它是提案，不是已实现能力；结论需要按
`.plan/PLAN.md` §1.3.1 评审。竞品对照见 §9，平台持久化与应用持久化的分界见 §10。

## 1. 今天能做到什么（按平台，已验证的边界）

前提：`PeripheralId`（JS 里的 `key`）是 **owner 作用域**的，只在本 `BlengCentral` 会话内有效，
不承诺跨进程/重装稳定；设备地址、平台 UUID、原生对象都不跨公共边界。

| 平台 | 进程重启后"看到之前连过的设备" | 手机重启后"自动连上" |
|---|---|---|
| Android | 只有 **`bonded`** 清单（配对关系由系统持久化，重启后仍在）；`connected` 在重启后为空 | 能力上可以：`bonded` → adopt → `beginAutoConnect`（`connectGatt(autoConnect=true)`）。但**库不会自启**：需要应用自己的开机广播/前台服务先把 App 跑起来 |
| iOS | **不行**：没有 `bonded` 清单；重启后 `connected` 为空；也没有平台 UUID 直连入口 | CoreBluetooth 的**状态恢复**（需要 `bluetooth-central` 后台模式，本仓库的 App 已按 bundle 声明请求）是唯一接近的机制：系统在发生蓝牙事件时把 App 拉进后台。它不是库层面的重连，也不是"重启后由库自动连"，且没有真机验证 |
| macOS | 同 iOS 的限制（只有 `connected`） | 同 iOS |

结论：**"重启后看到之前连过的设备"今天只有 Android 的 `bonded` 成立；"自动连接"在两端都不是库的
职责，也不因重启自动发生。**

## 2. 理想形态：把"平台已有的持久身份"暴露出来，而不是自己造设备库

### 2.1 三层职责

1. **平台**：拥有唯一可信的持久身份与持久连接意图（Android 的配对表与 `connectGatt`；iOS 的
   `CBPeripheral.identifier` 与状态恢复）。
2. **应用**：拥有生命周期与业务策略——开机自启、前台服务、重试退避、什么时候重连。
   这些在 `.plan/PLAN.md` §1.3 明确**不是**库的能力（不自动重连、不保活、不做 session orchestration）。
3. **库**：只负责"把平台已经知道的东西，变成一个本进程可下命令的能力句柄"。这正是 `adopt` 的语义。

### 2.2 建议的最小增量

**实现状态（2026-11-29）**：`platformId` 与 `adoptPlatform` 均已落地。`platformId` 在 canonical
`DeviceRecord` + supervisor FFI + RN/Tauri/桌面三端投影 + 两个真实后端 + fake + 快照重生成；
`adoptPlatform` 走一条新的 `BleBackend::adopt_platform` 命令（答案为 `PlatformPeerAdopted`），
RN 侧是异步 submission（`BlengPlatformAdopt` + `wait`），Tauri 侧是 `adopt_platform` +
`wait_operation`，桌面是 `ClientRequest::AdoptPlatform` → `ServerFrame::PeripheralAdopted`
（该回执带 `source`，客户端不必靠请求顺序区分本地 key 认领与后端解析）。
Android 只在平台/后端已知地址中解析（`NotFound` 否则），Apple 走
`retrievePeripherals(withIdentifiers:)`。**Android 已有真机证据**：`adopt-platform` 场景在
OnePlus PHB110 上不扫描地解析回当前链路的同一 key（`platformAdoptMatches=yes`，报告
`docs/testing/reports/2026-11/2026-11-29-adopt-platform-scene.md`）；iOS 仍需签名真机。两条 lane 现在
都有这个场景：RN 的 managed 计划，以及 `tests/scenes/adopt-platform.json`（workbench 的
`Adopt platform` 控件 + 机器面 `platform-adopt ... matches=yes`；macOS 窗口、浏览器、iOS 模拟器与
Android 真机都已通过）。

```ts
// 1) 清单记录带上平台自己的持久身份（只读、不透明、可缺省）
interface BlengDeviceInfo {
  key: string                 // owner 作用域寻址（今天已有）
  platformId?: string         // 平台持久身份（新增；可缺省）
  localName?: string
  connected: boolean
  bonded: boolean
}

// 2) 能力句柄也带上它（便于把新扫描到的 peer 与自己保存的身份对上）
peripheral.platformId(): string | undefined

// 3) 用平台身份重新寻址，不扫描
central.adoptPlatform(platformId: string): BlengPeripheralAdoptSubmission
```

语义：

- `platformId` 对调用方**不透明**：只能保存/比较，不能解析；**不进入日志、抓包与 `run-status` 投影**。
- iOS 解析走 `retrievePeripherals(withIdentifiers:)`：平台不认识就返回空 → 类型化的 input 失败
  （`unknown_platform_identity`），**不碰射频**。
- Android 解析走 `getRemoteDevice(address)`：它只校验格式，**不校验存在**；格式合法但未知的地址仍由
  第一条命令的平台失败回答（`bleng.dispatch_rejected.invalid_request` / 操作终态），和今天未知 `key`
  的失败形状一致。
- `key` 语义完全不变（owner 作用域、会话内寻址）；`platformId` 是新增的**持久身份**，两者不是替代关系。
- 不承诺 `platformId` 跨平台、跨 OS 版本、跨应用重装稳定；也不承诺它一定存在（见 §3）。

### 2.3 为什么不是"直接暴露 MAC / UUID 当寻址"

- **会破坏"可寻址 = 平台分配过"这条不变量**：今天任何字符串都不能变成目标，只有后端分配过的 id 能；
  地址直连会让一个笔误的 MAC 变成一次真实连接尝试。Android 的 `getRemoteDevice` 不做存在性校验，
  这一点尤其明显。
- **平台语义不同**：iOS 的 `identifier` 是"该 App + 该设备"的 UUID（重装可能变化）；Android 的地址在
  扫描到隐私地址（RPA）时可能是随机/占位值。把任一端叫"设备 ID"都会诱导跨平台持久化。
- **隐私与日志**：地址一旦进入 JS/日志，就会出现在崩溃报告与 capture 里。本项目的既有规则是不让平台
  地址跨边界——这条规则值得保留，改为"暴露一个只读、不透明、可缺省的 `platformId`"。
- **不必要**：应用真正需要的是"重启后把已知设备重新变成句柄"，不需要自己持有地址去 `connect`。

## 3. `platformId` 的诚实文案（必须写进 API 文档）

| 平台 | 取值 | 何时缺省 | 稳定性 |
|---|---|---|---|
| iOS | `CBPeripheral.identifier.uuidString` | 理论上总有；但对端的身份随系统/应用组合而定 | 同一 App 内跨启动稳定；重装/换设备不保证 |
| Android | 平台给出的 `BluetoothDevice.address` | 未授权、或平台对未绑定/未见过设备返回占位地址时可缺省 | 已配对/已连接时通常是真实地址；隐私地址（RPA）会变化 |

因此 API 文档必须写明：**`platformId` 是"平台自己的身份线索"，用于应用保存与比对，不是跨平台、
跨安装或长期稳定的设备身份承诺**（与 `.plan/PLAN.md` §1.3 的"明确不做"一致）。

## 4. 重启/冷启动的目标流程（理想）

```ts
// 应用启动（Android：开机广播/FGS 之后；iOS：前台或状态恢复回调里）
const { devices } = await requireAccepted(central.beginDeviceQuery('connected', [SERVICE])).wait(5_000)
const known = devices.find(d => savedIds.includes(d.platformId ?? ''))
const target = known ?? (await requireAccepted(central.beginDeviceQuery('bonded', [SERVICE])).wait(5_000))
  .devices.find(d => savedIds.includes(d.platformId ?? ''))
const { peripheral } = target !== undefined
  ? requireAccepted(central.adoptPeripheral(target.key))     // 清单里已有：用会话 key 即可
  : requireAccepted(central.adoptPlatform(savedIds[0]))       // 清单里没有：用持久身份重新寻址
const { connection } = await requireAccepted(peripheral.beginConnect()).wait(5_000)
// 想让“peer 出现就接”，改用 peripheral.beginAutoConnect(): 两端都用等待表达
// （Android connectGatt(autoConnect=true)，CoreBluetooth connect 本就挂起）；二者都不在已有链路结束后自动重连
```

要点：先 `connected`（最快，无需扫描）→ 再 `bonded`（Android）→ 最后 `adoptPlatform`（iOS 的持久身份
路径）→ 任何一步都可以退回扫描。重试/退避/后台存活由应用决定。

## 5. 成本与风险

- **ABI 变更**：`BleHub` 的 `DeviceRecord`（`crates/blehub/src/contract/commands.rs`）→ supervisor 的
  foreign record → 三个投影：RN（Nitro spec + 生成 types）、Tauri（plugin 的 `devices_query` 记录 +
  `@blengine/tauri-bleng` TS）、desktop（daemon 的 `ClientRequest`/`ServerFrame` + `bleng-protocol` 的
  `ts/`）。桌面线现在直接用契约的 `DeviceRecord`（`blehub` 的 `wire` feature 给 serde），没有
  第二份 `DeviceDto` 要同步；新增字段会自动出现在 `ts/` 生成物里。
  9 份快照与 `ts/` 生成物都会变；按仓库规则这是一次**已评审的 ABI 变更**，不能为了过门禁直接
  `snapshot-update`。
- **桌面端的额外约束**：macOS 后端只有 `connected` 清单（`bonded`/`companion` 是 `not_supported`），所以
  desktop 的“重启恢复”天然只能看到系统当前连接；dev fake 需要合成 `platformId` 才能给场景用；
  CLI/dashboard 默认**不打印** `platformId`（地址不进终端/日志），需要显式调试开关才显示。
- **平台验证**：Android 需要 BLUETOOTH_CONNECT（已有）；iOS 需要 `retrievePeripherals`（无需额外权限）。
- **真机证据**：Android 已有一条 `adopt-platform` 场景证据（2026-11-29，解析回当前链路同一 key）；
  iOS 需签名真机单独验证 `retrievePeripherals` 与状态恢复后的重启路径（可能要人工重启手机，属于人体步骤）。
- **安全**：`platformId` 不应进入 `run-status`、日志、崩溃报告或 capture；需要在 adapter 的投影层
  明确过滤，并加一条源码级守卫（类似现有"不记录 payload"的检查）。

## 6. 备选方案（不推荐）

- **库内设备书签存储**（`saveDevice(label, platformId)`）：让 backend 拥有持久化，违反"库无状态、
  应用拥有存储"的既有分层，并且要处理多 owner/多 App/迁移；只在"应用完全没有存储能力"时才有意义。
- **只做 Android**：能解决一部分真机需求，但会让"重启恢复"在 iOS 上继续无解，且两端语义进一步分叉。

## 7. 待评审的问题

1. 是否接受暴露 `platformId`（只读、不透明、可缺省），而不是让库做书签存储？
2. 名称：`platformId` / `nativeId` / `stableId`？本文建议 `platformId`——它描述来源，不暗示稳定性。
3. 是否同时提供 `adoptPlatform`，还是只在清单里返回 `platformId` 让应用自己比对（后者少了免扫描路径）？
4. Android 的占位/随机地址文案：缺省 vs 返回 `02:00:00:00:00:00`？本文建议**缺省**，由应用视为不可用。

## 8. 证据入口

- 清单语义与平台事实：`integrations/react-native-bleng/API.md`（Device inventory and adopt）、
  `tools/rf/evidence.py`（`devices-*` / `adopt` 场景）。
- 现有不可变性规则：`.plan/PLAN.md` §1.3、§6.1（ID 所有权与"地址不跨边界"）。
- 运行手册：`docs/testing/mobile-scene-lanes.md`。

## 9. 竞品做法（按本地 checkout 核对，不是印象）

| 库 | JS 里的设备身份 | 不扫描能否直接连 | 清单类 API | 自身持久化 |
|---|---|---|---|---|
| `react-native-ble-manager` | `peripheralId` = Android MAC / iOS UUID | ✅ iOS：`connect` 里先查自己的 map，未命中就 `retrievePeripherals(withIdentifiers:)`（`ios/SwiftBleManager.swift:464`）；Android：`BluetoothAdapter.checkBluetoothAddress` + `getRemoteDevice`（`android/.../BleManager.java:1029`） | `getConnectedPeripherals` = 系统 `getConnectedDevices(GATT)`（`BleManager.java:880`）/ iOS `retrieveConnectedPeripherals`；`getBondedPeripherals` = `getBondedDevices`（iOS 明确返回 `"Not supported"`，`SwiftBleManager.swift:1964`） | 无：`peripherals` 只是进程内 map，应用自己存 id |
| `react-native-ble-plx` | `DeviceId` = Android MAC / iOS UUID | ✅ Android：RxAndroidBle `rxBleClient.getBleDevice(mac)`（`adapter/BleModule.java:393`）；iOS 由 `MultiplatformBleAdapter` 按 UUID 解析 | `connectedDevices()` 在 Android 上是**它自己的连接 map**（`BleModule.java:379`），不是系统清单；没有 bonded API | 无 |
| `react-native-ble-nitro` | `deviceId`（ble-manager 兼容 API） | ✅ iOS：`retrievePeripherals(withIdentifiers:)`（`ios/BleNitroBleManager.swift:552`）；Android：`getRemoteDevice` + `connectGatt(autoConnect)`（`android/.../BleNitroBleManager.kt:722`、`:741`） | `getConnectedPeripherals` = 系统 `getConnectedDevices(GATT)`（`BleNitroBleManager.kt:688`） | 无 |

三点共同模式：

1. **平台标识符就是 JS 身份**，因此"保存 id → `connect(id)`"天然跨进程可用；iOS 由平台校验（未知 UUID 直接报错），
   Android 只校验格式（笔误的 MAC 会变成一次真实连接尝试）。
2. **清单是薄包装**：connected 来自系统当前连接（ble-plx 例外，是它自己的 map），bonded 只有 Android 有。
3. **没有一家库替应用存设备表**；它们只在内存里维护 id→句柄的 map。

对照我们的设计：`PeripheralId`/`key` 故意做成 owner 作用域的不透明句柄（避免"任意字符串可寻址"和地址进日志），
代价就是缺了竞品那条"用持久身份重新寻址"的路。`platformId` + `adoptPlatform` 正是补上这条同等能力，同时保留
"后端校验 + 类型化失败"的性质。

## 10. 平台持久化 vs 应用持久化

| 事实 | 谁拥有 | 跨进程 | 跨重启 | 能否枚举 |
|---|---|---|---|---|
| Android 配对表（bond） | **平台**（`bt_config.conf`） | ✅ | ✅ | ✅ `getBondedDevices()` |
| Android 当前连接 | 平台 | ✅ | ❌（重启后为空） | ✅ `getConnectedDevices(GATT)` |
| Android "我曾连过哪些设备" | **应用**（平台无此 API） | 取决于应用 | 取决于应用 | — |
| iOS 系统已知外设数据库（按 UUID 取回 `CBPeripheral`） | **平台** | ✅ | 需真机验证（Apple 不承诺） | ✅ `retrievePeripherals(withIdentifiers:)` |
| iOS 当前连接 | 平台 | ✅ | ❌ | ✅ `retrieveConnectedPeripherals(withServices:)` |
| iOS 配对关系 | **平台但不可枚举**（无 bonded 清单） | — | — | ❌ |
| iOS 连接意图（pending connect / 订阅） | **平台**，仅当应用声明 `bluetooth-central` + restore identifier | ✅（状态恢复拉起 App） | 不作为重启保证 | — |
| "我关心哪台设备 / 该怎么重连" | **应用**（或库，若它选择存） | 取决于存储 | 取决于存储 | — |

结论：**平台只替你记住“配对关系”（Android）、“系统已知外设”和“连接意图”（iOS），“哪些设备属于我的业务、
重启后要不要重连”从来都是应用自己的数据。** 所以理想形态是库把平台的持久身份**交出去**（`platformId`）
并提供按它重新寻址的入口（`adoptPlatform`），而不是库内自己存设备表（§6 备选方案已否掉）。

补充一条实现事实（两种“加载”要分清）：

- **拉取式**：库只在调用方显式 `beginDeviceQuery(kind, …)` 时才去读平台——Android 的
  `getConnectedDevices` / `getBondedDevices` / CDM 关联，Apple 的 `retrieveConnectedPeripherals(withServices:)`。
  `initialize` 只拿 adapter snapshot，不预读任何设备清单。
- **推送式（唯一例外）**：iOS 状态恢复。App 声明 `bluetooth-central` 时，`ApplePlatformSession` 给
  `CBCentralManager` 传 restore identifier；系统在 `willRestoreState` 里交回被恢复的 `CBPeripheral`，
  后端把它记进自己的 identity 索引（`adoptRestored`），但**不发 canonical 事件**、也不声称已连。
  之后仍需 `queryDevices('connected')` + `adoptPeripheral(key)` 才成为可用能力。桌面/Tauri 的
  `platforms/apple` 用同一条规则（`src/restore.rs`：仅当 bundle 声明 `bluetooth-central` 时以
  bundle id 申请），未声明时传 `nil`，没有恢复路径。
- **从不调用** `retrievePeripherals(withIdentifiers:)`：系统“知道但当前没连”的外设对今天的 API 不可见，
  这正是 `adoptPlatform` 要补的那一段。
