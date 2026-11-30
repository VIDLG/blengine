# RN 机器面超出屏幕：`ccc-disable-reject` 的一个真实缺陷（2026-11-29）

## 结论

当前候选上跑 RN Android 22 条 managed 序列时，`ccc-disable-reject` **稳定失败**在第 52 步：

```
waitAny run-status{notify=subscribed} | action-ledger{labelContains "notify-pull|failed|"}
→ timed out
```

根因不在订阅、不在 CCCD，而在 **UI 机器面本身**：pinned 区块（App 固定不滚动、场景只读/只点的区域）
在当前候选上已经超出屏幕高度，最后一个 pinned 节点 `action-ledger` 掉到屏幕外，Android 因此把它从
accessibility tree 里**省略**。场景既读不到 ledger，也永远等不到它的 `notify-pull|failed|` 行。

修好后同一候选 **22/22 通过**，22 份 bundle 离线 `integrity_status=passed`。

## 证据链

1. 失败 attempt 的 hierarchy 里 `action-ledger` **MISSING**，而同屏 `run-status`、`pull-notification`、
   `disable-notifications` 都在、都可点。
2. 同屏布局（1080×2412，density 480）：

   | 节点 | y 范围 |
   |---|---|
   | `run-status`（投影，12 行） | 413–881 |
   | `scan-latest` / `notify-latest` | 899–1055 / 1073–1112 |
   | `command-console` | 1391–2297 |
   | 导航栏（systemui） | 2280–2412 |

   ledger 排在 console 之后，起点落在 2297 之后——已经越过导航栏。Android 的
   `uiautomator` 不为视口外的子节点建树，所以它是「不存在」，不是「需要滚动」。
3. 单场景复跑同一失败；把机器文字压紧（见下）后单场景 36–38 s 通过。

## 为什么现在才炸

pinned 区块的预算本来是紧的（项目里已有先例：`link-facts` 曾把后面的控件挤出视口）。这一轮
`run-status` 投影新增了平台身份相关的键（`platformAdopt`、`platformAdoptMatches`、`adopt`、`auto`、
`radio`、`radioTarget`），投影从 ~10 行涨到 12 行；`adopt-platform` 又在 `CommandConsole`/Probe 增加了控件。
每一样都不多，叠起来正好把最后一行 ledger 顶出屏幕。**这类缺陷没有语义错误，只有「最后可读的那一行
不见了」，所以它只会在读 ledger 的场景里以超时的形式暴露。**

## 改动

| 位置 | 改动 |
|---|---|
| `tests/consumers/react-native-bleng/src/App.tsx` | 压紧机器文字：`projection` 10/13 → 9/11，`ledger` 9/11 → 8/9，`container` padding 12→8、gap 6→4。纯排版，未改任何投影字段或 ledger 形状 |
| `.../androidTest/kotlin/.../BlengSceneDriverInstrumentedTest.kt` | `activate` 每次前台化后调用 `requirePinnedSurfaceVisible()`：以 `action-ledger`（pinned 区块的**最后一个**节点）为哨兵，5 s 渲染预算内必须出现在屏幕上，否则 `PlanError: the pinned surface overflows the screen…`。把「60 s 后某条 wait 超时」变成「一开始就点名 pinned 面溢出」 |

哨兵的取舍：ledger 是有意排在最后的 pinned 节点，所以「它在屏幕上」等价于「它上面的每个投影和控件
都在屏幕上」。这比在每个场景里加读 ledger 的步骤更早、更清楚，也让下一次「再加一个控件」立刻失败。

## 结果

| 项 | 结果 |
|---|---|
| `ccc-disable-reject` 单场景（修复前） | 80 s，failed（两次，稳定复现） |
| `ccc-disable-reject` 单场景（修复后） | 36–38 s，passed |
| RN Android 全序列 | **22/22 passed**，`.work/android-native-sequence/2026-11-29-g` |
| 22 份 bundle 离线复核 | 全部 `status=passed`、`integrity_status=passed`、`fixture_status=passed`、`phone_status=passed`、`cleanup_errors=[]` |
| 产物 | App APK `bdbdd5ccdde4cf08045b7d1b56965673b1cf233e955b6e9552eca1d9925e6a7f`；test APK `6177af211b48a95a50a9c47ff38929221b5be8505c2ac69672ca335243de8a87`；fixture `multifunction-rf-v2-a`，OnePlus PHB110 `3ac5cc09` |
| 离线 | consumer `npm test` 187 passed |

## 没证明的

- iOS 没有在本候选上重跑；该哨兵只在 Android driver 上（iOS 的 XCTest 树不省略视口外节点，问题形态不同）。
- 没有为「dp 预算」单独写机械门：闸门就是这个哨兵，它依赖真实屏幕。换更小的屏幕或更大的系统字体，
  它会以同一条消息先失败，而不是让场景谎报通过。
