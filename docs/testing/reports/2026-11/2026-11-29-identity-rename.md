# 测试宿主身份统一到 `dev.blengine.*`（2026-11-29）

## 结论

样例 App / bundle 身份从混用引擎词（`com.blehubblenghost`、`dev.blehub.fixture.peripheral`、
`dev.bleng.workbench`、取证用 `dev.blehub.formal`）统一到 `dev.blengine.<role>`，与
[`package-naming.md`](../../../research/integrations/package-naming.md) §3.2 的已执行记录一致。
引擎包名（`dev.blehub.*`、`dev.bleng*`）与运行时标签（CoreBluetooth queue label、restore
identifier、nRF rendezvous 名）**没有改**：它们不是 App 身份。

离线门与单点真机验证通过。**旧的 21 场场景序列证据仍属于旧身份**；要拿到新身份下的结论，
必须在设备在场时重跑序列与 radio 用例（见文末“未跑”）。

## 改了什么

- Android：RN host `applicationId` / `namespace` / `testComponent` 与 Kotlin 源目录一起变成
  `dev.blengine.reactnative.host`；Peripheral APK 变成 `dev.blengine.fixture.peripheral`；
  两个 artifact consumer 变成 `dev.blengine.consumer.bleng[.test]` / `dev.blengine.consumer.blehub[.test]`，
  测试类包随 `applicationId` 移动。
- Apple：HIL 探针、artifact consumer、recovery host、`formal` 证据 App 的 bundle id 换成
  `dev.blengine.*`；RN iOS host 的模拟器/本地构建也改成 `dev.blengine.reactnative.host`
  （`PRODUCT_BUNDLE_IDENTIFIER` 与 `host_contract.BUNDLE_ID` 同源，测试 bundle 为 `.tests`/`.uitests`）。
  **设备构建的 RN iOS bundle 仍由通配 profile 派生**（`<team>.bleng-rn-host`），
  那不是本仓库能单方面改的坐标。
- Tauri：`tauri.conf.json` identifier、Android `namespace`/`applicationId`、iOS
  `PRODUCT_BUNDLE_IDENTIFIER` 换成 `dev.blengine.workbench` / `dev.blengine.quickstart`；
  Kotlin 包与源码目录同步，JNI 符号变成 `Java_dev_blengine_workbench_BlengNativeKt_*`。
- 桌面样例：launchd job 变成 `dev.blengine.desktop`。
- 工具默认值：`tools/android/permission_control.py`、`tools/react_native/android_sdk.py` 的 Android
  包不再是历史 `com.blehubnitrohost`；`tools/react_native/host_contract.py` 的示例 scheme 名改为真实的
  `BleHubBlengHost`，删掉了两个没有消费者的常量（`MODULE_NAME`/`UI_TEST_TARGET`）。

本轮顺带修掉的真实缺陷（都不是改名本身的表面问题）：

1. `frontends/dashboard/src/tauri.ts` 的桌面传输 switch 缺少 `adopt_platform` 分支，TS 用
   `never` 穷尽检查才发现——桌面/workbench 的 `adopt` 请求此前会落到 `default`。
2. `tools/tauri_mobile/android_owner_bootstrap.py` 把生成的 `MainActivity.kt` 路径写死成
   `dev/bleng/workbench/...`；现在从 `tauri.conf.json` 的 identifier 派生，改名不会再错位。
3. RN 原生合约测试里两条断言仍期望旧失败码 `bridgeFailure` / 小写消息，产品已在
   `BlengFailureMapping` 里给出 `supervisor.already_active` / `Supervisor already has an active session.`。
4. RN host 的 `build/generated/autolinking` 缓存仍指向旧包名，导致 `assembleDebug` 报
   `package com.blehubblenghost does not exist`；清缓存后由构建重新生成。

## 验证（本机，2026-11-29）

离线：

- `pixi run just react-native tools-test` → 1198 passed（3815 subtests）
- `pixi run just lint` → clippy 无问题，ruff 通过，`just --fmt --check` 通过
- `pixi run just check` → workspace 10 crates
- `pixi run just package::test package::gate` → 69 tests；`dist_packages=5 verified=5`
- `pixi run just package::smoke` → jest 9 passed（artifact-only consumer）
- `pixi run just react-native formal-host-test` → 187 tests
- `pixi run just desktop test` → 88 tests
- `pixi run just tauri workbench-check tauri workbench-test` → cargo check + 17 tests
- `pixi run just ffi android-bleng-test-tools` → OK

构建：

- `pixi run just react-native formal-host-android-build`（debug + androidTest）
- `pixi run just react-native formal-host-ios-build true`（`--refresh-pods`；`project.pbxproj` 变了，
  Pods 守卫按设计要求显式刷新）；产物 `CFBundleIdentifier = dev.blengine.reactnative.host`
- `pixi run just ffi android-backend-consumer-build`
- `pixi run just ffi android-bleng-build`（AAR + artifact-only consumer，ELF 审计 single-image）
- `pixi run just peripheral android-build`
- `cargo tauri android build --debug --target aarch64 --apk`（新包名的新 APK）
- `pixi run python -m tools.tauri_mobile.android_owner_bootstrap --check` → `applied`

真机（OnePlus PHB110，`3ac5cc09`；新包身份没有历史授权，先 `pm grant` 两条 Bluetooth 权限）：

- `pixi run just tauri android-scene` → `android_bootstrap=installed adapter=powered_on`
- `pixi run just tauri android-scene tests/scenes/scan.json "" fake` →
  `android_bootstrap=installed adapter=powered_on scene=passed backend=fake`
- `pixi run just react-native formal-host-android-native-test 3ac5cc09` →
  `android_instrumentation=passed`（`HybridBlengCentralInstrumentedTest`，20 tests）

tauri Android 的运行通过同时也证明了改过的 JNI 符号与 Kotlin 包名一致：`install_owner`
走的是 Kotlin → `Java_dev_blengine_workbench_BlengNativeKt_*` → Rust。

模拟器（iPhone 17 Pro，iOS 26.5）：

- `pixi run just react-native formal-host-ios-native-test 633606C2-89B2-4707-9CF7-2FEF326D7100` →
  `xcresulttool` 摘要 `passedTests=48 failedTests=0 result=Passed`（新 bundle id 下安装并运行）。

## 未跑（需要设备/人）

- Android / iOS 的 21 场场景序列：旧证据属于旧身份，新结论必须重跑。
- iOS 真机（签名/TCC 归因随 bundle 变化）与 tauri iOS bootstrap 的模拟器重装。
- radio 场景（`radio-*` / `mobile-radio-*`）：Peripheral 新 APK 已构建但**未安装**，旧
  `dev.blehub.fixture.peripheral` 仍在设备上。
- 设备上仍并存旧的 `com.blehubblenghost` / `com.blehubblenghost.test` /
  `dev.blehub.*` 安装；它们已没有对应源码，清理是显式的设备操作。
- 模拟器里也还留着旧 bundle id 的 `BleHubBlengHost` 安装（新身份是另一个 App）。
- `tools/react_native/ios_radio_control.py` / `run_ios_rf_scan.py` 仍引用 `host_contract` 的常量，
  但这两个工具**没有被任何 `just` 配方接线**，且它们的 device-id 假设早于通配 profile 派生；
  若要复活该 lane，`BUNDLE_ID` 需要改成构建时派生的设备 id（同 `bleng_ios_consumer.signed_bundle_id`）。
