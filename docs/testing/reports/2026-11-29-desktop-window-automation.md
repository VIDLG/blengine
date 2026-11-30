# 桌面窗口的真实 RF 自动化（2026-11-29）

## 结论

**窗口不需要人看。** 工作台内置了自驱场景执行器：`bleng-desktop-window --scene <plan.json> --scene-out
<receipt.json>`，由窗口自己的固定 `data-testid` 面驱动，退出时写一份逐步骤回执。今天在当前树上重跑
了窗口的真机 lane，并把「**打包后 app 的 TCC 身份**」也变成了机器门禁 —— 通过 LaunchServices 启动
bundle、让 bundle 自己跑场景、由回执判定。

本轮没有出现任何蓝牙授权弹窗，也没有截屏/读屏。

## 一、窗口 × 真机（当前树重跑）

无需 DK：

| 命令 | 结果 |
|---|---|
| `tauri::scenes-radio` | `radio-ready` passed（7 steps, 413 ms）、`radio-scan` passed（8 steps, 5.2 s），两条都 `resources at exit: {}` |

有 DK（`tauri::radio-fixtures` 启动 A/B 两个多功能 fixture，`BleHubMultiRfV2DKA` / `…B`）：

| 命令 | 结果 |
|---|---|
| `tauri::scenes-radio-peer` | `radio-connect` passed（12 steps, 1.2 s）、`radio-reconnect` passed（14 steps, 1.4 s）、`radio-gatt` passed（15 steps, 1.6 s），全部 `resources at exit: {}` |

## 二、打包后 bundle 的身份（新门禁）

**为什么必须单独测**：macOS 把蓝牙授权记在「责任客户端身份」上 —— 终端启动的二进制记在终端名下，
launchd job 记在 job 名下，**`.app` 记在 bundle 自己名下**。前两者今天已分别验证（终端：CLI 直接扫；
job：socket 里 `discover` 扫到 224 条广播），bundle 那条此前没有机械证据。

**做法**（新增 `tools/desktop_bundle_window.py` + 两条 recipe）：

```sh
pixi run just tauri::workbench-bundle        # 打到自己的 target dir（见下）
pixi run just tauri::bundle-radio-gate       # 只证明 adapter / 授权
pixi run just tauri::bundle-radio-peer-gate  # 连 DK 并读 GATT
```

机制：`open -g -W -n BleHub.app --args --scene <plan> --scene-out <receipt>` —— LaunchServices 启动
bundle（身份 = bundle），场景在窗口内跑完，进程退出后由工具校验回执。`open` 的退出码只表示「启动了」，
所以**判定依据是回执**：没有回执 = 场景没跑完（最常见原因是有个授权对话框在等人），任何一步
`ok=false` 都是失败。

结果：

```
bundle_scene=radio-ready steps=7  result=passed   # platform=apple, authorized×2, powered_on
bundle_scene=radio-gatt  steps=15 result=passed   # 真实广播 → connection 2 → GATT 树
```

`radio-ready` 的回执同时说明平台是 `apple`（不是 fake），并且
`scan authorization=authorized`、`connection authorization=authorized`、`adapter=powered_on`。

## 三、顺带发现并修掉的另一个「共享产物」陷阱

`tests/consumers/tauri-bleng` 和 `examples/tauri-quickstart` 的 `productName` 都是 `BleHub`，而两者
默认共用 `CARGO_TARGET_DIR`，所以它们的 `.app` 落在**同一个路径**
`.work/cargo-target/debug/bundle/macos/BleHub.app`：后构建的会静默替换先构建的（我这次用 workbench
打包时就把先前给 quickstart 打的那个覆盖了）。这与 `desktop::apple-gate` vs `desktop::test` 是同一类
问题，修法也一致：

```
bundle_target_dir := target_dir + "/workbench-bundle"
```

`tauri::workbench-bundle` 因此产出 `.work/cargo-target/workbench-bundle/debug/bundle/macos/BleHub.app`，
与 quickstart 的 bundle 互不覆盖。

## 四、功能覆盖：当前树上全部重跑（2026-11-29）

下列每一条都是今天在**同一棵当前树**上跑过的（窗口 lane 用 `bleng-desktop-window`，daemon lane 用
launchd 那个 agent 的 socket）。

| 功能 | 命令 | 结果 |
|---|---|---|
| adapter + 两项授权 | `tauri::scenes-radio` → `radio-ready` | 7 steps, 413 ms |
| scan / 真实广播 | `radio-scan` | 8 steps, 5.2 s |
| connect | `tauri::scenes-radio-peer` → `radio-connect` | 12 steps, 1.2 s |
| reconnect（广播恢复后重新连） | `radio-reconnect` | 14 steps, 1.4 s |
| GATT discovery + read | `radio-gatt` | 15 steps, 1.6 s |
| peer 主动 indication | `tauri::radio-indication` | 16 steps, 7.0 s + `value-applied` |
| 被动断链 + 重新连接 | `tauri::radio-recovery` | 22 steps, 2.9 s + `fault-triggered`/`recovery-ready` |
| CCC enable 被 peer 拒绝 | `tauri::radio-ccc-enable-reject` | 13 steps + peer 收据 `rejected` `0000→0000` |
| CCC disable 被 peer 拒绝 | `tauri::radio-ccc-disable-reject` | 19 steps + peer 收据 `rejected` `0100→0100` |
| 写被 peer 拒绝（ATT 14） | `tauri::radio-write-reject` | 18 steps + peer `REJECT` `00→00`（未存储） |
| 写被 peer 提交 | `tauri::radio-write-commit` | 18 steps + peer `COMMIT` `00→78`（`x`） |
| 读写往返 | `tauri::scene-radio radio-io` | 16 steps, 2.4 s |
| 两个 peer 两条链路 | `tauri::scene-radio radio-two-peers` / `radio-two-links` | 16 steps, 5.8 s / 15 steps, 2.3 s |
| scan 过滤器命中 | daemon `discover --service fd600000-…` | 20 条，全是 `BleHubMultiRfV2DKA` |
| scan 过滤器不命中 | daemon `discover --service 1815` | 0 条（过滤器是差异，不是没扫） |
| companion 拒绝 | daemon `companion` / `devices companion` | typed `NotSupported`（Android 专属能力） |
| adapter 电源控制拒绝 | daemon `adapter on` / `adapter off` | typed `NotSupported`；状态仍 `powered_on` |
| **bundle 身份** | `tauri::bundle-radio-gate` / `bundle-radio-peer-gate` | 7 / 15 steps |

Daemon 那几条走的是 **launchd agent 自己的 socket**（`~/Library/Application Support/bleng-desktop/desktop.sock`），
所以它们同时是「agent 的授权有效」的实测。每条窗口 lane 都以 `resources at exit: {}` 结束。

历史对照：[`2026-11-28-desktop-real-rf-verification.md`](2026-11-28-desktop-real-rf-verification.md)
是同一批能力的上一轮证据（含当时的两轮测试与 peer 决定写的细节）；本文的价值是“同一棵树、全部重跑”。

## 五、仍然只能由人做的

- **签名/公证**：桌面是样例，不打包发布（`PLAN.md` §5.7），release `.app` 还受本机 `ld` 的
  proc-macro 缺陷阻塞（[`2026-11-29-desktop-bundle-host-ld.md`](2026-11-29-desktop-bundle-host-ld.md)）。
- **iOS 真机 20 场景序列**：需要手机在场。
- 如果某个身份真的弹出授权对话框，点 Allow 仍然只有人能点 —— 但今天的三个身份都**没有**弹。
