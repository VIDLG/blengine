# 2026-12-13 命名迁移后的生命周期和测试协议复审

本轮延续[命名收敛](2026-12-13-naming-convergence.md)后的工作树。未更新公开 API 快照，ABI 未冻结。以下结论限于本次测试输入及所列候选。

## 发现与修复

- Apple 在 `Resetting → Unknown → PoweredOn` 时可能丢掉原生管理器换代资格。保留已确认中断的恢复状态，排除明确拒绝授权、已排空终态和仍有活跃工作的情况。新管理器首次 `Unknown` 不再按旧管理器状态失效恢复的外设。
- FFI 在后端尚未交给 `BackendGate` 时若无法创建清理线程，原路径可能漏调 `dispose()`。现在保留只可领取一次的清理责任，创建失败时同步兜底。极端资源不足时，释放对象的线程可能等待原生清理。正常启动不创建额外清理线程。
- 三个测试宿主在运行有编号的场景前记录最近认领的编号，重启时跳过该遗留计划。发布回执后检查当前计划的运行编号，避免误删后续任务。认领记录只覆盖最近一次运行，控制端仍须使用新的运行编号并检查完整回执。回归用例模拟进程重启和已替换计划。
- iOS 恢复实验在绑定前失败时走已有的安装和启动凭据校验，身份冲突继续隔离。RN 设置探针统一主机和应用端期限，默认总预算 830 秒，设置交接 490 秒。以离线测试验证超时和清理路径。
- 设备清单、桌面和多板夹具共用配置解析，空覆盖项或重复的规范化序列号被拒绝，CDC 核验保留原始 USB 序列号。移除 Apple 单一打包布局的冗余参数 `--bleng`，原 `ffi::apple-bleng-package` 配方仍可用。
- 收紧命名检查和历史例外，修正桌面守护进程示例、Tauri 关闭回调与订阅结束后的清理示例，标注过期执行文档。

## 验证

通过 `pixi run --frozen --no-install just` 运行 `fmt`、`lint`、`test::core`、`test::tools-fixture`、`test::offline-stress`、`verify`、`tauri::workbench-test`、`tauri::gate`、`flutter::gate`、`react-native::ubrn-generated-check`、`flutter::generated-check`。核心 534 项通过。联合测试首次发现 Tauri 回归测试重复声明计划文件名，修正为读取共享规范后 1484 项通过。两端原生包、跨语言包和本地 release 已重新构建，`package::verify`、`package::stale-strict`、`package::apple-smoke`、`package::release-smoke` 通过，六个包和 release 均为最新。

`pixi run --frozen --no-install cargo test -p bleng-backend-apple --lib recovery_rf_tests -- --ignored --test-threads=1` 在 macOS 上通过两项。保持系统蓝牙开启，注入逻辑中断，使用真实管理器和 DK-A 验证换代后的重新扫描、连接、读取及旧管理器仍被持有时的回退。短暂 `Unknown` 及清理线程创建失败由确定性测试覆盖。

## 移动端实测

`python -m tools.rf sequence --tier smoke --timeout 240` 逐项执行扫描、通知、读写、断开及写拒绝。每一组合五项通过。`verify_ios_session`、`verify_android_session` 和 `verify_scan_bundle` 复核候选摘要、会话释放及场景清理，Android 基线与最终权限一致。下表从 `.work/` 下各宿主目录取证，RN 与 Flutter 的批次为 `sequence-20261213-reaudit-a`。Tauri 在改用共享认领文件名后重建并复跑，下表采用 `sequence-20261213-reaudit-b`，不重复计数。

| 目录 | 会话 | 签名 App 树或 APK SHA-256 |
|---|---|---|
| `ios-native-sequence` | `fabe0590-e872-42c2-8f2e-d98879214fcd` | `7d3870d8eb599a266e3c923a7f2b586b277e59efd75c90f9ccc904b5e4bd6938` |
| `android-native-sequence` | `db467b84-0d80-486e-a499-df9b0d765d5a` | `5e5f86c1906e27cbfd677348b470c182163a2032820dc454d20ea5d4d14da876` |
| `flutter-ios-managed` | `f56a0c26-5344-4d56-baff-b5b514e35ac5` | `106ff675368370062b5f638c2673f4286dc0807f638286f4d37f68b72eff4661` |
| `flutter-android-managed` | `20b7a3bd-02f6-406c-b424-ac6da183d9c2` | `bb593018eb9ce94942facf6d6f9616d19ea30e859f07e61f82781aa5b67f67ca` |
| `tauri-ios-managed` | `0da1700b-21d1-46c1-921a-f13c58439181` | `ab687ee80990cb017093f2f2fb87e0c18993a7ba39ea6b8851ecb79d34e3c5ce` |
| `tauri-android-managed` | `6dc30b6c-71a3-4c0d-9b15-0ab62b9c1c81` | `ee2b6ef13c8234e23c1d2ee3fb667735aa4f643a2b86cbcad9695e891d1ab7fb` |

本轮未运行完整 18 场景、系统蓝牙开关、应用撤权或受控崩溃。测试结束后夹具已停止，未发布。
