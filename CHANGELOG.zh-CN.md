# 更新日志

[English](CHANGELOG.md) | 简体中文

本文件记录 BLEngine 的所有重要版本变更，遵循
[Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 与
[语义化版本](https://semver.org/lang/zh-CN/)规范。

> 执行打包发布（`just package::release`）时，会自动从本文件与
> [`CHANGELOG.md`](CHANGELOG.md) 抽取对应版本说明，拼装进 GitHub Release 正文
> （`dist/release/<version>/RELEASE.md`，英文置顶 + 中文折叠块）。

## [Unreleased]

## [0.8.0] - 2027-01-02

### 新增

- 在 `@blengine/react-native` 与 `@blengine/tauri` 之间完全统一跨端 `BlengCentral` TypeScript 契约（`createBlengCentral`、`getBlengCentral`、`closeBlengCentral`、`BlengOperationError`、`BLENG_ERROR_CODES`、`BlengErrorCode`、`failureReason`、`shareLane`、`watchAdapter`、`watchEnd`、`run` 及全套 `Bleng*` 类型），并在隔离消费端通过编译期双向可赋值性（含 `exactOptionalPropertyTypes: true` 与 `skipLibCheck: false`）与运行时测试验证。
- 为 `BlengCentral` 补充 `Symbol.asyncDispose`，为各拉取流补充 `Symbol.dispose`（带 `Symbol.for` 回退以兼容 Hermes 与旧版 WebView），并新增 `@blengine/react-native/react` 子入口与可选 `react` peer 声明。
- 新增面向下游开发者与 AI Agent 的接入指南 [`skills/blengine/SKILL.md`](skills/blengine/SKILL.md)。

### 变更

- 将 `@blengine/react-native` 与 `@blengine/tauri` 全面改为预编译标准 ESM `dist/*.js` + `dist/*.d.ts` 产物及 `"types"` 优先的 `exports` 声明（不再附带悬空 `.js.map`），不再直接分发未编译的 `.ts` 源码。
- 将 `BlengProvider` 与 `useBlengCentral` 收口至 `@blengine/react-native/react` 子入口，使 `@blengine/react-native` 根入口实现零 `react` 运行时/类型依赖，并与 `@blengine/tauri` 根入口保持 1:1 导出一致。
- 将 `@blengine/tauri` 主入口收口为纯粹的跨端 `BlengCentral` 表面，原有底层 Tauri IPC 命令（`COMMANDS`、`PLUGIN_NAME`、`checkPermissions`、`requestPermissions` 及字符串句柄命令）移至 `@blengine/tauri/commands` 子入口。
- 将 `BLENG_ERROR_CODES` 与 `BlengErrorCode` 机械对齐至 `crates/bleng/src/failure.rs` 的真实线协议错误码（`bleng.operation.*`、`bleng.not_ready.*`、`bleng.busy.*`、`bleng.dispatch_rejected.*`、`delivery.*`、`central.*`）。

## [0.7.0] - 2027-01-02

### 变更

- 统一跨端 npm 包 ID 与 GitHub Release 发布归档命名：将 `@blengine/react-native-bleng` 重命名为 `@blengine/react-native`（发布归档 `bleng-react-native-<v>.tgz`），将 `@blengine/tauri-bleng` 重命名为 `@blengine/tauri`（发布归档 `bleng-tauri-<v>.tgz`），所有发布归档统一对齐 `<产品>-<平台>` 规范（`BlengFfiNative-<v>.xcframework.zip`、`bleng-android-maven-<v>.tar.gz`、`bleng-react-native-<v>.tgz`、`bleng-tauri-<v>.tgz`、`flutter_bleng-<v>.tar.gz`、`bleng-desktop-<v>-macos-arm64.tar.gz`）。

## [0.6.0] - 2026-12-31

### 新增

- `bleng-desktop mcp` 作为原生 Rust BLE 入口，在同一租约内支持扫描、连接、发现 GATT、读取和接收通知。`ble_*` 工具默认使用 Apple 真机诊断，无需 Python，模拟须显式指定。可单独授权扫描，或限定服务后连接和读取，订阅与写入分开授权。daemon、Dashboard 与 CLI 须一并升级至线协议 v13 以识别后端来源。操作提供会话内票据、类型化结果和错误。`doctor` 与 `status` 可输出 JSON。macOS arm64 CLI 作为第六份正式发行归档，内置 Dashboard 和 MCP。实验室工具仅在开发者构建中可用。仓库新增 DSH、Zed 及 Rust 客户端示例。
- RN 快速示例、RN 测试宿主和 Web/Tauri 工作台共用 React Strict DOM 视图，覆盖扫描、GATT、通知、会话控制与证据。原生 BLE、浏览器 WebSocket 和 Tauri IPC 仍各自独立；浏览器仍需本机 daemon。

### 变更

- RF 工具使用经核验的 `nrfix 0.4.0` wheel，Rust 与 Python 两端校验同一套 NDJSON 合同样例。故障场景使用单条非持续连接。离线复验检查实际操作、动态句柄、连接、代次与终态，并根据冻结 Profile 和原始步骤重新推导 App 观察结果，不回写旧证据。

### 修复

- 初始化被接纳后若收到失败终态，等待者统一观察到运行时故障，不再因线程调度而提前得到普通操作错误。
- 后端延迟批次分别等待释放。迟到广告和过期停止回调不再占用或终止其他扫描的观察通道。恢复领取的结果遵循截止时间及传输故障优先级，取消请求使用独立的有界队列预算。
- RN 场景重置保留清理失败；RN 和 Tauri 切换目标后丢弃旧描述符结果；Tauri 关闭后不再提供不可用的手动重开操作，退出计时器改在运行时内创建。
- 夹具事件队列有界，溢出时明确报错。Apple 直连 RF 测试补充已捕获 ATT 读取的 Abort 和独立延迟写入验证。

## [0.5.3] - 2026-12-25

### 修复

- **核心引擎、契约、FFI 与服务端（`bleng`、`bleng-core`、`bleng-backend-kit`、`bleng-ffi`、`bleng-wire`、`bleng-server`）**：
  - `EventIngressState::push` 改为在入口状态锁之外投递 sink 回调，`close()` 等待在途投递结束；强制有界 service UUID 过滤，并在命令/线协议 `Debug` 输出中脱敏 bond PIN。
  - 加固运行时 reservation/发布会顺序与取消：合并 disconnect reservation、将子状态事件延迟到待定 dispatch 之后、防止旧 delivery guard 覆盖新 claim、修复 dropped-wait 重试回退、在驱逐健康订阅前清除停用后的死通知，并新增发布顺序回归套件。
  - 将 `bleng-ffi` `Central` 拆分为 `central/{state,rollback,retire}.rs` 并启用全 crate `#![deny(unsafe_code)]`，增强强制回收与回滚屏障；将服务端会话操作追踪拆入 `serve/operation.rs`，限制 daemon 级 `auto_connect` 上限，并在 WebSocket 升级时释放 HTTP 连接许可。
- **平台后端（`backends/apple`、`backends/android`、`backends/in-memory`）**：
  - Android 抽取 `SeamLifetime`（进程租约、可重入命令/扫描门控、有序销毁）并拆分 adapter/GATT handler；以 generation+command 结算串行化 GATT 优先级与缓存刷新，处理 connect 竞态下的 disconnect，将 JNI SecurityException 映射为权限错误，统一扫描 MAC 大小写，并加固 bond token/pin 与 OEM 空回调路径。
  - Apple 抽取 `recovery.rs`/`watchdog.rs`，加固重入/外部 dispose 与管理器恢复，使 watchdog 超时以 fail-closed 方式退役链路并中止排队工作，修复持有读取时的 GATT 缓存刷新，避免畸形 CBUUID 触发 Objective-C 异常，并在 panic 后结算 disconnecting/cancelling 链路。
  - 内存后端生命周期与测试同步到加固后的契约行为。
- **跨端集成、前端、CLI 与 Quickstart（`react-native`、`flutter`、`tauri`、`frontends`、`examples`）**：
  - RN 与 Flutter 共享有界单拉取游标的终态/分离事件行为，校验写入与过滤字节输入，并加固 Hot Restart 与销毁屏障；Flutter 改为由插件生命周期接管并移除 Dart owner finalizer 依赖。
  - Tauri guest JS 拆分为 `types`/`errors`/`codec`/`transport`/`lanes`/`watch` 模块；插件生命周期独立成模块，并加固扫描/GATT/订阅/owner 退役与权限路径。
  - Dashboard Tauri 传输增加终态排空与 retired 错误处理；scene-contract 增加 descriptor 归一化辅助；桌面 CLI 的 `unix_cli` 拆分模块并补强信号/停机处理；三个 Quickstart 统一生命周期与销毁修复。
- **工具链、打包安全与 RF 自动化（`tools/*`、`tests/rf-rust`、`.github/workflows`）**：
  - 加固打包与归档校验，拦截符号链接、路径穿越、硬链接与 ZIP-slip；核验 npm/pub/Maven/SwiftPM 归档内部结构；补充 release-smoke 与打包回归测试。
  - 将 RF driver/evidence/session 编排拆为更小的 ledger 与 peer-hold 辅助，严格化 handoff/evidence 顺序、脱敏检查与租约/清理守卫；Layer 1 Rust RF 测试拆分为离线契约与 Apple 硬件套件。
  - 加固有界工具 I/O 捕获/超时清理、Android/iOS 平台租约与候选工具链，并修复 Just 配方与 CI 的 shell 引号及工作流环境变量插值。
  - 修复 iOS scene bridge `resolveSafePath` 的 stat/lstat 竞态（可能把刚创建的 handoff `.ack` 误判为悬空 symlink），并让 `tauri::ios-build` 从 `APPLE_DEVELOPMENT_TEAM` 或 `blengine.local.toml` 解析 Apple 开发团队。

### 变更

- **结构精简与文档**：
  - 将过大的 Android、Apple、FFI、服务端、CLI 与 Tauri 模块拆分为聚焦文件并统一契约校验器；同步 `api-freeze-inventory` 中新增的允许错误码。
  - 重写 `AGENTS.md`、新增 `AGENTS.zh-CN.md`，并在 packaging §6 补充发版 runbook（bump → check → verify → tag），从 AGENTS、README 与文档索引链接。

## [0.5.2] - 2026-12-24

### 修复

- **核心 Rust 引擎、FFI 生命周期与平台后端（`bleng`、`bleng-ffi`、`bleng-backend-kit`、`backends/apple`、`backends/android`）**：
  - 将 `bleng` 入口许可拆分为独立的控制事件、广播与按订阅隔离的通知预算，防止高频扫描或对端洪泛饿死健康订阅；通过 `SlotState` + `DeliveryGuard` 在 `wait()` 取消时保留已就绪操作句柄，确保关闭排空遇发布失败时不会跳过后端销毁，并将 `ScanDelivery::wait_native_ended()` 隔离至独立通知通道。
  - 加固 `crates/bleng-ffi` 跨语言宿主回收与重载屏障：启用全 crate `#![deny(unsafe_code)]`，将 C-ABI 保留入口（`bleng_central_{retain,retire,finalize_owner}`，Apple FFI 锚点 349 符号并纳入 Android AAR JNI 审计）收口至无条件编译的 `src/retention/abi.rs`，新增 `InFlightStart`/`InFlightShutdown` 强制回收、共享 `watch` 销毁屏障（`ForceRetireGuard`）及受预算约束的后台回滚销毁，并在进入关闭受理时立即注销 `LIVE_CENTRALS`。
  - 修复 `crates/bleng-backend-kit` 中 `TimerService::shutdown()` 从定时器线程自身重入调用时过早取走 worker `JoinHandle` 导致外部停机无法等待退出的问题。
  - 加固 `backends/apple`：派发前拒绝超长 `WriteWithoutResponse` 载荷，非 `PoweredOn` 时跳过 `cancelPeripheralConnection:` 并隔离断链直至排空/恢复，在评估管理器替换前清理失效恢复扫描态，并串行化 `dispose_inner()` 与代理队列排空及重入保护。
  - 加固 `backends/android` 与 `BlengSeam.java`（33 个 R8 守护静态 JNI 入口）：活跃会话强制仅查拓扑缓存、在 `gattCallbackHandler` 串行化 API < 33 写操作并带取消认领、隔离并发 `refreshGattCache` 与发现/I/O、在清订阅完成后派发挂起发现、为 `removeBond` 增加单调令牌与有界 LRU 水位线、在释放租约前新增 `closeAllGatts`/`stopAnyScan`/`drainGattCallbacks` 清理，并防护 OEM 空回调。
- **跨端集成、Daemon 服务端、CLI、Dashboard 与 Quickstart 示例**：
  - **Flutter 与 React Native**：在 Android/iOS/macOS 插件补齐按 isolate 隔离的 Flutter Hot Restart 回收屏障；在 iOS `NativeBlengBridge.mm` 锁内登记 `retireGroup_` 以消除卸载等待竞态；在 RN 与 Flutter 扫描/订阅 Facade 销毁期保留已缓冲/在途的显式原生终结事件（收口至共享 `BatchedPullCursor`）；修复 Swift Release ARC `deinit` 锁序；修正 `hook/build.dart` 在 `BLENG_MACOS_DYLIB` 为空字符串时的回退逻辑。
  - **Tauri（`tauri-plugin-bleng` + `@blengine/tauri-bleng`）**：补齐 `beginStopScan` 与 WebView 重载回退，将 Android 权限缓存改为 5 s TTL，在挂载 Android 插件与权限前先解析 `BackendChoice`（避免 `dev-fake-backend` 触发系统弹窗），关闭时将未关通道按 `OwnerRetired` 退役，防护 `adapter_next` 无状态 panic，并为 `RunEvent::Exit` 关闭等待加上限时边界。
  - **服务端、CLI、Dashboard 与 Quickstart（`bleng-server`、`bleng-desktop`、`frontends/dashboard`、`examples/*`）**：在 HTTP 写/刷新/关闭路径同样轮询 `BoundedHttpStream` 超时防止慢读占满 permit；断开被取消服务端 Future 的 `Arc<Daemon>` 循环引用；保留异常断连与满容量重连时的宽限租约；关闭时清理 HTTP token 文件并修复 `--no-socket` 误删默认 token；在打开蓝牙前校验 CLI `scan` 参数；递归校验 Dashboard WS token 与全部 `ServerFrame` 变体并防护原型链键；修复三端 Quickstart 扫描/连接/订阅卸载竞态（并将 `examples/flutter-bleng-quickstart` 对齐至 `flutter: '>=3.44.0'`）。
- **打包安全、CI/Release 与 RF 工具链（`tools/packaging`、`tools/rf`、`tools/platform`、`.github/workflows`）**：
  - 为 `@blengine/react-native-bleng` 与 `@blengine/tauri-bleng` npm 归档注入并强制校验根 `LICENSE`，禁止 `.kotlin` 缓存混入 pub 包；在 `apple_uniffi.py` 中按 slice 与头文件精确校验 `_uniffi_`/`_ffi_` 符号及 retention 入口；加固打包与平台工具的符号链接、路径穿越、ZIP64 与陈旧租约校验；在 CI 与 Release 工作流补齐 Apple FFI 锚点及已检入绑定 `SHA256SUMS` 校验。
  - 加固移动端 RF 会话编排与离线验签（`tools/rf/{evidence,ios_runner,managed_native}.py`、`tools/platform/{ios,android}/candidate.py`），强化有序 `host_actions`、递归原始标识脱敏校验、有界 `Info.plist` 读取、`copytree` 前 `.app` 指纹校验、外部包进程隔离及逐场景实机身份检查点。

### 变更

- **跨平台条件编译收口与多 crate 代码收敛**：
  - 将分散的平台 `#[cfg]` 收口至单一平台边界模块，覆盖 `crates/bleng-ffi`（`retention/abi.rs`）、`crates/bleng-server`（`serve/{transport,unix}.rs`、drop 自动中止会话写任务与受追踪取消任务）、`examples/desktop/cli`（`signal.rs` 与 `unix_cli.rs`，恢复非 Unix 目标编译及 `--stdio`/`--no-socket --http` 服务端支持）、`backends/apple/src/restore.rs` 与 `integrations/tauri-plugin-bleng`（统一 `platform` 边界）；统一 `bleng` 有界事件缓冲、零拷贝通知载荷派发与单次分支路由，公共 ABI 零变更。
- **配方统一与双语文档对齐**：
  - 将第一层与第二层 RF 配方统一收口至 `just/rf/mod.just`，清理遗留 `mutagen` 辅助脚本与退役配方，并同步 28 份英文与简体中文测试、ABI 冻结、集成、API 及 Quickstart 文档，使其与当前单轨架构（`BlengSeam` 33/33、wire `v12`、47 条 Tauri 命令、纯 SwiftPM Apple 分发）保持一致。

## [0.5.1] - 2026-12-23

### 修复

- **核心引擎、FFI 与平台后端（`bleng`、`bleng-ffi`、`backends/android`、`examples/desktop/cli`）**：
  - 修复 `crates/bleng` 在 Path-B 乱序断链失败（`CommandCompleted(Err)` 先于 `ConnectionStateChanged(Some(cmd), Err)` 到达）下的状态机漏洞：保留 `last_failed_disconnect` 溯源，覆盖预派发子命令缓冲（`gatt`/`io`/`subscriptions`/重试 `disconnect`）、同链 waiter 结算（`WaiterError::Disconnected`）、被拒子命令重放分类，以及 `ConnectionLane` 的 `Requested` vs 被动断链 `Unrequested` 归因；放宽 `has_earlier_subscription_terminal` 避免误报 `ValueOverflow`。
  - 修复 `crates/bleng-ffi` `pull_observation` 在 `.await` 前持有强引用 `Arc<Bleng>` 导致释放 `Central` 时未决观测无法立即以 `OwnerClosed` 退出的问题。
  - 在 Android `BlengSeam.java` 中用 `BOND_PIN_LOCK` 与进程单调 `latestBondTokens` 同步配对 PIN 生命周期，将 `createBond` 防护收紧为 `latest >= token`，移除 `clearAllPendingPins()`（`unwatchBonds`）对高水位 tombstone 的清空，并在 `AndroidBackend::dispose_inner()` 销毁期补发 `clear_pending_pin`。
  - 修复 `examples/desktop/cli` 在发送帧前未校验 `Session::exchange` / `resolve_peer` 超时溢出的问题，并在订阅与期待循环中跳过非终结 `ConnectionEnded` / `StopRequested` 帧、提升 `ScanStop` 排空预算。
- **前端与移动端测试宿主（`frontends/dashboard`、Tauri、React Native、Flutter）**：
  - 修复 `tests/consumers/flutter-bleng` `WorkbenchController` 异步围栏与台账结算顺序：引入 `_disposed`、`_runEpoch`、`_ledgerGen` 与 `_ActionRef`，解决 `awaitEnd` 先于 `disconnect.wait()` 触发时 `disconnect-wait` 永久 `pending`、跨 `startScan` 重置的陈旧连接/查询覆盖当前状态以及 `dispose()` 后通知抛错等问题。
  - 修复 `frontends/dashboard`（`tauri.ts`、`sceneHarness/controller.ts`）未分离旧扫描/订阅通道及 `useDaemon.ts` `platformAdopt` 错误误归因；将 `examples/tauri-quickstart` 切换为 `watchEnd`；修复 Tauri `scene.rs` IIFE 与 `background`+`activate` 返回对象格式；将 `tests/consumers/tauri-bleng/src/lib.rs` 观测代次改为单调 `AtomicU64`；加固 Android `MainActivity.onStop()` 保活启动条件并串行化 `NativeProcessIdentity.swift` 回调。
- **RF 编排、夹具控制器与打包安全（`tools/rf`、`tools/packaging`、`tests/peripherals/nrf52840`）**：
  - 将 `tools/rf/managed_native.py` 硬编码超时替换为平台会话上限，分离场景边界校验与 per-handoff 权限检查，统一使用 `.absolute()` 保留符号链接拦截能力；在 `tools/rf/evidence.py` 强制严格整型检查与故障场景必填 `host_actions`；在 `inproc_driver.py` 资源非零失败前先落盘失败 `result.json`；在 `probe.py` 通过 `BaseExceptionGroup` 保留清理期致命中断。
  - 加固 `tests/peripherals/nrf52840/nrfix_controller.py`（修正 `_connected` 复位、排空未读响应队列、消费 `resolve_fault` ACK、覆盖 `stdin.write` 与 `wait` 全段 `BaseException` 子进程回收），并将 `inventory.py` 的 `pyserial` 延迟至 `enumerate_serial_ports()` 内部导入。
  - 加固 `tools/packaging/{dist,android_audit,fingerprint}.py`：在 `_safe_child`、`check_tree`、`_copy_pub_entry`、`_deterministic_tarball`、`_deterministic_zip`、`verify_{npm,pub,maven,swiftpm}`、`_write_release` 与 `audit_maven` 全链路拒绝符号链接与路径逃逸（含 `"."`）；在 `stale_release` 捕获 `PackageError`；将 `tools/packaging/release_assets.py` 加入 `PROFILE_INPUTS["apple-bleng"]`。

### 变更

- **架构减法、单一事实来源（SSOT）与无环工具链 DAG**：
  - 将锁定的纯 Rust PyO3 `abi3` 夹具 wheel 升级至 **`nrfix 0.3.1`**。
  - 在 `bleng-core` 收口 L0 参数校验（`validate_timeout_ms`、`validate_mtu`、`validate_phy_preference`），在 `bleng-backend-kit` 共享 `att_error_category`，在 `frontends/scene-contract/scanFilter.ts` 共享 `formatAdvertisementSummary`，在 `tools/scenes/receipts.py` 统一 `SHUTDOWN_RESOURCE_KEYS` / `is_zero_shutdown_resources`，在 Flutter 中将 12 个两阶段异步处理收口至 `_runTwoPhase`，并移除未使用的 `async-trait` / `getset` 与 `backends/apple/src/lease.rs`。
  - 清理 8 个废弃 Python 工具模块及 `tools/platform/android/state_control.py` 中已退役的 DUT 射频开关方法；通过抽离 `tools/rf/spec.py` 与 `tools/packaging/android_audit.py` 彻底消除全部 7 处 Python 隐藏循环/反向导入（由 `tools/tests/test_layout.py` 强制守护）。

## [0.5.0] - 2026-12-22

### 新增

- **全栈 BLE 连接 PHY 查询与协商 API（L0–L3，`BLENG_CONTRACT_VERSION` `8 → 9`，`PROTOCOL_VERSION` `11 → 12`）**：
  - **L0（`bleng-core`）与 L2（`bleng`）**：新增 `BlePhy`（`Le1m`、`Le2m`、`LeCoded`）、
    `CodedPhyOption`（`NoPreferred`、`S2`、`S8`）、`PhyMask`、`PhyPreference`、`PhyInfo`、双模式
    `PhyCommand` / `BleCommand::Phy`、`BleEvent::PhyRead`、`OperationKind::Phy`、`PhyOperation`
    及 `Bleng::begin_query_phy` / `Bleng::begin_request_phy`（经由串行链路 I/O 通道 `IoKind::Phy`）。
  - **L1 平台后端**：Android 后端在 `BlengSeam.java`（R8 守护的 JNI 入口 `30/30`）上接入
    `BluetoothGatt.readPhy()` / `setPreferredPhy()` 与 `onPhyRead` / `onPhyUpdate`，通过独立
    `IoKey::{PhyRead, PhyUpdate}` 隔离对端自发 PHY 变更；Apple CoreBluetooth 诚实返回类型化
    `CommandDispatchError::NotSupported`；`bleng-backend-in-memory` 维护每条连接的活跃 PHY 状态。
  - **L3 集成、CLI、Dashboard 与移动端 RF**：在 `bleng-ffi`（`CentralPhy`）、`bleng-wire` /
    `bleng-server`（`queryPhy` / `requestPhy` / `phy` 帧）、`bleng-desktop phy`、Tauri
    （`begin_query_phy` / `begin_request_phy`，共 47 条命令）、React Native 与 Flutter 中统一暴露
    `beginQueryPhy` / `beginRequestPhy` 及共享 `validatePhyPreference` 校验；重新生成 `ubrn`、
    `uniffi-dart`、Apple C 符号锚点（`348` 个符号）、6 份受审 `api-snapshots/` 与
    `abi-freeze-inventory.md`；并将 LE 2M PHY 查询与协商接入 RN / Flutter / Tauri 三端共享
    `link-facts` 移动端 RF 场景（42 字段 `run-status`）与桌面 `tests/scenes/link-facts.json`
    （Tauri + Playwright 端到端）场景。
- **双层 RF 测试架构 — 第一层单轨 Rust 直连 RF 套件（`tests/rf-rust`，`bleng-rf-rust`）**：新增完全由
  冻结 Profile 驱动的 Tokio 原生 Rust RF 集成测试 crate，唯一使用 `nrfix gatt` 全双工 COBS + CRC-32
  协议并基于板端实时 `Hello.handles` 按角色名自动解析句柄，支持自动读取 `blengine.local.toml` 中的
  DK-A/DK-B 配置，且 `Drop` 异常退出时自动优雅发送 `finish` 释放板端会话：
  - `just test::rf-rust` 运行 **18 个与 `tools/scenes/catalog.py` 对齐的离线 `FakeBackend` 契约场景**，
    覆盖 Profile 解析、`blengine.local.toml` 自动发现、扫描与负向服务过滤、GATT 与描述符读写、通知/指示、
    `IndependentSnapshots` / `Exclusive` 冲突矩阵、GATT 会话失效、连接取消零幽灵链路、挂起读取消与通道恢复、
    连接拒绝、`auto_connect` 契约、被动断链、双连接对端丢失、`adopt_platform` 免扫描重连、MTU/RSSI/
    连接优先级/缓存刷新/配对绑定、单轨 `nrfix gatt` 协议与突发流 PRNG 校验及 `shutdown_checked()` 资源归零。
  - `just test::rf-rust-apple`（`--features apple-backend`）运行 **21 个 macOS CoreBluetooth +
    nRF52840 DK-A/DK-B 真机 RF 场景**，覆盖基础读写与写拒绝、写提交与读拒绝、CCC 启停拒绝、通知/指示流、
    订阅期并发读、描述符读写与链路信息、挂起读取消（`NotCancellable` + `ResolveFault`）与通道恢复、
    排队读取消（`CancelOutcome::Requested`）、5 秒 Apple I/O 看门狗超时退役、传输中被动断链
    （`disconnect_on_capture`）与 `AbortFault`、Service Changed 失效与动态增删服务重发现、
    LE 2M PHY 提速协商 + 大 MTU 读写/通知 + 16 包 `WriteWithoutResponse` 吞吐、不可连接恢复时的
    `auto_connect` 自动重连、不可连接广播与连接取消、`adopt_platform` 免扫描重连、租约续期与突发流中止、
    被动断链恢复、多轮重复恢复、双板对端丢失、32 包硬件突发流吞吐与完整性及动态广播/动态 GATT 变更。
- **第二层共享单轨控制器与 Profile 加载器（`tests/peripherals/nrf52840/nrfix_controller.py`、
  `tests/peripherals/nrf52840/fixture_profile.py`）**：
  抽离跨桌面与 RF 编排共用的全双工 `nrfix gatt` NDJSON 控制器（`NrfixGattController` / `NativeGattOwner`，
  覆盖 `arm-fault`、`resolve-fault`、`publish`、`end-link`、`renew-lease`、`update-advertising`、
  `mutate-gatt` 与优雅 `finish`）以及优先对接纯 Rust PyO3 `nrfix.load_profile` 的 Profile 加载器，
  并补充完整单元测试（`tools/tests/rf/test_nrfix_controller.py`），使 `tools/desktop/`、`probe_tauri.py`
  与 `probe_native.py` 彻底解除对旧纯 Python `nrfix.profile` 的依赖。

### 变更

- **切换纯 Rust PyO3 `nrfix` wheel 并统一移动端单轨 RF 证据链**：
  - 移除旧版纯 Python `nrfix-0.2.0-py3-none-any.whl` 与历史 `nrftest-0.2.0-py3-none-any.whl`，在
    `pixi.toml`（`[target.osx-arm64.pypi-dependencies]`）固定纯 Rust PyO3 `abi3` wheel
    （`nrfix-0.3.0-cp312-abi3-macosx_11_0_arm64.whl`）；全仓库生产 Python 代码彻底消除对旧
    `nrfix.btp` / `nrfix.fixture` / `nrfix.profile` / `nrfix.resource_lease` 的全部依赖。
  - 将 `tools/rf/driver.py`、`tools/rf/targets.py`、`tools/rf/managed_native.py`、`tools/rf/probe.py`、
    `tools/rf/ios_runner.py`、`tools/rf/android_runner.py` 与 `tools/rf/evidence.py` 统一收口到
    单轨 `nrfix gatt` + `nrfix inspect` 与 v2 封存证据链（每场景 `bundle.json` + 批次 `session.json`，
    含前后置空闲巡检、SHA-256 制品钉死、故障终态校验与脱敏设备摘要）。
  - 删除 25 个已退役的 BTP / DirectFixture / P0–P5 迁移对比模块（`tools/rf/{runner,fixture,
    fault_evidence,peer_hold,probe_fixture,probe_service_changed,probe_subscribed,manual_bonding,
    apple_watchdog,candidate_replay,candidate_apple,candidate_compare,native_apple,native_compare,
    native_boundary,native_binding,native_advertising,native_reconnect,native_recovery,native_dual,
    native_mobile,verify_native_mobile,managed_evidence}.py` 及 `tests/peripherals/nrf52840/support/
    {hold_fixture,session_receipts}.py`）与对应过期测试，并移除退役的 `manual-bonding` 与
    `apple-watchdog` Just 配方。
- **桌面 RF 瘦身、移除 `bleak` 与双板就绪检查单轨化**：将桌面 Python RF 收敛为轻量级
  UI/WebView/WebSocket 冒烟（`tools/desktop/native_basic.py` 与精简版 `tools/desktop/scene_host.py`），
  退役 5 个与 Layer 1 Rust 套件重复的桌面 Python BLE 故障/订阅/恢复/双板运行器
  （`tools/desktop/{native_faults,native_subscription,native_recovery,native_two_peers,
  native_peer_loss}.py`）、9 个孤立的 `tests/scenes/radio-*.json` 计划、两层薄转发垫片
  （`tools/desktop/native_fixture.py`、`tools/rf/android_runner.py`）及对应冗余 Just 配方；
  从 `pixi.toml` 移除历史第三方蓝牙依赖 `bleak` 及旧脚本 `tools/rf/{scan_ble,verify_fixture}.py`；
  删除 1,848 行孤立的旧文件标记 Apple RF 测试（`backends/apple/tests/{rf_gatt,rf_scan,
  rf_timeout}.rs` 及 `common/`）；将 `tests/peripherals/nrf52840/native_readiness.py` 升级至单轨
  `nrfix gatt` / `nrfix inspect`，移除指向已删除 `nrfix.fixture.capture` 的失效配方，并适配纯 Rust
  PyO3 `nrfix.load_profile`（槽位身份漂移策略收口至 BLEngine 侧校验）。
- **收紧 BLEngine 与 `nrfix` 职责边界**：将仅属 Central 侧的桌面宿主与回执校验收口到
  `tools/desktop/scene_host.py`，将原生摘要与 JSON 校验收口到 `tools/rf/native_codec.py`，并将
  多板本机配置校验迁入 `tests/peripherals/nrf52840/device_config.py`；移除旧版 DirectFixture 桌面
  运行器（`tools/desktop/faults.py`、`tools/desktop/peer_loss.py`），解除活动原生 RF 入口对退役
  迁移脚手架的耦合。

### 移除

- **清理退役 DirectFixture / 旧 BTP 封装、迁移期实验脚本与失效握手标记**：删除
  `tests/peripherals/nrf52840/{direct_fixture,provider,multi_fixture,multi_fixture_peer_loss,desktop_fault,desktop_ccc_fault,candidate_peer}.py`、
  P0–P5 迁移期实验与对比运行器（`tools/rf/{candidate_stream,mobile_compare,native_ack,native_change,native_retirement,native_stream,probe_ios_loss,probe_ios_restore,pyo3_apple,pyo3_held,pyo3_worker}.py`）
  及 23 套过期单测、重复适配层 `tests/rf-rust/src/wire_fixture.rs`，并从
  `tests/scenes/spec/handoffs.json` 移除无消费者使用的 `peer-withdraw` / `peer-return` 标记；
  同步对齐 `tests/peripherals/nrf52840/inventory.py` 与纯 Rust `nrfix._native.dk_inventory()` 返回结构。
- **P7 正式退役 Zephyr 测试夹具后端**：从 `python -m tools.rf` 移除 `--fixture-backend zephyr-v2`
  与 `--reference-only`，并清理旧版手动 Zephyr/DirectFixture Just 入口（`desktop::apple-fixture`、
  `tauri::radio-fixture*`、`tauri::apple-radio-scenes`、`tauri::apple-scene-coordinated`、
  `tauri::apple-peer-loss`、`peripheral::nrf52840-zephyr-readiness`、`peripheral::nrf52840-direct-*`、
  `peripheral::nrf52840-{doctor,ready,status,stop,desktop-session}`）。全部活动移动端与 macOS
  桌面/Tauri RF 入口现唯一路由至固定摘要的 Rust/Embassy `nrfix` 原生夹具（`--fixture-backend native`）。

## [0.4.0] - 2026-12-21

### 变更

- **精简五归档 GitHub Release 布局**：发布改为导出五个归档（`react-native-bleng-<version>.tgz`、
  `tauri-bleng-<version>.tgz`、`flutter_bleng-<version>.tar.gz`、`bleng-android-maven-<version>.tar.gz`、
  `BlengFfiNative-<version>.xcframework.zip`）以及 `SHA256SUMS` 与 `release.json`。npm 附件名去掉
  `blengine-` 前缀，各生态包名与坐标保持不变。
- **自包含 Tauri 前端包**：`@blengine/tauri-bleng` 已内含生成的类型（`guest-js/core-types.ts`）。升级时
  请移除单独的 `@blengine/bleng-core` 归档依赖及相关包管理器覆盖配置，并配套使用同版本 Git 标签或
  本地源码中的 `tauri-plugin-bleng`。
- **共享精简移动端原生二进制**：React Native 与 Flutter 共用 Apple XCFramework ZIP 和精简版
  `dev.blengine:bleng` Android AAR。AAR 不再引入 JNA 与 Kotlin 协程依赖；完整 SwiftPM 工程和生成的
  Kotlin 绑定仅供内部测试。
- **切换至 Rust/Embassy 原生 RF 测试夹具**：生产 RF 入口（`tools.rf`、ABI 冻结闭环设备步以及公开
  macOS 桌面/Tauri RF 通道）现显式路由至固定摘要的 Rust/Embassy `nrfix` 原生夹具
  （`--fixture-backend native`），旧版 `zephyr-v2` 仅保留显式 `--reference-only` 历史参考回放。
- **逐平台原生 wheel 准入核验**：`tools/fixture_runtime.py` 支持仓库内按 SHA-256 固定的 `nrfix`
  wheel（含逐平台 `cp312-abi3` 原生 wheel 的操作系统/架构标签与 macOS Mach-O CPU 头校验）。移动端故障
  复验须核对夹具运行时、固件票据、终态与应用回执；旧记录请通过历史清点入口查阅。

### 修复

- 统一修复流测试、移动端、双板、Service Changed 与 PyO3 等原生 RF runner 的 `connected` 事件校验
  （`expect_connected`），兼容并严格校验新版 `nrfix gatt` 携带的 `binding_sha256` 字段。
- 完善原生桌面断链、指示、自定义 ATT 拒绝码与恢复协调的快照串联及空闲清理复核。

## [0.3.0] - 2026-12-15

### 升级须知

- **绑定与原生二进制须配套升级。** GATT 失效接口增加了原生符号。React Native 和 Flutter 发布包的 SwiftPM
  清单已写入 Apple XCFramework 的下载地址和校验值。XCFramework 新增 macOS 12+ 支持（arm64 和 x86_64）。
  Flutter macOS 与 iOS 共用这份静态库。如果增量构建仍打包旧版 `bleng_ffi.framework` 或
  `libbleng_ffi.dylib`，请清理应用构建产物后重建。
- **桌面守护进程与客户端须同步升级。** 协议 11 拒绝旧版握手。要取消指定的连接尝试，请在 `connect` 和
  `cancel` 中传入同一个 `requestId`。通知值新增 `subscription`。收到 `gattInvalidated` 后，请丢弃
  `connection` 和 `session` 对应的旧服务与属性信息。连接本身可能仍然有效。
- **请及时消费扫描结果。** 原生扫描队列的广播积压上限从 256 条降至 64 条，字节上限仍为 256 KiB。
  溢出会结束本次观察。如果原生扫描仍在运行，请先显式停止再重启扫描。

### 新增

- React Native 和 Flutter 新增 `session.awaitInvalidated()`，Tauri 新增 `awaitGattInvalidated(connection, session)`。
  无需订阅通知即可感知 GATT 数据库失效。等待超时后可在原会话上重试。数据库失效后，若连接仍有效，请重新发现服务并显式恢复订阅。
  使用自定义 Tauri 权限清单时，请为该调用添加 `bleng:allow-gatt-invalidated`，默认和只读权限集已包含它。
- Android 13+ 支持在订阅稳定后读取同一特征。Apple 和 Android API 31–32 仍要求互斥访问。
  所有平台在启停通知期间都拒绝读取同一特征，写入可以排队。

### 变更

- Android `reportDelayMs` 从最高 5,000 毫秒放宽至完整的 32 位无符号整数范围。
  Tauri 限时扫描从引擎确认启动时开始计时，推迟调用 `waitUntilStarted()` 不再延长扫描。
- React Native 和 Tauri 在调用原生层前校验扫描参数中的数值。React Native 还会在转换前校验 MTU。
  Flutter 要求超时值为整毫秒，传入 1.5 毫秒等非整毫秒的时长会返回 `invalid_timeout`。

### 修复

- Apple 在适配器丢失后可在安全条件满足时更换 CoreBluetooth 管理器。应用需要重新获取外设、连接并订阅。
  系统持续持有旧管理器时，可能需要新建 owner。
- 为防止迟到通知被当作读取结果，Apple 平台停用通知后仍会拒绝读取同一原生特征对象。
  若重新发现仍返回该对象，请重新连接后再发现服务。
- 蓝牙开启时，Android 分别处理扫描权限和连接权限丢失事件。通知清理只阻塞受影响连接的后续原生 I/O。
- 同一扫描或通知游标上的重叠拉取会报告 `delivery.pull_busy`，已有拉取保持有效。
  暂停 Flutter 事件流时会暂停新拉取和空闲超时重试。

### 维护者须知

- 将 `blehub.local.toml` 改名为 `blengine.local.toml`，按模板迁移到 `BLENG_` 环境变量并为每块 DK 指定配置。
  RF 测试改用锁定版本的 `nrftest` 直连 BTP 运行时，移除了对 AutoPTS 和 `socat` 的依赖。
- 新增维护者指南，以一次 GATT 读取串起引擎各层。三端接入共用接口行为测试。
  发布检查会实际构建打包后的 SwiftPM 目录，并通过隔离的消费项目验证最终 npm 发布包。

## [0.2.1] - 2026-12-11

### 新增

- **Flutter 全面支持 SwiftPM（iOS & macOS）**：新增 `ios/flutter_bleng/Package.swift` 与
  `macos/flutter_bleng/Package.swift`（要求 Flutter `>= 3.44.0`），并引入机械生成的 C 符号锚点
  `CBlengFfiAnchor`，确保全部 336 个 Dart FFI 与生命周期回收符号在 iOS 静态链接和 Release
  死代码裁剪（`DEAD_CODE_STRIPPING = YES`）下完整保留，无需 `-force_load` 或 SwiftPM
  `unsafeFlags`。
- **纯 SwiftPM 打包与清单预览**：新增 `just package::flutter-spm-manifest`，与
  `just package::rn-spm-manifest` 一并支持将本地路径改写为指向 GitHub Release 产物
  `BlengFfiNative-<version>.xcframework.zip` 的 `.binaryTarget(url:, checksum:)` 清单。

### 变更

- **React Native 升级至 0.89.0 并切换 SwiftPM**：全仓 RN 包、Quickstart 与正式 iOS 宿主升级至
  React Native `0.89.0`（`@react-native/community-cli-plugin@0.89.0`、
  `@react-native-community/cli@21.1.2`），正式 iOS 宿主迁移至 RN 0.89 SwiftPM 自动链接
  （`BleHubBlengHost.xcodeproj` + `ReactNativeSPM`）。
- **Apple 原生暂存与头文件命名空间收口**：将静态库 XCFramework 头文件与 `module.modulemap`
  归入 `Headers/BlengFfiNative/` 命名空间，根治与 `ReactNativeHeaders.xcframework` 的构建冲突；
  RN 与 Flutter 直接共享 `.work/staged/apple-bleng` 下的同一份 `BlengFfiNative.xcframework`。
- **发布流水线升级**：`tools/packaging/dist.py`、`just/package/mod.just` 与
  `.github/workflows/release.yml` 将 Apple 打包类型由 `podspec` 全面替换为纯 `swiftpm`。

### 移除

- 彻底移除 Flutter 侧 CocoaPods 文件（`ios/flutter_bleng.podspec`、`macos/flutter_bleng.podspec`、
  `Podfile`、`Runner.xcworkspace`）以及 RN 侧 CocoaPods 宿主与工具链（`Podfile`、`Podfile.lock`、
  `Gemfile`、`ios_pod_*.{py,rb}`、`BlengFfi.podspec`、`.work/staged/apple-bleng-react-native`）。
  `integrations/react-native-bleng/BlengReactNative.podspec` 精简为 14 行纯发现占位桩，仅用于满足
  `@react-native-community/cli-config-apple@21.x` 的自动链接探测契约。

## [0.2.0] - 2026-12-10

### 新增

- **提交与推送门禁（`lefthook`）**：新增 `lefthook.yml`，接入并发 `pre-commit`（Rust/Python/Just
  格式、Ruff 检查、Mermaid 校验、版本同步、三端 API 对齐、ABI 冻结清单）与 `pre-push`（全量
  lint + 6 份 ABI 快照校验）。
- **版本单一真源化**：构建脚本与 Gradle 发布坐标（`android_aar.py`、`stage_apple.py`、
  `build.gradle.kts`、宿主 `build.gradle`）改为动态读取仓库根 `VERSION`，并在 CI / Release 流程中
  以 `just package::version-check` 强制拦截版本漂移。

### 变更

- **三端（RN / Tauri / Flutter）API 心智模型统一**：
  - **React Native**：将 `UbrnCentral` 与 `CentralFacade` 扁平化为 `CentralOwner`，无参方法收敛为
    只读属性，公开类型迁至 `src/types/`，`close()` 统一返回 `Promise<void>` 并提供 `isClosed`，
    所有拉取通道新增 `events()` `AsyncIterable`，关闭后拒绝统一投影为 `central.closed` /
    `bridge_failure`。
  - **Tauri**：`DEFAULT_TIMEOUT_MS` 对齐为 `10_000` ms，`adopt_platform` 改名为
    `begin_adopt_platform`，取消方法直接返回 `CancelOutcome`，对齐 `BondProgress` 联合类型、
    `Subscription.cancelEnable()`、`ScanLane.isScanning`、`events()`、`isBlengError`/`isBlengTimeout`
    及默认订阅模式 `platformDefault`。
  - **Flutter**：对齐 `beginAdoptPlatform`、`Subscription.cancelEnable()`、sealed `BlengBondProgress`、
    `central.closed` / `bridge_failure` 与 `10 s` 默认超时。

### 修复

- **Tauri 连接关闭竞态**：修复 `connection_end` 与订阅清理的竞态条件，并稳定 `submission_cap` CI 测试节奏。
- **Pre-push `sccache` 竞争**：在 `lefthook.yml` 的 `pre-push` 中串行化 Rust lint 与 ABI 快照任务。

### 移除

- 彻底清理旧 Nitro 桥残留（`BlengObject`、`FacadeObject`、`BlengCloseResult`、`src/pending.ts`、
  `src/create-central.ts`、`BLEHUB_NITRO_RUNTIME`）及相关文档与测试引用。

## [0.1.1] - 2026-12-08

### 变更

- **三端惯用 API 打磨**：
  - **Flutter (`flutter_bleng`)**：统一异常为 `BlengOperationException`，单次操作收敛为泛型
    `BlengOperation<T>`，引入 Dart 3 sealed 事件类与 `.events()` `Stream`、`Duration` 超时、
    `BlengScanOptions`/`BlengServiceData`，移除冗余的 `BlengCentral.initialize()`。
  - **Tauri (`@blengine/tauri-bleng`)**：错误改为继承标准 `Error` 的 `BlengError`，二进制载荷统一为
    `Uint8Array`，`beginCompanionPresence()` 返回 `CompanionPresenceLane`，新增
    `run(capability, { timeoutMs, signal })`。
  - **React Native (`@blengine/react-native-bleng`)**：二进制载荷统一为 `Uint8Array`，`beginScan()`
    参数改为可选，`watchAdapter`/`watchEnd` 改为同步返回，`shareLane().close()` 自动解绑底层通道。
- **结构化版本同步工具**：新增 `tools/packaging/bump_version.py`（`just package::bump-version`）与
  `just package::version-check`，精确同步自有清单与锁文件而不误改第三方依赖版本。

### 修复

- 修复 RN 宿主 `package-lock.json` 第三方版本号并在 `tools/tests/packaging/test_versions.py` 中增加锁文件守卫。
- 修复干净工作区上的 CI 稳定性问题（空资产表 Clippy 警告、run 窗口 mtime 排序、macOS 专属配方测试守卫及
  Tauri `MockRuntime` macOS 测试）。

## [0.1.0] - 2026-12-07

### 新增

- **首个跨平台正式版本**，基于四层 Rust BLE 架构（`L0 bleng-core` + `bleng-backend-kit`、
  `L1 backends/{apple,android,in-memory}`、`L2 bleng`、`L3 bleng-ffi` + `bleng-wire` +
  `bleng-server`）：
  - **React Native（`@blengine/react-native-bleng`）**：基于 `ubrn` JSI 桥接统一接入 iOS 与 Android。
  - **Flutter（`flutter_bleng`）**：基于 `VIDLG/uniffi-dart` + `hook/build.dart` 直连 `dart:ffi`，覆盖
    Android、iOS 与 macOS。
  - **Tauri 2（`tauri-plugin-bleng` + `@blengine/tauri-bleng`）**：原生 Rust 直连 macOS、iOS 与 Android。
  - **Desktop CLI / Daemon 与 Dashboard**：提供 `bleng-desktop` 命令行/守护进程及共享 React 控制台。
- **CI / Release / Pages 自动化**：接入多平台 GitHub Actions CI、打标自动发布 GitHub Releases
  （npm tarball、Flutter pub 归档、Android Maven AAR、Apple XCFramework、`SHA256SUMS`）及中英双语
  GitHub Pages 主页。
- **全仓中英双语文档**：补齐 52 个目录的英文与简体中文 README、三端 API 文档、Mermaid 架构图及测试指南。
