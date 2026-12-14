# 2026-12-13 跨端接纳、通知清理与原生交付复核

基于 `6946b35015166047942d86e84322964f62fcd1f8` 的未提交工作树。版本 `0.2.1`。已更新[计划](../../../../.plan/PLAN.md)和[维护说明](../../../architecture/maintenance.zh-CN.md)。本次未发布，ABI 仍未冻结，既有六份 API 快照未更新。

## 关键变化与验证边界

- `bleng-backend-kit` 复用读与订阅冲突检查。直接经 `BackendGate` 提交时检查活动路由、活跃操作和队列。重复启用、错误订阅 ID 和同特征冲突在接纳前拒绝。Apple 成功禁用通知后拦截迟到值，在该 GATT 会话剩余时间内拒绝读取该特征。应用如需读取，重新发现并使用新句柄。
- Android 的通知注册与清理使用每连接的状态和票据，按原生客户端、特征实例和代次核对。`disable_cleanup_fences_reenable`、`failed_enable_cleanup_fences_reenable` 在修复前复现了新注册抢在旧注销前推进。另检查同步失败、失效、重复清理及旧客户端的缓存刷新。下表的 RF 常规路径没有强制制造这些特定线程交错。
- Tauri 在扫描启动后失败时保留 `OperationFailure` 和兼容的显示文本。RN、Tauri 共用私有 [JS 源码](../../../../tools/abi/shared-js.ts)，统一异步迭代退出与数值输入保护，按包生成本地副本。Rust 等待期限和批量上限由 `bleng-core` 提供。`binding::api-parity` 核对跨端边界向量，`binding::shared-js-check` 检查两份包内文件。
- 三端按 [handoffs.json](../../../../tests/scenes/spec/handoffs.json) 区分只发送的标记和需要确认的动作。直连夹具专属动作及未知动作在 RN 和 Flutter 计划执行时被拒绝。

## 构建与交付

本地使用 `pixi run --frozen --no-install just` 运行 `fmt`、`lint`、`verify`、`test::core`、`test::conformance`、`test::tools-fixture`、`test::offline-stress`、`test::facade-contract`、`binding::api-parity`、`binding::shared-js-check`、`react-native::ubrn-generated-check`、`flutter::generated-check`、`flutter::gate`、`tauri::gate` 和 `desktop::desktop-e2e`，均通过。核心测试 534 项，工具夹具联合测试 1517 项，桌面 E2E 27 项。`backends/android/tests/jni/run.py` 使用 Android 36 SDK 的 `android.jar` 通过。RN 和 Flutter 的 R8 最小化 APK 均保留 28 个 JNI 方法，两种 ABI 的 `libbleng_ffi.so` 与 AAR 逐字节相同。

- 修正 `release.yml` 仍向 Apple 构建器传入 `--bleng` 的问题，使用与 CI 一致的 Just 配方。真实托管工作流和远程下载未执行。
- 旧 macOS 构建目录留下 `bleng_ffi.framework`，移至 `.work/staged/flutter-macos-pre-static-20261213` 后用干净目录重建。首次链接发现每个架构均有 71 个依赖对象要求 macOS 13。按部署版本隔离 Cargo 缓存后，宿主过程宏又触发本机 LINKEDIT 对齐问题。对 macOS 的宿主构建依赖保留调试信息，目标静态库保持 release 优化。逐架构 Mach-O 部署目标检查通过。
- `ffi::apple-bleng-package`、`ffi::android-candidate-build`、`package::apple`、`package::maven`、`package::smoke --offline`、`package::release`、`package::verify`、`package::stale-strict`、`package::apple-smoke`、`package::release-smoke` 均通过。旧版 pnpm 安装环境曾命中同版本旧文件。现在开发包和发布包均在隔离目录安装，检查入口文件内容后运行类型检查和 82 项测试。重建发布目录时曾误用临时目录名作为版本，现由调用方传递版本并有回归测试。
- `flutter::consumer-macos-build` 和 `flutter::macos-archive-smoke` 通过。隔离测试在仓库外使用本地 Flutter 开发包和打包后的 Apple 镜像离线构建。Debug arm64、Release arm64 与 x86_64 各验证 336 个动态查找符号，并排除第二份 BLEngine 镜像。未在 Intel 硬件或 macOS 12 系统上运行应用。
- 最终 `BlengFfiNative-0.2.1.xcframework.zip` SHA-256 为 `cf4e8961a62e9971beba6602bc0122402cf8303f9bb81b57031d762aa7ef6118`。包含 iOS 真机 arm64、模拟器 arm64 和 x86_64、macOS arm64 和 x86_64。直接解包核对 RN、Flutter iOS、Flutter macOS 三份 `Package.swift` 的 URL 和校验和。真机测试后修正了 Apple 源码注释和 README，重新构建了本地发布包并验证，实机证据以下表各自摘要为准。

