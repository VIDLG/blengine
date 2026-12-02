# 移动场景 lane：接上设备后按什么顺序跑

本文回答三个问题：两条移动 lane 各自是什么、今天各自证明了什么、接上手机/模拟器后应按什么顺序跑。
它不是 gate 定义（gate 在 `just` 与 `AGENTS.md`），也不把任何一次运行升级成 RF/发布结论。

## 1. 两条移动 lane

| lane | 入口 | 场景集合 | 驱动方式 |
|---|---|---|---|
| **Tauri workbench**（`tests/consumers/tauri-bleng`） | `just tauri::android-scenes` / `ios-scenes` / `android-scene` | `tests/scenes/*.json` 里 21 个 fake 计划（`radio-*`、`mobile-radio-*` 由真机 RF 步骤单独跑） | App 自己的 WebView + 插件；fake 或真实 backend 由启动参数选择 |
| **RN formal managed**（`tests/consumers/react-native-bleng`） | `just react-native formal-host-{android,ios}-managed-*` | 22 个 managed 场景（`scene_sequence.ORDER`），含 `adopt` 与 `adopt-platform` | App 自己的测试目标（instrumented / XCTest），**进程内**，无 Appium/WDA/tunnel |

共同点：都不依赖 UI 自动化服务器；场景是 host 拥有的声明式计划，App 用固定 `testid`
（Tauri）或 `run-status`/`action-ledger` 投影（RN）作答。三个概念的边界不要混：

- **软件**：fake backend / 模拟器 → 证明命令路径与机器面契约，**不是 RF**。
- **真机 RF**：物理 peer（nRF52840 Multifunction Fault v2）+ 真实控制器。
- **发布/冻结**：两个场景 lane 都不提供；它们只产出候选事实。

## 2. 待跑清单（`[x]` 只在对应候选上有 receipt；否则 `[ ]`）

读完这一节再决定从哪一格开始；**不要从旧报告反推当前通过**。勾掉一格就补上日期/报告链接。

### 不需要设备（软件门）

- [x] Tauri macOS 窗口：21 个 fake 计划（2026-11-29，含 `adopt-platform`）
- [x] 浏览器：`tests/consumers/desktop` 7 carrier specs + 21 个共享计划（2026-11-29）
- [x] `tauri::gate` / `react-native::tools-test` 离线门（每次改动后重跑）
- [x] RN 宿主 **minified release** 仍带完整 seam：
  `pixi run just react-native formal-host-android-minify` →
  `minified_seam=passed methods=28/28`（2026-12-02，`--expect-minified` 同时证明这份 APK 真的被混淆）。
  这条门存在的理由值得记住：R8 看不到 Rust 按名字的调用，无规则时同一份 seam 在 Tauri 侧丢了 26/28、
  在 AAR 侧丢了 29/30；RN 的 release 默认 **不** minify，所以缺陷会一直潜伏。
- [x] Tauri quickstart **minified release** 同样齐全：build 是人工步骤（系统 toolchain），
  然后 `pixi run just tauri::quickstart-android-minify` → `minified_seam=passed methods=28/28`（2026-12-02）。
  两个宿主共用 `tools/android/minified_seam.py`，它只读 APK 的 dex，不需要设备。

### Tauri Android

- [x] fake 全量 **21/21**（2026-11-29，重建 APK 后；OnePlus PHB110；含 `adopt-platform`）
- [x] fake：`adopt`（日志 `adopted peripheral 1`）
- [x] fake：`adopt-platform`（第 21 个：行上 `Adopt platform`，机器面
  `platform-adopt ... matches=yes`）
- [x] 真 RF：`radio-gatt`
- [x] 真 RF：`mobile-radio-notify`
- [x] 真 RF：`mobile-radio-descriptor`
- [x] 真 RF：`mobile-radio-adopt-platform`（2026-11-29：WebUI 行上 `Adopt platform`，机器面
  `platform adoption answered key=12 expected=12 matches=yes`，链路 `connection 2` 存活）
- [x] 真 RF：`mobile-radio-background`（12 s away window）
- [x] 真 RF：`mobile-radio-write-reject` / `radio-write-commit`（peer 决定）
- [ ] 真 RF：`mobile-radio-indication` 在本候选上重跑
- [ ] 真 RF：长时/压力窗口（现有规则：先不做，等候选收敛）

