# 2026-12-13 iPhone 系统蓝牙、权限中断与后台恢复实测

本轮使用指定的 iPhone 14 Plus 和 nRF52840 DK-A，延续[原生管理器恢复实验](2026-12-13-apple-manager-recovery.md)。三个专项均在真机执行。执行方式见[Apple 测试指南](../../apple.zh-CN.md)。本轮没有改变公开接口或冻结 ABI，专项证据独立于发布门禁。

## 系统蓝牙中断

RN 宿主已连接 DK-A 并读到 `426c65487562`。XCTest 在系统设置中核实蓝牙开启，执行关闭，回读关闭后等待约 4 秒，恢复并回读开启。原进程 6715 的六份身份记录一致。原 `Central` 收到 `poweredOff → poweredOn`，扫描与连接授权均可用。旧连接以 `unrequested` 结束，重新扫描并显式连接同一外设，确认新连接与旧连接不同，重新发现 GATT 后再次读到 `BleHub`，关闭资源归零。

- 证据位于 `.work/ios-native-sequence/radio-20261213-system-a`，运行 `280bea07-031f-4c28-aeb8-8346438109bc`，会话 `b839f8a5-0945-4ae4-808a-de609de6cdff`。
- 此例证明同一 owner 恢复。外设键前后均为 `0`，没有证据表明这次运行必须更换原生管理器。缺失终态和旧管理器被持有的特定分支仍以 macOS 专项和状态机测试为证据。

## 撤销并恢复应用蓝牙授权

XCTest 在系统隐私设置中唯一定位 `BleHubBlengHost`，在 DK-A 已连接时确认该应用的授权 `开启 → 关闭 → 开启`。激活应用前和清理时两次检查均确认原进程 6747 已消失，原会话的 `absence.json` 已保存。`permission_process_death` 保持失败，不能声称原进程存活、得到资源归零回执或已取得操作系统的具体终止原因。

随后在新租约下用同一签名候选安装并冷启动，新进程 6751、不同的启动标识，完整 18 个场景通过。`verify_ios_session` 和 `verify_scan_bundle` 均已复核。结果证明重新授权后的冷启动恢复。

- 专项位于 `.work/ios-native-sequence/permission-20261213-system-a`，运行 `99c55b65-7d82-442d-a47b-92711b219c43`，会话 `acf0e417-4bdb-4cd8-9fa8-563c369945ed`。
- 后续场景位于 `.work/ios-native-sequence/sequence-20261213-postpermission-a`，会话 `3f027c44-5675-4d14-8321-8bb3ceb2189e`。
- RN 两项专项及冷启动候选的 App 树 SHA-256 均为 `81de6e39acb0ee94605758374c729bb8002f7c8e619dd24d9cb377be8837e45a`。

## 系统后台重启与恢复回调

按 [Apple TN3115](https://developer.apple.com/documentation/technotes/tn3115-bluetooth-state-restoration-app-relaunch-rules) 选择测试进程崩溃及待处理连接事件作为触发条件。Tauri 先发现 DK-A，再撤回广播，确认连接仍在等待，进入后台。控制端核实进程和待执行计划后向对应测试进程发送一次 `SIGABRT`。确认进程消失后才恢复 DK 广播。观测窗口中没有由控制端启动或激活应用。

最终候选的原进程为 6799。恢复广播约 1.75 秒后控制端验证新进程 6805 的启动记录，约 2.24 秒后验证 `willRestoreState` 回调记录。两个记录的运行编号、进程和新启动标识一致，回调报告实际保留一台外设。间隔包括轮询及文件传输时间。核对运行身份和 DK-A 的单一连接后由夹具断开，确认无连接、广播停止、夹具关闭和手机租约释放。随后独立冷启动同一候选，扫描、通知、读写、断开和写拒绝五个常规场景通过，全部离线复核。

- 最终候选 SHA-256 为 `050da0290b9be562bf65340dc2df040e1c13a49b0d5f1d1612e44b5a2fe9cb8f`。
- 专项位于 `.work/tauri-ios-managed/restore-20261213-system-i`，运行 `b2b258d2-2440-42ce-be3b-119bb5ac3c7d`，会话 `8b2c1351-2a99-4c82-a3bd-84146f62e8eb`。
- 后续场景位于 `.work/tauri-ios-managed/sequence-20261213-postrestore-i`，会话 `c9e7ce5e-9e73-4911-ac22-670a80f8bed6`。
- 恢复证据覆盖系统重启应用、真实委托回调和外设保留。后续烟测属于另一会话。未在后台恢复进程中验证 GATT 业务续传、旧订阅延续或自动重放。未诱发系统内存耗尽、用户强退或设备重启。

## 失败与修复

- 初期只读 XCTest 有两次等待输入超时，改为无终端输入并禁用额外诊断收集。后续只读导航测试识别了设置搜索页和“隐私与安全”控件差异。未输入密码或代答系统同意弹窗。额外两次独立蓝牙开关循环用于清理残留连接，均回读恢复开启，证据为 `cycle-radio-20261213-f` 和 `cycle-radio-20261213-h`。
- 在 `.work/tauri-ios-managed/restore-20261213-system-*` 下，`a` 收到恢复回调但夹具关闭失败，`b`、`c` 拒绝接管已有连接。`d`、`h` 等待应用回执超时。`e` 在增加已恢复链路的身份检查和主动断开后通过，进程 `6719 → 6725`。`a` 和 `e` 的候选 SHA-256 为 `38f15936b61a2f4cc12ab09a5efac323ac3218ba5bc162cd173dfac2d0f74224`。
- `sequence-20261213-postrestore-a` 在扫描时超时。核对容器发现旧实验计划被重放的回执。`f` 尝试提前删除计划，控制端因无法验证活动计划拒绝发送信号。两次中断的观察租约均按原运行编号、进程退出和文件摘要核对后归档。`g` 撤回广播时遇到已连接的外设，实验停止。最终修改为新进程认领恢复记录时只清除同运行编号、同场景的计划，保留原进程的全部身份检查。`i` 及紧接的五个场景通过。
- 三次实际发送崩溃信号的运行均观察到系统回调。其中 `a` 的清理失败保留。不同候选、不同准备条件的尝试不能合并计算生产恢复成功率。

## 复核

复核专项证据树摘要、签名候选树摘要、设置阶段、进程及启动身份、回调、外设关闭证明和手机租约。最终 `peripheral::nrf52840-status` 为 `stopped`，没有活动手机租约。本地证据未提交。使用 `pixi run --frozen --no-install just` 执行 `fmt`、`lint`、`test::tools`、`tauri::workbench-test`、`verify`，均通过。Apple 跟踪事件变更后一度出现本地包过期，重新运行 `package::apple`、`package::all`、`package::release`、`package::verify`、`package::apple-smoke`、`package::release-smoke`、`package::stale-strict` 后六个包和 release 均为最新，未发布。
