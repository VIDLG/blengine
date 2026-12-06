# Tauri / 桌面补上平台身份入口，以及一条共享的 `adopt-platform` 计划（2026-11-29）

## 结论

RN 的 `central.adoptPlatform(platformId)` 不是唯一入口了。同一提案（`.plan/PLAN.md` §1.3.1）现在
在三条 carrier 上都可用，且共享计划 `tests/scenes/adopt-platform.json` 在 **macOS workbench 窗口**、
**真实 daemon 的浏览器 lane** 和 **Android 真机（Tauri workbench，真实 RF）** 上都通过：

```
platform adoption answered key=12 expected=12 matches=yes
```

链路在 adoption 期间保持存活（`connection 2` 仍在）。这补上了此前 catalog 里「webview workbench
没有平台身份控件」的单 lane `reason`：该行现在是两条 lane 共享。

## 改了什么

| 位置 | 改动 |
|---|---|
| `crates/bleng-protocol/src/lib.rs` | `ServerFrame::PeripheralAdopted` 新增 `source: AdoptSourceDto`（`key` / `platform`）。两种 adoption 的回执形状相同，此前客户端只能靠请求顺序区分「本地 key 认领」与「后端解析」；现在回执自述来源。`ts/` 已重新生成 |
| `crates/bleng-server/src/serve/dispatch.rs` | 两个分支各自填 `source` |
| `frontends/dashboard/src/tauri.ts` | 两个 transport 分支分别发 `source: "key"` / `"platform"`（Tauri 端本来就知道是哪个 JS 函数） |
| `frontends/dashboard/src/useDaemon.ts` | 新增 `platformAdopt` 记录（`pending` / `answered` / `failed`，含请求的 `platformId` 与解析出的 key）。`send` 在 `adopt_platform` 时标 pending；`peripheral_adopted` 只有 `source === "platform"` 才写这条记录；等待中的 `error` 帧是它的 refusal |
| `frontends/dashboard/src/App.tsx` | 清单行在记录带 `platform_id` 时多一个 `Adopt platform` 控件；新增机器面 `data-testid="platform-adopt"`，文本形如 `platform adoption answered key=12 expected=12 matches=yes`。`matches` 是页面自己的比对（该 `platform_id` 所属清单行的 key vs 解析出的 key），不是假设 |
| `tests/scenes/adopt-platform.json` | fake lane 的共享计划（scan → connect → `connected` 清单 → `Adopt platform` → `matches=yes` → 链路仍在） |
| `tests/scenes/mobile-radio-adopt-platform.json` | 真机变体（`BleHubMultiRfV2DK`、`adapter-state=powered_on`） |
| `tools/scenes/catalog.py` | `adopt-platform` 行改为两条 lane 共享；`mobile-radio-adopt-platform` 别名到同一能力 |
| `tests/consumers/tauri-bleng/src/lib.rs` + `tools/tauri_mobile/android_scene.py` | fake owner 在收据里写 `backend=fake`；Android 场景工具若带着 `--backend fake` 却读不到该行，以 `android_backend=not-applied` 判本轮无效 |

## fake lane 的一次假证据，已堵上

第一次跑 Android fake 全量时 `adapter` / `notify` 失败（其余 19 条通过）。原因是上一条**真 RF**
运行留下的前台进程：第一条 `adapter` 的启动没拿到 in-memory backend，于是 `Radio off` 打到真机上
（API 33+ 的非 owner 应用 `disable()` 被平台拒绝，所以状态没变、机身没有被关蓝牙）；`notify` 则是
同一批启动里 receipt 未落地。重跑 **21/21 全过**。

这不是可容忍的噪声：一个 `--backend fake` 的运行如果装了平台后端，结果会冒充软件证据。现在 App 把
自己装的 backend 写进收据（`backend=fake`），工具读不到就判本轮无效，而不是让场景去解释。

## 证据

| lane | 结果 |
|---|---|
| macOS workbench 窗口（fake） | `just tauri::scenes`：**21/21 passed**，其中 `adopt-platform` 12 步、2.6 s |
| iOS 模拟器（fake，iOS 26.5，iPhone 17 Pro） | `just tauri::ios-scenes`：**21/21 passed**；`ios_bootstrap=installed adapter=unavailable`，`adopt` 11 步、`adopt-platform` 12 步 |
| 浏览器（真实 `bleng-desktop serve`，fake backend） | `plans.e2e.ts`：**21/21 passed**（13.1 s） |
| Android 真机（Tauri workbench，真实 RF） | `just tauri::android-scene tests/scenes/mobile-radio-adopt-platform.json` → `scene=passed`，`key=12 expected=12 matches=yes`；OnePlus PHB110 `3ac5cc09`，fixture `multifunction-rf-v2-a` |
| Android 真机（Tauri workbench，fake backend） | `just tauri::android-scenes`：**21/21 passed**（重建 APK，收据含 `backend=fake`） |
| 离线 | `cargo test --workspace` 749 passed；`just lint`；dashboard `tsc` + **79** tests；`tauri::gate`；`binding::snapshot-check`；`freeze-inventory-check`；scene catalog/plan schema 测试 |

## 没证明的

- iOS：模拟器在本候选上已跑完 21/21（2026-11-29），但模拟器没有蓝牙——`adapter=unavailable` 是预期；
  iOS **真机 RF** 仍需要签名手机。
- RN 的 22 条 managed 序列在 iOS 真机上未跑；Android 侧同候选已 **22/22**
  （`docs/testing/reports/2026-11-29-rn-pinned-surface-overflow.md`）。
- `adopt_platform` 的失败路径（`not_found`）在 UI 上只由组件/单元测试覆盖（`platform adoption failed: …`），
  没有真机负面场景。