### Tauri iOS

- [x] 模拟器：`bootstrap=installed adapter=unavailable`（2026-11-29，重建 app 后）
- [x] 模拟器：**21/21** fake 计划（2026-11-29，含 `adopt` 与 `adopt-platform`；`adopt-platform` 12 步、
  `adopt` 11 步，均 `ios_scene=passed backend=fake`）
- [ ] **真 RF：全部**（需要签名真机；模拟器没有蓝牙，`.app` 签名/公证是人工步骤）

### RN Android（真机，managed 序列）

- [x] 20 条序列一次通过（2026-11-28，`.work/android-native-sequence/2026-11-28-d`）
- [x] `adopt`（第 21 条，单场景）与整条 **21/21** 序列（2026-11-29，12.3 min，重建 APK
  `86591cd8…`，`.work/android-native-sequence/2026-11-29-a`；每份 bundle `cleanup_errors=[]`，
  `host_gate=pending`）
- [x] `adopt-platform`（第 22 条，单场景真 RF，2026-11-29）：inventory 拿到 peer 的 `platformId`，
  `adoptPlatform` 不扫描地解析回**同一 key**（`platformAdopt=done`、`platformAdoptMatches=yes`）；
  `.work/rn-android-managed/2026-11-29-adopt-platform-b`
- [x] 本候选上整条 **22/22** 序列（2026-11-29，`.work/android-native-sequence/2026-11-29-g`，22 份 bundle
  离线 `integrity_status=passed`、`cleanup_errors=[]`）；本轮抓到一个机器面缺陷（pinned 区块越界，
  `action-ledger` 掉出屏幕），修法与哨兵见
  [报告](reports/2026-11-29-rn-pinned-surface-overflow.md)

### RN iOS（真机，managed 序列）

- [x] 20 条序列在 2026-11-27 的镜像上通过
- [ ] 本候选上重跑全序列
- [ ] `adopt`（第 21 条）
- [ ] 移动端自动化通道降级后的稳定性复核（XCTest 60 s 单位问题）

## 3. 前置条件

**Android**

- 一台已授权 USB 调试的设备；`adb devices` 只应看到你要用的那一台。
- **屏幕必须亮着并解锁，且测试包不能在跑**：场景的 `activate` 只能把窗口带到前台，锁屏/熄屏时前台仍是
  keyguard/launcher（表现为 `timed out before activate <package>`）；RN producer 还会拒绝接管一个正在
  运行的 App（`Android App/UID already running; refusing takeover`）——先
  `adb shell am force-stop <app-id>`。
- Tauri lane：APK 构建与安装按
  [`tests/consumers/tauri-bleng/APP.md`](../../tests/consumers/tauri-bleng/APP.md)；fake 计划不需要
  fixture、不需要授权弹窗。**dashboard 改过就必须重建 APK**（`dist` 在构建时嵌入），并且 Android
  构建要用 rustup 的 cargo（`cargo tauri android build …`），不要套 `pixi run cargo` —— pixi 环境里
  的 cargo 是独立安装，没有 Android std target。
- RN lane：Reviewed 候选（`--apk-sha256`/`--app-tree-sha256`）、instrumentation APK、fixture 的
  `--fixture-contract`/`--fixture-profile`/`--fixture-port`/`--fixture-resource-identity`，以及四个显式
  授权（`--authorize-install`、`--authorize-fixture-start`、`--authorize-bluetooth-permissions`、
  `--use-root`）。参数全集以 `formal-host-android-managed-scan --help` 为准。
- 真 RF 前，运行时权限可以预先 `pm grant`（App 自己会请求，但弹窗的 “Allow” 只能人点）。
- 一次只让一个 lane 拥有手机；不要让脚本结束别人的 adb daemon，也不要接管未知进程。

**iOS**

- Tauri lane：一个已启动的模拟器 + 已构建的 App（`adb` 式的推送不存在，宿主把计划写进 App 容器）。
- RN lane：已签名的真机 App + 已签名的 `.xctestrun`；`xcodebuild`/keychain 授权是人工步骤。

**Fixture（只有 RF 需要）**

- `just tauri::radio-fixture a [coordination]` 启动一个 provider 拥有的 nRF52840 会话；一次只管理一个
  fixture，用完 `peripheral::nrf52840-stop` 释放。
