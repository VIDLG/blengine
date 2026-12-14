# 2026-12-13 Apple 原生管理器恢复验证

基于 `6946b35015166047942d86e84322964f62fcd1f8` 的未提交工作树。针对[前一候选](2026-12-13-core-recovery-rf-validation.md)在旧连接始终缺少终态时必须更换 owner 的限制，本轮在 Apple 后端加入一次有条件的原生管理器换代。公共 API 和 ABI 快照未变。系统级恢复门禁仍待验证。

## 恢复条件与限制

依据 iPhoneOS 27.2 SDK 的 `CBCentralManager.h`，离开 `PoweredOn` 会结束扫描并断开已连接外设，状态低于 `PoweredOff` 还会使已有外设对象失效。实现不依赖每条连接一定收到终态。

- 从已授权可用状态进入 `PoweredOff` 或 `Resetting` 时先结算旧命令。恢复供电时若仍有隔离标识，串行队列再次核对授权、状态、迟到终态、活跃工作和 iOS 恢复的外设与扫描。单链路超时不会触发换代。
- 换代尝试使旧外设 ID 失效。若旧管理器仍被强引用，原委托重新接管并保留隔离。若旧管理器已释放，新管理器和专属委托在原 owner 内接管。旧委托无法通过状态锁内的身份检查。
- 切换时新操作返回 `BackendUnavailable`，重复停止扫描与查看取消结果仍可用。新管理器首次状态回调超时会报告一次 `Timeout`，超时本身不会解锁。应用需要重新获取外设并显式连接、发现和订阅。若同一管理器的隔离一直无法解除，仍需销毁旧 owner 后重新创建。

## 专项实验

`pixi run --frozen --no-install cargo test -p bleng-backend-apple --lib` 通过 50 项。另用 `pixi run --frozen --no-install just desktop::apple-fixture a notification` 启动 DK-A，串行运行以下两项默认忽略的测试，均通过。退出时执行 `peripheral::nrf52840-stop`。

```sh
pixi run --frozen --no-install cargo test -p bleng-backend-apple --lib recovery_rf_tests -- --ignored --test-threads=1
```

1. `replaces_manager_after_simulated_link_loss_and_reads_dk_a` 在 macOS 上真实扫描 DK-A，注入逻辑连接与适配器丢失，模拟缺失终态。验证同一后端收到新管理器的状态通知、委托发生变化、旧句柄被拒绝，之后重新扫描同一外设，以新 ID 连接、发现服务、读取 `fff30000` 得到 `BleHub`，断开并验证资源归零。
2. `still_retained_manager_keeps_quarantine_and_responds_to_disposal` 额外保留旧管理器，验证原管理器继续工作、隔离仍有效、独立外设可通过准入检查、关闭后资源归零且进程租约可以立即重新取得。

这两项使用真实 CoreBluetooth 管理器，触发条件由测试注入。未切换设备系统蓝牙、撤销 iOS 系统授权或触发系统后台进程恢复。尚不能据此承诺在真实 iOS 系统中断后会重新收到广告。

## iPhone 14 Plus 回归

三个宿主分别重新构建、签名、安装。通过 `python -m tools.rf sequence --tier full` 和 `python -m tools.rf probe --probe overlap` 分别执行。各目录位于 `.work/` 下，批次为 `sequence-20261213-apple-regen-b`，并发探针为 `overlap-20261213-apple-regen-b`。首次 RN 探针 `overlap-20261213-apple-regen-a` 因已有进程拒绝接管。随后按宿主身份运行 `react-native::formal-host-ios-release-app` 并使用新租约。

| 目录 | 已复核场景 | 会话 ID | 并发运行 ID | 两次 HELD 间隔 |
|---|---|---|---|---|
| `ios-native-sequence` | 18/18 | `425b45f4-d5ef-4f10-8f0e-df1da6f1f9c9` | `10e7fc21-4dc7-4f1e-b080-deaf6836c33a` | 714 ms |
| `flutter-ios-managed` | 18/18 | `68a1b045-a596-41b1-993e-b78540eefc3f` | `7b8458e7-f459-4e22-befc-ebd264bd7c0b` | 711 ms |
| `tauri-ios-managed` | 18/18 | `b6ae53da-539f-41a7-bc4b-4b9e46570a42` | `e351a214-afd4-463f-849b-1bd8680e4789` | 698 ms |

| 宿主 | App 树 SHA-256 |
|---|---|
| React Native | `b18b5d44206f99c9f85cf8dd81a50bcfed667e620ed3c6b135d8f5a224e941c9` |
| Flutter | `625eb7323a741f499563845c018b078d7d330a184bbf4d9027cb7e31b6ca99a9` |
| Tauri | `e99d5005de618ca0029bd56ba2b3bb5a7463dc434379e6c71516575eb17c77b4` |

`verify_ios_session` 和 `verify_scan_bundle` 复核全部 54 个场景，三个批次均已释放且无清理错误。额外三组并发探针复核文件清单、候选摘要、同一读请求的 `ARMED → HELD → HELD → RETIRED`、两块板关闭证明与宿主回执。此处验证正常路径和双外设隔离。iOS 常规场景没有注入原生管理器更换。

## 其他检查

使用 `pixi run --frozen --no-install just` 执行 `desktop::apple-build`、`desktop::apple-two-peers` 和 `tauri::apple-two-peers`，macOS 两个宿主共四个物理场景通过。Tauri 退出时四项资源均归零。最终 `peripheral::nrf52840-status` 显示 `stopped`。

同一配方入口的 `fmt`、`lint`、`test::core`、`test::offline-stress`、`verify`、`package::apple`、`package::all`、`package::release`、`package::verify`、`package::stale-strict`、`package::apple-smoke`、`package::release-smoke` 均通过。Apple 后端单独运行 `cargo clippy -p bleng-backend-apple --all-targets -- -D warnings` 通过。六个本地包、release 和 `apple-bleng` 指纹均新鲜。未发布。
