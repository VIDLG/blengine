# 2026-12-13 核心生命周期修复与双外设真机验证

基于 `6946b35015166047942d86e84322964f62fcd1f8` 的未提交工作树，版本 `0.2.1`。针对[上一轮复审](2026-12-13-multi-link-recovery-review.md)中的五个反例进行了修复并重建候选。下列证据仅覆盖本次构建和设备。ABI 未冻结，`host_gate_status` 保持 `pending`。

## 代码和回归边界

- `crates/bleng` 在派发待决时保留同一 GATT 会话的失效顺序。`Connected` 在进入缓冲区及重放时都要匹配连接和根命令。错配事件不再污染观察流，也不能在派发拒绝时导致另一个连接触发全局故障。正确关联的矛盾证据仍触发故障。
- `crates/bleng-ffi` 的启动交接在门控接手前保留清理责任。`crates/bleng-core` 检查组装失败后剩余资源，保留原错误和回滚失败。取消启动未能确认清理时，关闭回执仍记录失败。
- Apple 在适配器失效和委托异常恢复时隔离未收到原生终态的外设标识。若旧终态一直不来，需要创建新的后端实例才能安全复用该标识。旧回调时序由状态机测试注入。
- Android 私有 JNI `disconnectGatt` 从 `(J)V` 改为 `(J)I`，Java 和 Rust 需配套更新。主机 JVM 通过实际 JNI 验证权限拒绝、无效状态、客户端缺失、正常提交和清理。两个压缩 APK 都保留 28/28 个方法，两个 ABI 的 `libbleng_ffi.so` 均与本轮 AAR 逐字节相同。

## 真机候选

iPhone 14 Plus、Android PHB110 API 36，外设为 `jlink:<dk_a-serial>` 和 `jlink:<dk_b-serial>`。每组均执行对应 `*-managed-sequence --tier full`，再用 `verify_ios_session` 或 `verify_android_session` 以及逐项 `verify_scan_bundle` 离线复核。六个会话全部释放，108 个场景全部通过，清理错误为空。Android 各批次初始与最终权限相同。

| `.work/` 下的目录 | iOS App 树或 Android APK SHA-256 | `sequence-20261213-core-a/session/` 下的 ID |
|---|---|---|
| `ios-native-sequence` | `8cd8b3903a7633e09eeda631068137623f9628f1b9f3de61406fee8a784b9a13` | `12557a9f-943d-4758-8dd0-a3d635dc15d4` |
| `android-native-sequence` | `2bb7799a8a99a64bc7e4ed339e45d94b8128cc5c1bb1b0b1f38c76616cf613cb` | `21954ce1-3b9f-4e2a-b762-ca3c90c3bfd0` |
| `flutter-ios-managed` | `b31d9c7d3a41937f99fb0c89404358696f4ffed10f7e305db038fb3b05745659` | `b4d7879e-a6ec-40e7-94ff-3db1fee2666a` |
| `flutter-android-managed` | `e812cd7872b55868fd5ca334bc91130893f1369d07e665d2848b221b7a00a1a8` | `3e90bad8-ef64-4125-9b5e-98e47c7d4954` |
| `tauri-ios-managed` | `0f47f31e711b51fc6c365130781fbaeea36ef48b93c61f3ba4f9318948c5832d` | `8fba041b-624d-409b-aa2a-beb0b9b580cc` |
| `tauri-android-managed` | `e04d285cff90eba35f11057f42b65698b2a20c9b8af9ac574bd3f82a4e7d1fbc` | `cf43be2d-3da8-4086-a179-7491cff6ec6c` |

## 专项探针

运行方式见[移动端测试指南](../../mobile-scene-lanes.zh-CN.md)。以下为 `python -m tools.rf probe` 的独立证据，单独计数。逐份重新计算文件清单并比对候选摘要、会话释放记录和各 DK 的停止广播及资源关闭证明。双链路探针另复核计划、步骤回执和读值。

`pair` 断开 A 后读取 B。`overlap` 由 DK-B 挂起真实读请求，确认 `HELD` 后在 A 完成读取，复查 B 的同一票据仍为 `HELD`，再放行到 `RETIRED`。两板的只读值都为 `426c65487562`。RN 和 Flutter 通过同一 Central 持有两个不同的连接句柄，释放后还会在断开 A 后重新读 B。Tauri 重叠场景检查挂起请求的结果，断开 A 后首次发起 B 读取由其 `pair` 场景覆盖。

