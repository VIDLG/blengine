# 2026-12-13 双外设、异常恢复与核心架构复审

本轮沿用[移动端候选](2026-12-13-core-lifecycle-mobile-rf.md)的未提交工作树，基线为 `6946b35015166047942d86e84322964f62fcd1f8`。生产代码未改，增强了 `tests/scenes/radio-two-links.json`。结论仅适用于下列候选与设备，ABI 未冻结。

## 审查发现

以下为独立工作副本中的故障注入结果。正常路径的真机测试没有触发这些反例。建议在合并修复前把反例转成断言正确行为的常规测试。

| 优先级 | 位置与复现 | 可观察后果与修复方向 |
|---|---|---|
| 高 | `crates/bleng/src/runtime/reservations/connection.rs` 的 `try_buffer_dispatch_pending_event`。在同一 session 的另一特征 read 派发待定时，依次注入 GATT 失效、原订阅的合法身份通知，再拒绝 read 派发 | `Value([9])` 先于 `Ended(GattInvalidated)` 交付。失效与其后的同会话数据应共用顺序屏障，保留失效前已缓存的值。固定顺序 5/5 复现。 |
| 高 | `crates/bleng/src/lanes/connection.rs` 的 `transition`。并发连接 A、B，先注入 `Connected(command_A, connection_B)`，再注入正确成功及 B 的断开 | A、B 的观察流均结束，A 的 reservation 仍允许发现服务。绑定前应同时匹配 connect command 和保留的 connection ID。固定顺序 5/5 复现，平台是否产生这类错配未知。 |
| 高 | `crates/bleng-ffi/src/central.rs` 的 `start` 在 `crates/bleng/src/runtime/backend_port.rs` 的 `with_admission` 之前移交清理责任 | 首次轮询后取消，关闭抢先完成时可能无人调用 `dispose()`。屏障在接管前时 5/5 次漏调，接管后对照组每次调用一次。无屏障 5 次中 4 次漏调。建议用单一拥有者覆盖异步交接的整个窗口。未据此推断系统句柄一定泄漏。 |
| 高 | `backends/apple/src/connection.rs` 的 `handle_adapter_state_change` 与 `backends/apple/src/model.rs` 的 `route_link_terminal`。空闲连接掉电后重新连接相同 identifier，再注入旧 `didDisconnect` | 旧回调命中新连接 22，在连接中和已连接两种情况下均可终止新链路。需要解决回调来源归属，并覆盖永远没有旧终态的恢复路径。该平台时序由注入模拟。 |
| 中 | `backends/android/java/dev/blengine/bleng/rust/BlengSeam.java` 的 `disconnectGatt`。主机 JVM 模拟 `SecurityException`，经实际 Rust JNI 路径调用 | Java 仅记录异常，Rust 仍进入断开等待，模拟 watchdog 到期时报告 `Timeout`。应把明确拒绝返回现有 Rust 错误路径。真实设备撤权后的进程死亡另见下文。 |

本机临时复现材料位于 `.work/staged/actor-lane-repro.Tg23jpPT/` 和 `.work/staged/ble-recheck.DcYPThIq/`。其中部分测试以观察到缺陷为成功条件，不能计入产品通过数。

## 双外设实机

两块独立 nRF52840 Multifunction Fault v2 DK，A 为 `jlink:<dk_a-serial>`，B 为 `jlink:<dk_b-serial>`。各自建立新租约、使用匹配的固件契约和 profile。没有刷写、复位或切换手机蓝牙。以下手机实验为补充探针，复用正式 session、候选绑定与 IPC，未计入常规 18 场景。

| 路径 | 实测 |
|---|---|
| macOS CoreBluetooth + daemon + Chrome | `pixi run just desktop::apple-build` 后运行 `pixi run just desktop::apple-two-peers`，双连接和顺序切换均通过。 |
| macOS CoreBluetooth + Tauri | `pixi run just tauri::apple-two-peers` 两项通过。30 步双连接场景中，A 为连接 2，B 为连接 3，断 A 后 B 仍成功读到 `BleHub`。两场四项资源计数均归零。 |
| iPhone 14 Plus + Tauri | 30 步场景通过，session `8d5864b2-d9f2-47d5-aca9-d4a6f1afa36f`。33 步重叠实验通过，session `04b2fb15-dde3-476f-99c9-5c045421e441`。 |
| Android PHB110 API 36 + Tauri | 30 步场景通过，session `5d60d90e-5ef4-493e-8346-d7260a3e4751`。33 步重叠实验通过，session `9ff9a794-ad59-4700-991f-d4459031c186`。 |