- 真机序列会把 fixture 镜像写进报告；**固件镜像换了，旧结果就不再描述当前候选**。

## 4. 执行顺序

### A. 先跑不需要设备的层

目的：先确认计划与 App 的机器面没有漂移，再上设备；否则会在真机上花时间调一个纯软件缺陷。

```sh
pixi run just react-native tools-test        # 计划语义、场景目录、宿主工具（1191 tests 级别）
pixi run just tauri::gate                    # 含 plan ↔ dashboard 守卫、场景目录、插件用例
pixi run just tauri::scenes                  # macOS 真实窗口，21 个 fake 计划（需要 GUI）
pixi run just desktop::desktop-e2e           # 真实 daemon + 真 Chrome，7 个 carrier + 21 个计划
```

### B. Android

1. Tauri fake 全量（软件门，不需要 fixture）：

   ```sh
   pixi run just tauri android-scenes
   # 每个计划一行 android_bootstrap=installed adapter=powered_on scene=passed backend=fake
   ```

   21 个计划都应出现；缺 `adopt` 或它是 `failed` 都要当缺陷处理。

2. Tauri 真 RF（需要 fixture 与真实设备；每次一个计划，便于定位）：

   ```sh
   pixi run just tauri::radio-fixture a .work/desktop-radio/notify
   pixi run just tauri::android-scene tests/scenes/mobile-radio-notify.json .work/desktop-radio/notify
   pixi run just tauri::android-scene tests/scenes/mobile-radio-descriptor.json
   pixi run python -m tools.tauri_mobile.android_scene \
     --plan tests/scenes/mobile-radio-background.json \
     --coordination .work/desktop-radio/background --background-after 22 --background-for 12
   ```

   整条 Rust Android 真机 lane 的入口（三个 fixture 会话、八个计划：第一段六个含 notify 握手，第二段 background 的离开窗口，
   第三段 auto-connect 的撤回/返回 peer）：

   ```sh
   pixi run just tauri android-rust-radio
   # 尾部 radio_sequence_status=0；auto-connect 段自带 scene=passed 与两个 handoff ack
   ```

   会话的 coordination 模式在启动时固定、`notification` 握手只能消费一次，所以需要不同 peer 行为的计划必须换会话，
   而不是在一个会话里叠约定。

   **改了计划里的 `handoff` 动词必须重建 APK**：词汇表是编入 App 的（`include_str!`），旧安装会以
   `scene=plan-error … is not in the vocabulary` 拒绝新计划。工具现在把这个拒绝当失败（无 `code=` 的 verdict
   也是 verdict），不会再把「计划从未运行」报成绿色。

   Android 对同一 App 有 **5 次扫描 / 30 秒** 的节流：背靠背启动多个会扫描的场景时，第六次会被静默丢弃，
   现场是 `advertisement` 列表**完全没有**任何行（连环境里的其他设备都没有），而不是“找不到 fixture”。
   `android-rust-radio` 因此在场景之间留了 10 秒间隔；手写序列时要自己留。

3. RN managed 全序列（21 条，真机 + fixture）：

   ```sh
   pixi run just react-native formal-host-android-managed-sequence \
     --output .work/android-native-sequence/$(date +%F)-a \
     <候选/授权/fixture 参数，见 formal-host-android-managed-scan --help>
   # 成功尾部：scene_sequence=passed scenes=...
   ```

   `--output` 在每次运行前必须是**不存在**的目录（引擎拒绝复用已有根）；同一天重跑就换后缀（`-b`、`-c`）。

   只想补新场景时用单场景入口：

   ```sh
   pixi run just react-native formal-host-android-managed-adopt \
     --output .work/android-native-adopt/$(date +%F)-a <同样的准入参数>

   pixi run just react-native formal-host-android-managed-scan --scene adopt-platform \
     --output .work/android-native-adopt-platform/$(date +%F)-a <同样的准入参数>
   ```

   `adopt-platform` 是单场景但用 scan 入口加 `--scene adopt-platform` 覆盖；它会经历
   scan → connect → `connected` inventory → `adoptPlatform(platformId)`，断言平台身份解析回**当前链路的
   同一个 key**（或后端整体 `not_supported`），不建立第二条链路。

### C. iOS