| 组合 | `pair` 运行 ID | `overlap` 运行 ID | 两次 `HELD` 观测间隔 |
|---|---|---|---:|
| RN iOS | `06e0a179-9468-4f2d-8436-40679d5b026c` | `703967df-ecba-493d-8923-301740d7e90f` | 684 ms |
| RN Android | `20248c6b-d03f-4092-b855-237dbc6432d6` | `ba562a84-bf38-401f-8df5-84ffcbeeb6ca` | 583 ms |
| Flutter iOS | `bc8f0dbe-8394-4fed-a105-1eadf9ddabf9` | `7574057c-1c72-4f7d-ada4-6b2ba79be1d5` | 1140 ms |
| Flutter Android | `a4f4362a-f5b8-4b7d-8757-f71790bd0088` | `bd9c2448-a610-4bc1-9db6-3d78eaece6ad` | 565 ms |
| Tauri iOS | `52c12597-9438-444e-abae-396810fa3c3d` | `ac3250a2-76e8-4eae-a9dd-04c66ccb5e95` | 1334 ms |
| Tauri Android | `76111790-7c8a-410a-a4ea-1ae0f36df3e9` | `6050f827-e09f-485a-ab58-5d1d508cc2b9` | 688 ms |

本地路径为上表各宿主目录下的 `pair-20261213-core-a` 和 `overlap-20261213-core-a`，iOS 除 Tauri `pair` 外均使用后缀 `-b`。间隔包含 IPC 和调度时间，不能用于吞吐量比较。macOS 另运行 `desktop::apple-build`、`desktop::apple-two-peers`、`tauri::apple-two-peers`，两个宿主均通过 `radio-two-links` 和 `radio-two-peers`。旧窗口回执保存在 `.work/desktop-radio/dual-20261213-before/`。

### Android 权限撤销

`tauri-android-managed/permission-20261213-core-a` 的运行 ID 为 `497e2020-d629-46a0-a152-9e05ebc6e31e`。DK-A 确认读请求挂起后仅撤销工作台 CONNECT。系统退出记录匹配进程 26110，原因 `8 PERMISSION CHANGE`。清理只验证旧进程已消失，未对替代进程执行停止操作。SCAN 和 CONNECT 均恢复到基线。同一设备启动周期、UID 10401、同一 APK 的新进程 27825 完成上表 Tauri Android 的 18 项。此结果覆盖重新授权后的冷启动恢复，未证明原进程资源归零或自动重连。

## 软件检查和失败记录

以下配方均经 `pixi run --frozen --no-install just` 执行。

- `test::core` 532 项通过，另有两项默认忽略。`test::offline-stress` 单独运行五项均通过。`test::facade-contract`、`binding::api-parity`、`fmt`、`lint`、`verify`、`tauri::gate` 和 `desktop::desktop-e2e` 均通过。桌面软件场景共 27 项。
- `test::tools` 1075 项通过，3039 个子测试通过。`test::nrf52840` 与 `test::tools-fixture` 均通过，后者的 1420 项包含工具测试。另在 Android 环境用 `python backends/android/tests/jni/run.py` 和 API 36 的 `android.jar` 运行 JNI 回归。
- `package::apple`、`package::maven`、`package::all`、`package::release`、`package::verify`、`package::stale-strict`、`package::apple-smoke`、`package::release-smoke` 均通过，六个包和 release 摘要均新鲜。未发布。
- 首次 `test::core` 暴露旧用例期待错配事件公开，现用后续合法事件验证过滤顺序。RN iOS 和 Android 并行构建时 Metro 清理缓存报 `ENOTEMPTY`，独立重建通过。首次 Tauri 门禁缺少 Quickstart 构建清单，运行 `tauri::quickstart-ui` 后通过。
- iOS Tauri 和 Flutter 首次探针拒绝接管已运行应用。RN 首次探针发现签名包名与工程默认值不同，已将真机构建与探针统一到同一配置推导函数。三个指定宿主均在独立租约下核实安装路径并释放，随后用新输出目录执行。未切换手机系统蓝牙、撤销 iOS 系统授权或刷写固件。未进行长期生产浸泡测试。最终 `peripheral::nrf52840-status` 返回 `stopped`。
