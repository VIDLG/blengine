# `tauri-plugin-bleng` — Tauri 2 跨平台 BLE 插件

[English](README.md) · [简体中文](README.zh-CN.md)

面向 Tauri 2（支持 **macOS**、**iOS** 与 **Android**）的类型化蓝牙插件，由两部分组成：
- Rust 插件主体（`tauri-plugin-bleng`）：在宿主进程内直接通过 `bleng::provider` 装配并持有单一 `bleng::Bleng` 引擎实例；
- 前端 TypeScript 包（`guest-js/`，即 `@blengine/tauri`）：向 WebView 暴露与 React Native / Flutter 机械对齐的命令、有界拉取游标与结构化错误。

完整 JavaScript/TypeScript 调用接口详见 [`API.zh.md`](API.zh.md)（[English](API.md)），并由 `tools/tests/tauri/test_api_docs.py` 与 `commands.txt` 自动锁定校验。

```ts
import { createBlengCentral, isBlengTimeout, run } from "@blengine/tauri";

const central = createBlengCentral();
await central.initialize();
const scan = central.beginScan();
await scan.waitUntilStarted(5_000);
let ended = false;
try {
  const event = await scan.nextEvent(5_000);
  if (event.kind === "advertisement") console.log(event.advertisement.peripheral.key);
  else ended = true;
} catch (error) {
  if (!isBlengTimeout(error)) throw error;
  console.log("五秒内未收到广播");
} finally {
  if (!ended) {
    await run(scan.beginStop(), { timeoutMs: 5_000 }).catch(() => undefined);
    scan.detach();
  }
}
```

如需底层 Tauri 命令封装（`initialize`、`checkPermissions`、`requestPermissions` 及原始字符串句柄命令），请从 `@blengine/tauri/commands` 导入。