1. Tauri 模拟器全量（软件门；模拟器没有蓝牙，`adapter=unavailable` 是预期）：

   ```sh
   pixi run just tauri::ios-bootstrap           # bootstrap=installed adapter=unavailable
   pixi run just tauri::ios-scenes              # 21 个 fake 计划，一次一个 launch
   ```

2. RN managed 全序列（已签名真机，21 条）：

   ```sh
   pixi run just react-native formal-host-ios-managed-sequence \
     --output .work/ios-native-sequence/$(date +%F)-a \
     <候选/xctestrun/fixture 参数，见 formal-host-ios-managed-scan --help>
   ```

   如果默认 pixi 环境没有 Apple 工具链，用历史上一直用的入口：
   `pixi run -e apple-ci python -m tools.react_native.run_bleng_ios_scenes --output … <同样的参数>`。

   序列会自动应用 `--release-retained-app`：通过场景保留的 App 会挡住下一条的接管。

## 5. 判读规则

- **`scene=passed` / `scene_sequence=passed` 只表示这一步的断言与清理通过**，不是 RF、资源归零、ABI
  冻结或发布结论。RN 侧仍保留 `host_gate_status=pending`。
- **fake lane 的 `backend=fake` 是账据事实。** App 在收据里写下自己装了哪个后端；若本轮带
  `--backend fake` 而收据没有这一行，工具以 `android_backend=not-applied` 判本轮无效（而不是让一个
  真机后端的运行冒充 fake 结果）。2026-11-29 的第一次 21 条序列就因上一条真 RF 运行留下的前台进程
  在 `adapter` / `notify` 上失败，重跑 21/21；这个新断言把同类情形直接变成工具级失败。
- **pinned 面必须装得下。** 场景不滚动（Android 不渲染视口外子节点，手势只和注入器一样准）。
  App 的 pinned 区块以 `action-ledger` 为最后一个节点；Android driver 在每次 `activate` 后要求它在屏内，
  否则直接 `PlanError: the pinned surface overflows the screen…`。看到这条就把**新增控件/投影**压回去，
  不要去改场景——2026-11-29 的 `ccc-disable-reject` 超时就是 `action-ledger` 已掉出屏幕。
- **超时不是答案。** 每条能力都要求平台自己的回答：`done` 或带自身 `not_supported` 码的
  `unsupported`；`failed`/超时都要按缺陷查。
- **`adopt` 的判读**：平台答 `done` 或 `unsupported` 都合法；`adopt` 不建链。若 action ledger 出现
  `adopt-wait`，说明 App 发明了一个本不存在的操作 → 缺陷。
- **`adopt-platform` 的判读**：Android 上期望 `platformAdopt=done` 且 `platformAdoptMatches=yes`——
  平台身份必须解析回当前链路**同一个 key**（`no` 表示解析到了别的 peer，是缺陷）。核心无法解析
  身份的后端答 `unsupported` 也合法，但必须带自身 `not_supported`；`failed`/超时都不算答案。
  它有一条真实 wait，ledger 里应同时出现 `adopt-platform` 与 `adopt-platform-wait`。
- **`devicesPeer=no`** 是真事实（清单与实际链路分叉），不是“没读到”。
- 自动化通道降级（iOS 上曾出现 `press≈120 s` 而 `hittable≈0.1 s`）不是产品结论：先检查屏幕是否点亮、
  lease 是否干净，再怀疑 App。

## 6. 证据与报告

- RN：`<output>/<scene>/` 每场景一份 sealed bundle（`result.json`/`manifest.json`、driver 记录、每 phase
  receipt、fixture 与手机日志）；离线复核 `formal-host-scan-verify <attempt>`。
- Tauri：`--scene-out` 指定路径（`tauri::scene` 默认 `.work/desktop-scenes/<name>.json`），receipt 由
  App 自己产出并打印。
- 跑完按仓库惯例写 `docs/testing/reports/YYYY-MM-DD-<name>.md`：候选哈希、设备/模拟器、fixture 镜像、
  逐场景结果、**明确写出没跑的东西**（例如“iOS 真机未跑”“`adopt` 未跑”）。

## 7. 明确不做

- 不把 fake backend、模拟器或单元测试的结果写成 RF 证据。
- 不隐式选择设备、不 kill/重启外来 adb、不 flash/reset、不切换 DUT 射频、不关闭未知 App。
- 不从旧报告推断当前候选通过；每条结论都要有本次运行的 receipt。
