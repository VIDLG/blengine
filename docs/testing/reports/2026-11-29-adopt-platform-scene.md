# 2026-11-29 — `adoptPlatform` 的 Android 真机场景（`adopt-platform`）

候选事实报告。`platformId` + `adoptPlatform` 是 2026-11-29 的第二次已评审 ABI 变更（见
`docs/research/cross-cutting/device-identity.md`），本文只记录它在真机上的第一份证据。

## 结论

`adopt-platform` 在 OnePlus PHB110（`3ac5cc09`）上单场景通过：App 先建立真实链路，读取平台
`connected` 清单拿到对端 `platformId`，再用 `adoptPlatform(platformId)` **不扫描**地解析回一个能力，
且该能力的 owner 作用域 key 与当前链路**相同**。

- `formal_android_managed_scene=passed scene=adopt-platform`
- 标记序列：`idle → started → scan:running → scan:advertisement-matched → scan:stopped →
  link:connected → devices:listed → devices:peer-connected → adopt:platform-answered → closed`
- 机器投影：`platformAdopt=done`、`platformAdoptMatches=yes`（`platformAdoptMatches=no` 会是缺陷）
- 窗口：`window=17 s`（scene 阶段），bundle `cleanup_errors=[]`，`host_gate=pending`

## 输入

| 项 | 值 |
|---|---|
| 设备 | OnePlus PHB110，ADB `3ac5cc09`，root 预授权；屏幕亮、未锁 |
| App | `com.blehubblenghost`（`app-debug.apk`，sha256 `a32fc869…c4e62`） |
| 测试 APK | `app-debug-androidTest.apk`，sha256 `a5ef4460…d160` |
| Fixture | nRF52840 DK，`jlink:1050252028`，`/dev/cu.usbmodem0010502520281` |
| 固件 contract/profile | `multifunction-rf-v2-a` |
| 入口 | `pixi run just react-native formal-host-android-managed-scan --scene adopt-platform …` |
| 输出 | `.work/rn-android-managed/2026-11-29-adopt-platform-b/d2693a19-…` |

## 场景在证明什么

1. `scan` 匹配到 fixture → `connect` → `link:connected`；
2. `beginDeviceQuery('connected')` 返回的清单里含当前链路的 peer，并且每条记录带 `platformId`
   （Android 是设备地址）——这是 2026-11-29 第一遍 `platformId` 的真机落地；
3. `central.adoptPlatform(platformId)` 是**后端命令**（有 `wait`）：Android 只在缓存/bonded/connected
   已知地址中解析，把该身份映射回 owner 作用域 key；
4. 解析出的 `peripheral.key()` 等于当前链路的 key（`platformAdoptMatches=yes`），说明平台身份与实时链路
   描述的是同一台设备；解析本身不建立第二条链路。

## 过程中修正的缺陷（都不是产品缺陷，而是候选/测试资产）

- 第一次跑 `adopt-platform` 在 `waitAny platformAdopt=done|unsupported` 超时，机器投影为
  `platformAdopt=failed`、`failure=operation/bleng.timeout`。原因：RN App 仍链接旧的
  `dev.blengine:blehub-android` AAR（只重发过 Rust 的 `dev.blengine:bleng`）。执行
  `just ffi android-backend-publish` 重发 Android backend 后通过。
- 重发 backend 后，RN module 的 Kotlin 增量缓存跨 ABI 变化导致 `AndroidPlatformSession.kt` 引用同模块
  符号报 “internal in file / unresolved” 的假错误；删除 `integrations/react-native-bleng/android/build`
  全量重编即恢复。这是增量缓存，不是源码。

## 未跑 / 不在本报告内

- **iOS 真机**：没有签名真机，`adoptPlatform` 走 `retrievePeripherals(withIdentifiers:)` 的路径未在设备
  上验证；iOS 模拟器无蓝牙。
- **整条 22 条 RN managed 序列**：本候选上尚未重跑（`adopt-platform` 是目前只单场景跑过的一条）。
- 这只是一条 UI 场景证据，不是 ABI 冻结、资源归零或发布结论；`host_gate` 仍为 `pending`。