## 实机结果

使用 `python -m tools.rf sequence --tier full` 与 `python -m tools.rf probe --probe overlap`，分别指定宿主、平台、设备、候选摘要和夹具身份。完整序列在 `.work/<目录>/sequence-20261213-alignment-a`，并发探针在 `.work/<目录>/overlap-20261213-alignment-a`。六个组合各 18 项通过。逐一调用 `verify_ios_session` 或 `verify_android_session` 和 `verify_scan_bundle` 复核 108 个场景，全部释放且无清理错误，Android 各批次权限最终值与初始值一致。

| 目录 | 完整序列会话 | 签名 App 树或 APK 的 SHA-256 |
|---|---|---|
| `ios-native-sequence` | `8d250902-9f60-42d4-a92c-e2701c3f958c` | `6a78e254b2189467e5901843b916240590c70a005b20dd13b09064cde2ffc88d` |
| `flutter-ios-managed` | `90d9a1ac-d488-45a9-9425-b3f090b749c0` | `41c447c343b17af859e1e98a79e9bcbd91d9a6bea79e31a6d0a55eee1c553a31` |
| `tauri-ios-managed` | `44a26b96-b977-434b-9c0c-6a2f99e48d2e` | `1d2d6a940b589b091fb1f1858b4ae6d0229fb068f9586dfffc918f508132c3a2` |
| `android-native-sequence` | `03db97ad-3af0-4122-83b4-e55cb4768740` | `d618ce914b65a6ec972c1ec247039150b32f815b1e2023836d79deac7ba8fcff` |
| `flutter-android-managed` | `acaa2ef0-4558-4a2c-b61d-719baa3a46bf` | `cd90e373a85b2a3e1065fa351859a8ff61052a6956c2383b62754bed00ec16bc` |
| `tauri-android-managed` | `ea04768f-696d-429a-bfe0-5173d7c897b8` | `97a91c3be902aa0eb335c9c87d2d5f8ff5684d5c1961a97cb8d6097902bf269b` |

并发探针另核对计划与回执、候选摘要、目录清单、两块板的关闭证明和同一票据的 `ARMED → HELD → HELD → RETIRED`。A 在 B 挂起期间读取成功。下列时间包含 IPC 及采样开销。

| 宿主 | 并发运行 ID | HELD 观测间隔 |
|---|---|---|
| RN iOS | `d083e22a-6aed-45e3-b396-fa9e19d5abdd` | 738 ms |
| Flutter iOS | `f70ae1a3-f01e-4385-9964-bda9caeb1270` | 736 ms |
| Tauri iOS | `46b6137e-8bd8-4413-9507-76fa3a8f368a` | 741 ms |
| RN Android | `8f0b4581-7d1e-4593-95c2-b464feedeed7` | 537 ms |
| Flutter Android | `b13cf3f3-1e8e-4e79-9963-03e1098b108f` | 537 ms |
| Tauri Android | `76cb39f2-ff86-4d2f-8691-0e7e5cd9b4e8` | 769 ms |

macOS `desktop::apple-two-peers` 的两个场景通过。另在受管 DK-A 上执行 `cargo test -p bleng-backend-apple --lib recovery_rf_tests -- --ignored --test-threads=1`，两项通过，管理器中断为注入条件。最终夹具已停止。本轮没有操作手机蓝牙开关、权限撤销专项、崩溃恢复专项或长期浸泡。
