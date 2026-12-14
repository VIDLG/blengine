# 2026-12-13 引擎术语、宿主与工具配置统一

在未提交工作树上核对了 Rust 层、跨语言投影、测试宿主和开发工具。当前职责见[架构说明](../../../architecture/README.zh-CN.md)，本机配置见[模板](../../../../blengine.local.example.toml)。本轮未更改版本号、签名应用标识或六份 API 快照，ABI 仍未冻结。

## 迁移影响

- 产品名使用 `BLEngine`，Rust 引擎类型使用 `Bleng`。`BackendGate` 表示同步后端接纳和生命周期边界，`BleBackend` 定义平台契约。L2 私有的 `ObservationRouter` 负责流注册、路由和撤销。明确区分运行时 owner、原生管理器、连接和 GATT 会话的身份。
- `blehub.local.toml` 改为 `blengine.local.toml`。此工作区已原样迁移并确认 Git 忽略。新工具链缓存默认根为 `~/.cache/blengine/toolchains`。使用 `BLENG_` 环境变量，Apple staging 路径覆盖项为 `BLENG_APPLE_STAGING_ROOT`。多设备夹具需要显式 profile，缺失时拒绝启动，避免选择历史镜像的 profile。
- RN 工程和应用使用 `BlengHost`，Android 服务使用 `BlengKeepAliveService`。三个 iOS 宿主使用 `--bleng-test-run-id` 和 `Documents/bleng-test-identity/`。已有的旧宿主需要重建。设备测试构建按当前 scheme、签名应用的 SDK 和 arm64 选择清单，已在旧清单仍存在时验证。
- Tauri 中英文扫描示例改为 `namePrefix` 并核对生成的 `ScanFilters`。取消连接场景检查 `bleng.cancelled`，避免依赖英文诊断文案。`Central.start` 注释变化影响 UniFFI 方法校验值，重新生成了 RN 和 Flutter 投影并重打本地原生包。消费者需配套使用同一构建的绑定和原生库。
- 历史记录、版权声明、旧产物清理和拒绝测试、固件 profile、广播名、镜像校验标识和 `BleHub` 读回字节保留原值。新命名检查随 `just lint` 运行。

## 真机回归

使用 `pixi run --frozen --no-install python -m tools.rf sequence`，分别指定 `--surface rn|flutter|tauri`、`--platform ios|android`、`--tier smoke --timeout 240` 及候选摘要和 DK-A 授权参数。每个组合通过扫描、通知、读写、断开和写拒绝五项。以 `verify_ios_session` 或 `verify_android_session` 和 `verify_scan_bundle` 复核会话与每份场景回执，六个会话均释放且无清理错误，Android 各次权限恢复至原值。下表各目录位于 `.work/`，批次目录均为 `sequence-20261213-naming-a`。

| 目录 | 会话 ID | App 树或 APK SHA-256 |
|---|---|---|
| `ios-native-sequence` | `93bea686-cbb4-4ea9-bfb9-09794acccafe` | `efb5950dc9edd0d37a1d05cae2b32abe6f1efaec0f7a566568b72f66b63f6d0e` |
| `flutter-ios-managed` | `e0b6e96e-2719-4988-8712-3a1b5087a2ed` | `b30e554efa8a3af569d2765e0ea0a5b1b26dfeb6cdcaaee7ed5e1d446f720a18` |
| `tauri-ios-managed` | `d789af0c-7dcc-42e8-86fb-495345853359` | `d14c304d4fb7b3b9735b698f3a5a868f4c62c5774985906ee6c3e18aebafb984` |
| `android-native-sequence` | `14752df9-84d8-469f-a105-f688205c6e3c` | `057e135bba542d5e00b7c2915172e71572022de3042b8697a898f447d026b022` |
| `flutter-android-managed` | `b00eee98-7cbd-4853-afe0-7bb00d525777` | `48e3880f4b4adb6785248f8edaa76cf2883450b7d4136d1ba8531964b63a813a` |
| `tauri-android-managed` | `8fbc51ac-c135-4a4e-9850-39f6e23eda86` | `ff74f3c3a443b7533972d9c000a449bd736573da4adea88eea66135d0562e018` |

Dart 重新生成后已通过 `flutter::generated-check`。本机 Rust 动态库、RN 和 Dart 三处 `Central.start` 的校验值均为 `19635`。Flutter 双端随后重新构建，在各自的 `sequence-20261213-naming-b` 下再跑相同的五项，十份回执均已复核。iOS 会话 `16ac136e-a64b-42ea-979c-de689a4be80d` 的签名树摘要为 `96dd33e4f54022a575f3face7b5eb8eef581d14fa71bb34317d4b39b1a64e8a9`，Android 会话 `908a0f57-e2bd-49a2-9cc3-a9ef8d31394d` 的 APK 摘要与上表相同。复跑不增加场景覆盖数。

本轮未执行全量 18 场景、系统开关或受控崩溃专项，未刷写固件。夹具最终报告 `stopped`。

## 软件检查

使用 `pixi run --frozen --no-install just` 运行 `fmt`、`lint`、`verify`、`test::core`、`test::tools-fixture`、`test::offline-stress`、`test::facade-contract`、`binding::api-parity`、`flutter::gate`、`tauri::gate`、`desktop::desktop-e2e` 和 `tauri::scene cancel-connect`。核心测试 532 项通过，工具与夹具联合测试 1464 项通过，桌面端到端测试 27 项通过。Tauri 窗口的取消场景 12 步通过，四项资源计数归零。

初次 Tauri 检查发现旧前端清单，已通过 `desktop::web` 和 `tauri::quickstart-ui` 重建。初次 Dart 生成检查发现过期投影，通过 `flutter::generate` 更新后复核通过。`react-native::ubrn-generate` 和 `react-native::ubrn-generated-check` 通过。`package::apple`、`package::maven`、`package::all`、`package::release`、`package::verify`、`package::apple-smoke`、`package::release-smoke` 和 `package::stale-strict` 通过，本地六个包与 release 均为最新，未发布。
