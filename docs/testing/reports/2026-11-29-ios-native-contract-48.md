# iOS 模拟器 native contract：48/48（2026-11-29）

## 结论

`formal-host-ios-native-test`（`BleHubBlengHostNativeTests`）在本候选上 **48/48 通过**，此前
记录为 45/48（两个 `BlengHostReload` 用例失败）。失败原因不是产品缺陷，也不在原生门控里：
**测试 bundle 把「以 `{ failure }` 臂 fulfilled 返回的初始化拒绝」读成了成功启动**。

## 症状与复现

失败的两条都是 `oldCleanupFails: true` 的 reload 场景：

- `testRCTHostReloadPreservesOldCleanupFailureAndRejectsNewJSStartup`
- `testRenderedHostReloadDisplaysOldCleanupFailureWithoutStartingNewBackend`

断言位置 `BleHubBlengHostNativeTests.swift:819`：

```
XCTAssertEqual failed: ("Optional("start-resolved")") is not equal to ("Optional("start-rejected")")
```

同一条测试里其余断言全部通过，包括：旧 engine 的 close 收据 `count == 1`、
`failure?.code == "native_resources_not_zero"`、`disposeCount == 1`、
释放前 `secondFixture.creationCount == 0`（即替换引擎确实被旧清理挡住过）。

## 根因

原生门控是正确的：`configurePredecessor` 建立 `startupPermission` →
`requireSuccessfulRetirement` 检查旧收据，失败时抛 `predecessorFailed`，
`HybridBlengCentral.initialize()` 把它转成 `.second(BlengFailure(...))`。

问题在 JS 侧。包契约里 `initialize(): Promise<BlengInitializeResult>`，而
`BlengInitializeResult = BlengInitializeOutcome | BlengFailure` —— **拒绝是一条 fulfilled 的
failure 臂**，这正是 `isBlengFailure` / `requireOutcome` 存在的原因。测试 bundle 只看了 promise
状态：

```js
owner.initialize().then(
  () => settle('started', 'start-resolved', ''),      // 失败臂也走这里
  () => settle('failed', 'start-rejected', 'start-failed'),
)
```

所以「被拒绝的替换启动」被记成 `start-resolved`，测试如实报错——它报的是证据错误，不是行为错误。

## 修法

`tests/consumers/react-native-bleng/ios/BleHubBlengHostNativeTests/BlengHostReload.js` 现在按契约
分支（并留注释说明这正是它要抓的那类误读）：

```js
owner.initialize().then(
  result => {
    if (isBlengFailure(result)) {
      settle('failed', 'start-rejected', 'start-failed')
      return
    }
    settle('started', 'start-resolved', '')
  },
  () => settle('failed', 'start-rejected', 'start-failed'),
)
```

只改测试资产；`integrations/` 与 `crates/` 未动，ABI 与九份快照不变。

## 验证

```
pixi run just react-native::formal-host-ios-build          # 重生成 BlengHostReload.jsbundle 并重建测试 target
xcodebuild ... -only-testing:BleHubBlengHostNativeTests test-without-building
  → Executed 48 tests, with 0 failures (0 unexpected) in 1.509 s
```

四个 reload 用例单独跑同样全过（`Executed 4 tests, with 0 failures`）。

## 仍缺

- iOS **真机** RF / 20 场景序列仍未在本候选上重跑（需要人：重启手机 → 解锁 → 保持亮屏，
  之后跑 `pixi run -e apple-ci python -m tools.react_native.run_bleng_ios_scenes`）。模拟器结果
  不计作 RF 证据。
