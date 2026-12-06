# BLEngine 测试执行指南

本目录把 [`.plan/PLAN.md`](../../.plan/PLAN.md) 中的验证要求组织为当前维护的执行入口，覆盖 4 层 Rust 架构、桌面/Tauri、Apple、Android 与移动场景 lane。

- 架构、公共契约与阶段退出条件唯一权威源为 [`.plan/PLAN.md`](../../.plan/PLAN.md)，工作护栏见 [`AGENTS.md`](../../AGENTS.md)。
- 历史 Windows backend、Linux/BlueZ、Android Kotlin backend、Apple Swift backend、QEMU/BLESS 与 `react-native-internal` 等已退役或延后 lane 不再属于默认执行图。
- 各测试层次的职责划分与证据边界先读 [分层测试：职责、执行选择与证据边界](../research/cross-cutting/testing-layer-responsibilities.md)。
- 单次候选运行事实、失败边界与收据统一归档在 [`reports/`](reports/README.md)（按 `YYYY-MM/` 分月存放）；构建/模拟器/fake-backend 通过绝不等于真实 RF 通过。

## Just 命令命名空间

运行 `pixi run just --list --list-submodules` 查看完整列表，核心入口如下：

- 根级聚合：`pixi run just fmt`、`check`、`lint`、`verify`、`docs-check-mermaid`、`work-report` / `work-clean`。
- `pixi run just test <command>`：Rust workspace 测试（`all`、`core`、`bleng-core`、`bleng`、`uniffi`、`conformance`）、Python 工具测试（`tools`）、nRF52840 host 测试（`nrf52840`）。
- `pixi run just android <command>`：Android SDK/NDK/ADB 体检（`doctor`、`report`）、设备选择（`device`）、模拟器与陈旧 lease 清理（`release-stale-lease`）。
- `pixi run just binding <command>`：从 `crates/bleng-ffi` 生成 Kotlin/Swift 绑定、核对 6 份已审 API 快照（`snapshot-check`）、人可读冻结清单（`freeze-inventory-check`）、RN↔Tauri API 对齐检查（`api-parity`）与冻结闭环（`closed-loop`、`closed-loop-offline` 等）。
- `pixi run just ffi <command>`：两组件（`bleng_core` + `bleng_ffi`）预编译产物构建与 ELF/符号审计（`apple-bleng-package`、`android-bleng-build`、`android-bleng-audit`、`android-candidate-build`）。
- `pixi run just apple <command>`：本机 Mac mini（`apple-ci` 环境）上的 iOS 签名预检（`ios-device-doctor`）、Swift 工具链检查（`swift-doctor`）与工具/钥匙串/自动化模式辅助（`install-tools`、`unlock-login-keychain`、`enable-automation-mode`）。
- `pixi run just desktop <command>`：桌面 CLI/daemon（`examples/desktop/cli`）、共享 `frontends/dashboard` 与 Playwright 浏览器 E2E（`desktop-e2e`）。
- `pixi run just tauri <command>`：Tauri 插件与 workbench/quickstart 门禁（`gate`、`scenes`、`apple-*`、`android-*`、`ios-*`）。
- `pixi run just react-native <command>`：RN `ubrn` 绑定检查（`ubrn-generated-check`）、宿主构建/测试、托管场景序列（`formal-host-android-managed-sequence`、`formal-host-ios-managed-sequence`）与 TypeDoc 站点检查。
- `pixi run just peripheral <command>`：独立 **nRF52840 Multifunction Fault v2 + BTP** 外设协议/profile 校验与显式控制（普通测试不隐式刷机或重置）。
- `pixi run just package <command>`：本地包交付构建与校验（`all`、`maven`、`apple`、`verify`、`stale`、`smoke`、`gate`）。

## 目录归属

- `crates/`（6 个 crate）：L0 `bleng-core`、`bleng-backend-kit`；L2 `bleng`；L3 `bleng-ffi`、`bleng-wire`、`bleng-server`。
- `backends/`（3 个 crate）：L1 `backends/apple`（`bleng-backend-apple`，Rust + `objc2` CoreBluetooth）、`backends/android`（`bleng-backend-android`，Rust + 极薄 `BlengSeam.java`）、`backends/in-memory`。
- `integrations/`：`react-native-bleng`（双端统一 `ubrn` JSI 桥）与 `tauri-plugin-bleng` + `@blengine/tauri-bleng`。
- `frontends/dashboard/`：桌面 CLI daemon 与 Tauri workbench 共享的 React + TypeScript + Astryx 前端。
- `testkits/bleng-testkit/`：仅 `[dev-dependencies]` 可达的 `FakeBackend`、共享 conformance 场景与 contract oracle。
- `tests/`：`conformance/`（共享配置）、`scenes/`（桌面/Tauri/移动共享声明式场景计划）、`consumers/`（仅消费包的隔离宿主）、`peripherals/nrf52840/`（nRF52840 v2 外设固件与 host 控制）。
- `tools/`：编排脚本、打包工具、场景驱动与 `tools/tests/`（不充当第二套生产后端）。
- `.work/`：唯一的忽略构建/暂存/证据根目录（清理策略见 [本地构建产物保留策略](workspace-artifacts.md)）。