30 步场景先发现 B 的服务，切回 A 验证拓扑隔离，再读取 A、断开 A、首次读取 B、断开 B。两块板的只读值相同，因此该场景单独不足以证明操作重叠。33 步实验在 B 上挂起 `fff30000` 的读取，第 14 步确认 `HELD`，第 22 步获取 A 的读值，第 24 步在两条链路仍在线时核对 B 的同一 ticket 仍为 `HELD`，再放行至 `RETIRED`。两次 `HELD` 观测间隔约为 iOS 678 ms、Android 612 ms。两端所有步骤通过，四个逻辑资源计数均为 0，四份关闭回执都确认广告停止与本地资源释放。

手机候选 SHA-256 与前轮一致。iOS App 树为 `ac80b461bcd02ff7c5f4755273cf380e0446eb2166faffb5f4470c114800c295`，Android APK 为 `59c401d6cb1d1218b1a47f74f0062897a44f9a487d7374edc2163142faead5ac`。桌面 CLI 为 `7948fb82acc1c64429242ed63d242fbb8e8ac23f1843b94bc803ab8ad489c963`，桌面窗口为 `a1059aa32f25b12ee13a62979103e631b5c11f92ab0e72189b65ea33cd85b75e`。30 步计划为 `59465550a23f6e73858b6ee5f2e344ad4bb458eb1e20e655f12a23c87df77f84`。

## Android 系统权限丢失与恢复

在新租约内绑定工作台进程，核对系统 `am_proc_start`、PID、UID、启动 ticks 和安装摘要。DK-A 确认真实 ATT read 为 `HELD` 后，仅撤销本次测试包的 CONNECT。SCAN 保持授权。Android 确认原进程 1578 消失，并出现唯一匹配的 `ApplicationExitInfo` 记录 `8 PERMISSION CHANGE`。权限控制器恢复并回读基线，两项授权均为 true。夹具被动关闭成功，session `a3d68e59-04ba-4235-8b78-a0731b089125` 已释放。进程死亡本身不证明旧引擎执行了清理。

随后运行 `pixi run just tauri::android-managed-sequence --tier smoke`，采用相同 APK、独立安装启动和租约，同一系统启动周期及 UID，新的进程 4485。扫描、通知、读写、断连和写入拒绝共 5/5 通过，`verify_android_session` 与 `verify_scan_bundle` 已离线复核。session `1fa46ec5-cc79-4c52-8afe-76ba590a3275` 已释放。该实验验证重新授权后的新进程恢复，未证明原进程存活或自动重连。

## 失败记录与证据范围

- iPhone 两次安装前检查发现测试 App 已运行，拒绝接管。经 `formal-host-ios-release-app` 匹配该工作台安装目录并释放后，用新租约再次执行。首次 Android 重叠探针误在已挂起时要求夹具处于 idle，实验失败，双方关闭回执正常。修正探针在挂起期间使用同一请求凭据后重新执行。
- 手机专项探针和原始回执在 `.work/desktop-radio/review.UWkQXdQY/`。重叠实验为 `overlap-ios-ba9effd8-4ffe-43ea-9bb5-8fcd71be9eb5` 与 `overlap-android-6ea3edfd-ed62-43ea-92d1-8afcb474221b`。权限实验为 `permission-251f7edb-3922-4934-b365-da7a7bfaadec`。恢复后的独立场景证据在 `.work/tauri-android-managed/2026-12-13-post-permission-a/`。这些目录是本地证据，未提交。
- 本轮未覆盖系统蓝牙 OFF/ON、iOS 系统权限撤销、RN 和 Flutter 手机端双设备并发、长期稳定性。Apple 旧回调和 Android Java 拒绝为独立故障注入。本轮不改变 ABI 冻结状态或发布门禁。