等待启动或停止回执超时后，操作仍然有效。请保留句柄并再次等待，详见[快速开始](API.zh.md#快速开始)。

仓库内有两个职责严格分离的应用消费本插件：
- [`examples/tauri-quickstart`](../../examples/tauri-quickstart/README.zh-CN.md)：最小使用示例（单窗口 + 精简独立前端 `ui/`）；
- [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.zh-CN.md)：自动化测试工作台（支持 macOS、iOS 与 Android，嵌入 [`frontends/dashboard`](../../frontends/dashboard/README.zh-CN.md) 并执行声明式场景计划）。

[iPhone 恢复报告](../../docs/testing/reports/2026-12/2026-12-14-apple-multi-link-recovery.md)和 [Android 恢复与双设备报告](../../docs/testing/reports/2026-12/2026-12-14-android-tauri-shell-recovery-overlap.md)记录了对应候选与实测范围。长时间稳定性和更多系统版本需要独立取证。

## 安装前端包与宿主插件

已发布的 `v0.3.0` 附件保持原样。从下一次发布起，按以下步骤配套使用同一版本的两部分。

1. 在前端安装 `bleng-tauri-<v>.tgz`（包名 `@blengine/tauri`）及其对等依赖 `@tauri-apps/api`。归档仅含预编译 ESM 前端包（`dist/`）与完整类型声明，无 `@blengine/bleng-core` 传递依赖。
2. 在宿主的 Cargo 依赖中从同版本 Git 标签或对应源码树的 `integrations/tauri-plugin-bleng` 路径引入 `tauri-plugin-bleng`。macOS 和 iOS 启用 `apple-backend`，Android 目标自动链接后端。按下文的宿主装配示例，将 `BackendChoice` 传给 `tauri_plugin_bleng::init` 注册插件。Tauri 不使用移动端 UniFFI 二进制。
3. 在调用插件的 WebView 对应的 Tauri capability 中授予所需的 `bleng` ACL 权限。`bleng:default` 覆盖常规命令。若需从前端关闭引擎，还须显式授予 `bleng:allow-shutdown` 或 `bleng:admin`。

开发时，`pixi run just package::tauri-guest` 将 `guest-js/` 打包为 `dist/@blengine/tauri/<version>/blengine-tauri-<version>.tgz`。Dashboard 通过别名引用仓库源码。[发布导出](../../docs/research/integrations/packaging.md)时去掉 pnpm 文件名前缀，包名不变。

ABI 尚未冻结，向注册中心发布须单独评审。Rust 插件保持 `publish = false`，依赖仓库内的 Rust crate 与 Android Java 接缝（`backends/android/java`）。通过路径引用时请保留同版本完整源码树。

## 为什么不走守护进程帧隧道（Frame Tunnel）

Tauri WebView 与宿主 Rust 代码本来就在同一个进程内，`invoke` 直接调用 Rust 函数。如果把跨进程守护进程的 `send(request)` + 全局 `bleng://frame` 事件隧道搬进插件，前端就不得不重新实现帧解复用与 `begin/wait/cancel` 状态机。因此，`tauri-plugin-bleng` **完全不依赖** `bleng-wire` 或 `bleng-server`，直接将 [命令清单](commands.txt) 中的类型化命令映射到 `crates/bleng`：

```mermaid
flowchart LR
    Web["@blengine/tauri"] -->|"ACL 鉴权命令"| Cmd["tauri-plugin-bleng"]
    Cmd -->|"同进程 Rust 直调"| Eng["L2: crates/bleng"]
    Cmd -.->|"Android 启动初始化"| Kt["BlengPlugin + Seam"]
    Eng --> Core["L0: bleng-core"]
    Eng --> Back["L1: 各平台 BLE 后端"]
```

## 命令与返回结果速查表

| 命令族 | 核心命令（`commands.txt`） | 返回值 / 语义 |
|---|---|---|
| 会话与权限 | `initialize`、`status`、`shutdown`、`check_permissions`、`request_permissions` | `StartView` 快照；`shutdown`（JS `close()`）返回资源归零表（需显式授予 `bleng:admin` 或 `bleng:allow-shutdown`）；运行时权限返回 `authorized` / `denied` / `notDetermined` |
| 广播扫描 | `begin_scan` → `wait_scan_started`、`scan_next` / `scan_next_batch`、`begin_scan_stop`、`detach_scan` | 有界拉取广播与流终结，`detach_scan` 仅脱离本地观察而不停无线电 |
| 连接与断链 | `begin_connect` / `begin_auto_connect` → `wait_connect`、`connection_end`、`begin_disconnect` | `{ connection }` 句柄；`connection_end` 返回保留型断链原因（`requested` / `unrequested` / `ownerClosed`） |
| GATT 拓扑与读写 | `begin_discover_gatt`、`begin_read_*`、`begin_write_*`（特征与描述符） | 每次发现生成新 `session`；JS 边界统一使用 `Uint8Array`（内部自动与 IPC Base64 互转） |
| GATT 会话失效 | `gatt_invalidated` | `awaitGattInvalidated(connection, session, timeoutMs?)` 在该数据库失效时完成，无需订阅通知 |
| 链路参数与配对 | `begin_read_rssi`、`begin_query_mtu`、`begin_request_mtu`、`begin_query_phy`、`begin_request_phy`、`begin_set_connection_priority`、`begin_gatt_cache_refresh`、`begin_bond` / `begin_remove_bond`（+ `bond_next`） | 返回平台真实观测值或类型化 `not_supported` 拒绝，绝不伪造回显 |
| 清点、认领与伴随设备 | `begin_device_query`、`adopt_peripheral`、`begin_adopt_platform`、`begin_companion_presence`、`companion_presence_next`、`detach_companion_presence` | 查询 `connected`/`bonded`/`companion` 清单、无扫描认领句柄与 `CompanionPresenceLane` 边沿在场拉取 |
| 通知订阅与通用控制 | `begin_subscription` → `wait_subscription_enabled`、`subscription_next` / `subscription_next_batch`、`begin_disable_subscription`、`wait_operation`、`cancel_operation` | 返回平台实际生效订阅模式 `actual_mode`、有界通知字节流及任意挂起操作的等待/取消回执 |

## 宿主装配与 `BackendChoice` 选项

宿主选择已链接的 `BackendChoice`，并在调用 `run` 前配置 `tracing`。
退出回调返回 `()`，因此要在回调内处理 `Result`。

```rust
pub fn run(choice: tauri_plugin_bleng::BackendChoice) {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_bleng::init(choice))
        .build(tauri::generate_context!())
        .expect("failed to build the Tauri app");
    app.run(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            match tauri::async_runtime::block_on(tauri_plugin_bleng::shutdown(app)) {
                Ok(snapshot) => tracing::info!(?snapshot, "BLE resources at exit"),
                Err(error) => tracing::error!(code = %error.code, %error, "BLE shutdown failed"),
            }
        }
    });
}
```

| `BackendChoice` 名称 | 装配的底层后端 | 所需 Cargo Feature / 目标条件 |
|---|---|---|
| `android` | 纯 Rust Android 后端 `backends/android` | Android 目标自动链接，并在 `setup` 中先行注册 Kotlin `BlengPlugin` |
| `apple`（兼容别名 `macos`） | 纯 Rust CoreBluetooth 后端 `backends/apple` | Apple 目标下开启 `apple-backend` feature（未开启时显式返回 `NotLinked`，绝不静默降级） |
| `fake`（兼容别名 `in-memory` / `in_memory`） | 内存模拟电台 `backends/in-memory`（非射频证据） | 需显式开启默认关闭的 `dev-fake-backend` feature |

## 内聚 Android 平台子模块（`android/`）

通过 `build.rs` 的 `.android_path("android")` 自动挂载为宿主 Gradle 子工程（**minSdk 31**），接入方零手写 Kotlin 配置：

| 文件 | 作用 |
|---|---|
| `build.gradle.kts` | 直接引入 `backends/android/java` 作为源码目录，确保全仓只有一份 `BlengSeam.java` 定义 |
| `BlengPlugin.kt` | 构造函数中执行 `BlengSeam.initialize(applicationContext)`，并通过 `@Permission` 注解由 Tauri 框架自动派生权限查询与弹窗请求，零自定义 JNI 业务桥 |
| `consumer-rules.pro` | `-keep class dev.blengine.bleng.rust.BlengSeam { *; }`，防止 R8 Release 混淆裁剪 Rust 运行时反射调用的 33 个静态入口（由 `test_plugin_minify.py` 守护） |
| `AndroidManifest.xml` | 声明 Android 12+ 标准 `BLUETOOTH_SCAN`（`neverForLocation`）与 `BLUETOOTH_CONNECT` 权限 |

## 构建与离线门禁

```sh
pixi run just tauri::plugin-test   # 基于 tauri::test::MockRuntime 检查命令、超时、取消与拒绝分支
pixi run just tauri::plugin-lint   # 格式与 Clippy -D warnings 检查（同时校验关闭 fake 后的纯生产编译）
pixi run just tauri::gate          # 插件 + 工作台 + 快速开始 + 场景计划全套离线门禁
```