## 日常、功能与候选验证分档

| 时机 | 执行入口 / 范围 | 不默认追加 |
|---|---|---|
| 日常核心 Rust / 契约改动 | `pixi run just test core`、`pixi run just test conformance`、`pixi run just binding snapshot-check` | 无关平台 RF、强制清空构建 |
| 日常后端改动 | `cargo test -p bleng-backend-apple` / `cargo test -p bleng-backend-android`、`pixi run just ffi android-bleng-build`、`pixi run just desktop check-apple` | 全部真机序列 |
| 桌面 / Tauri 改动 | `pixi run just desktop web-gate`、`pixi run just tauri gate`、`pixi run just desktop desktop-e2e`、`pixi run just binding api-parity` | 真实无线电场景 |
| RN 接线 / 工具改动 | `pixi run just react-native ubrn-generated-check`、`formal-host-check`、`formal-host-test`、`pixi run just test tools` | 未授权真机安装/RF |
| 综合离线门禁 | `pixi run just verify`、`pixi run just fmt`、`pixi run just lint`、`pixi run just docs-check-mermaid` | 物理设备/RF/签名 |
| 平台真机 / RF 验证 | 按下方平台指南显式运行（须在当前会话获用户明确授权，且独占设备与 DK lease） | 隐式刷机、切换 DUT 蓝牙、接管未知 App |
| 最终 ABI 冻结闭环 | 同一候选上的 `just binding::closed-loop` 全部离线 + 双端产物 + 真机序列（见 [闭环 Runbook](../research/abi-freeze/abi-freeze-closed-loop-runbook.md)） | 用旧报告或 synthetic 结果充当当前候选通过 |

## 共享测试层次

测试从平台无关逐层推进到真实无线环境，高层通过不能替代底层确定性覆盖：

1. **Contract 与 `bleng-testkit` 共享 conformance**（`just test conformance`）：通过 `FakeBackend` 和真实 `BackendGate` 验证命令/事件线性化、caller-owned ID 回显、扫描谓词过滤、GATT 全量发现、读写/订阅冲突、取消因果与资源归零。
2. **平台后端确定性测试**：在 `backends/apple`、`backends/android`、`backends/in-memory` 内用单元测试与窄映射测试验证原生回调、错误映射、串行 GATT I/O 与 watchdog。
3. **FFI 预编译二进制与包边界验证**：验证两组件（`bleng_core` + `bleng_ffi`）iOS XCFramework 与 `dev.blengine:bleng` AAR 的单镜像符号审计、打包自包含与下游消费者编译（`just ffi` / `just package::gate`）。
4. **桌面 / Tauri / RN 离线场景与 UI 门禁**：以 `in-memory` fake backend 驱动声明式场景计划（`tests/scenes/`）和 `ubrn` 桥接契约。
5. **物理设备与真实 RF 托管场景**：使用独立 **nRF52840 Multifunction Fault v2 + BTP** 外设与受租约保护的真机（Mac / iPhone / Android），每条场景产出完整证据包并记入 `docs/testing/reports/YYYY-MM/`。

## 平台与专题执行指南

- [Apple 后端与设备验证](apple.md)：`backends/apple`（Rust + `objc2`）、iOS XCFramework 打包、签名预检与 iPhone 托管场景批处理序列。
- [Android lane](android.md)：`backends/android`（Rust + `BlengSeam.java`）、`dev.blengine:bleng` AAR 构建/审计与真机托管场景。
- [Desktop 与 Tauri 执行指南](desktop.md)：`examples/desktop/cli`、共享 dashboard、Playwright E2E、Tauri plugin/workbench/quickstart 门禁及本机无线电步骤。
- [移动场景 lane](mobile-scene-lanes.md)：Tauri workbench 与 RN formal managed 两条移动 lane 的执行顺序、判读规则与证据边界。
- [本地构建产物保留策略](workspace-artifacts.md)：`.work/` 清理命令（`work-report` / `work-clean` / `work-clean-all`）与保留策略。
- [测试报告索引](reports/README.md)：按月归档的候选实测记录。
