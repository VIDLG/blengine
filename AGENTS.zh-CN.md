# AGENTS.md

[English](AGENTS.md) · [简体中文](AGENTS.zh-CN.md)

BLEngine 是一个 Rust 多层 BLE 引擎（`bleng-core`/`bleng-backend-kit` →
`backends/*` → `bleng` → `bleng-ffi`/`bleng-wire`/`bleng-server`/`integrations/*`），
外加宿主集成与 RF 工具链。这里是持久规则与导航，不是运行日志。

## 事实来源

1. 当前用户对话。
2. 本文件。
3. [`.plan/PLAN.md`](.plan/PLAN.md) —— 唯一批准的计划。
4. `docs/research/`、官方证据、本地源码、窄范围的官方线上资料。

文档与代码不一致时以代码为准，并更新拥有该内容的文档；不得创建第二份计划。
`docs/testing/reports/` 下的报告是候选事实，不是需求。修改某个领域前，先读
[README](README.zh-CN.md)、[架构](docs/architecture/README.zh-CN.md)、
[读路径](docs/architecture/read-path.zh-CN.md)、
[维护](docs/architecture/maintenance.zh-CN.md) 与[测试指南](docs/testing/README.zh-CN.md)。

## 持久规则

- **分层/所有权：** L0 `crates/bleng-core` + `crates/bleng-backend-kit` 只拥有
  契约/后端基础设施（不含运行时、worker 或权威 BLE 状态）；L1 `backends/*` 只使用
  L0 实现 `BleBackend`；L2 `crates/bleng` 是运行时；L3 是交付边界
  （[架构](docs/architecture/README.zh-CN.md)）。
  - **分层边界：** 由 `tools/tests/test_layering.py` 强制执行：`frontends/` 只依赖
    `crates/` + `integrations/`、testkit 仅作 dev 依赖、`examples/` 与
    `tests/consumers/` 相互独立、任何包层都不得依赖 `tests/`。
  - **平台：** Apple = 通过 `objc2` 的 CoreBluetooth；Android = `BlengSeam.java`
    背后的 Rust；in-memory 是测试替身，永远不是 RF 证据。
  - **跨端对齐：** `tools/abi/parity.py`（`just binding::api-parity`）。
- **契约：**
  - **形态：** 命令是 fire-and-forget；`begin_*` = 有界提交 + 异步等待 + 独立取消；
    流是有界、fail-closed 的拉取游标。
  - **不变量：** 保持命令结果、资源生命周期与观察交付三者区分；失败统一从
    [`failure.rs`](crates/bleng/src/failure.rs) 投影。不得为通过测试而弱化
    身份/租约/截止时间/权限/错误/watchdog/回滚/清理/封存失败契约。
  - **读路径：** native FIFO、CCCD、迟到值与 GATT 访问/会话规则见
    [读路径](docs/architecture/read-path.zh-CN.md)。
- **生成物/API：** 绝不手工维护生成的 TS/`ubrn`/`uniffi-dart`/Apple 锚点/共享 JS。
  `api-snapshots/` 的变更是受审动作，只针对有意的公共 API 变更，并记录到
  `docs/testing/reports/` 下；绝不运行 `snapshot-update` 来把红灯变绿或掩盖漂移。
  Apple 只通过 SwiftPM 交付（不用 CocoaPods；RN podspec 只是自动链接占位）。
- **日志/测试：** 库/后端/适配层只发出 `tracing` 记录，不安装 subscriber；
  `eprintln!` 只用于 CLI 输出/回执（`bleng: ` 前缀）。测试放置与 helper 规则见
  [维护](docs/architecture/maintenance.zh-CN.md)。
- **命名：** 产品名 `BLEngine`，引擎名 `Bleng`，`BackendGate`、`ObservationRouter`；
  宿主设置使用 `BLENG_`；夹具保持品牌中立；`tools/tests/test_naming.py` 在 lint 中运行。
- **夹具/RF：**
  - **提供方：** `nrfix` 是纯 Rust 单轨夹具提供方：只用受审 wheel，绝不链接或修改相邻源码检出，
    绝不在已租用 DK 上开第二条传输（[外设](tests/peripherals/README.zh-CN.md)）。
  - **证据与分档：** fake/模拟器的通过结果永远不是 RF 证据；`tools.rf` 必须带
    `--fixture-backend native`；`--tier full` 是验收档，`--tier quick` 只是开发循环。
  - **Profile：** 绝不硬编码 UUID/名称/句柄——从冻结的 session profile 派生；受审的
    profile 变更要更新静态选择器/覆盖声明，但不改写既有证据
    （[移动端场景](docs/testing/mobile-scene-lanes.zh-CN.md)）。
- **发布/版本：** `VERSION` 是唯一来源（MIT）；绝不手改各清单版本。交付方向与 ABI
  状态见 [PLAN](.plan/PLAN.md)；发布形态、包 ID、打包、registry 与发版 runbook
  （bump → check → verify → tag）见 [README](README.zh-CN.md#发布包下载) 和
  [packaging §6](docs/research/integrations/packaging.md#6-发版要求与流程)。双语文档保持配对。

## 改动、安全与验证

- **Git/工作区：** 先检查 `git status`；保留无关工作；除非被要求，否则不
  stash/reset/clean/commit/push/建分支。遵守 `lefthook.yml`（`just hooks-install`），
  绝不使用 `--no-verify`/`LEFTHOOK=0`；不提交 `*.local.toml`、`.work/`、原始设备标识、
  凭证或私有日志。
- **检索/所有权：** 用 `rg` 而不是 `grep`；先检查本地源码/测试/文档，并标注结论依据。
  在拥有该代码的仓库中修改；复用已有的 owner/recipe，而不是新增 helper 或重复的
  codec/registry/runner；保留设备上观察到的回归用例；场景策略高于通用 helper。
- **工具链：** 用 `pixi run just <recipe>`；普通运行不会安装工具、接受许可、请求密码或替换
  SDK/Xcode。钥匙串解锁、`sudo`、系统授权弹窗与分发签名只能由人完成；如被阻塞，保留证据
  并继续独立工作。
- **硬件/RF 安全：** 托管设备测试请求即授权在指定设备上完成整个请求工作流，无需反复确认
  （预检、签名、安装、启动、夹具、场景、证据核验、自有清理、新租约）。Android 的获授权
  root 用途仅限测试宿主权限与场景 IPC；绝不静默刷机、接管未知会话、杀外部 ADB 守护进程、
  切换被测设备蓝牙开关或关闭未知应用；破坏性操作需要明确范围 + 新鲜租约。
- **验证：** 先跑定向检查，再跑组合门禁（`pixi run just verify` 加受影响领域门禁）。工具链
  用 `test::tools`（可加 `-k`）或 `test::tools-fixture`；失败时检查 `.work/logs/` 或设置
  `BLENG_VERBOSE=true`。报告准确命令与实际结果；绝不从旧报告或合成测试推断通过。代码/工具
  改动后跑 `just fmt` + `just lint`，Markdown 改动后跑 `just docs-check-mermaid`；作者撰写的
  Markdown 使用 UTF-8、围栏代码块、无冲突、无行尾空白。

## 入口

- [计划](.plan/PLAN.md) · [架构](docs/architecture/README.zh-CN.md) ·
  [读路径](docs/architecture/read-path.zh-CN.md) ·
  [维护](docs/architecture/maintenance.zh-CN.md) ·
  [测试指南](docs/testing/README.zh-CN.md)
- [分层测试](docs/research/cross-cutting/testing-layer-responsibilities.md) ·
  [测试](tests/README.zh-CN.md) · [场景](tests/scenes/README.zh-CN.md) ·
  [工具测试](tools/tests/README.zh-CN.md) · [消费者](tests/consumers/README.zh-CN.md) ·
  [外设](tests/peripherals/README.zh-CN.md) ·
  [FFI/后端接缝](docs/research/cross-cutting/backend-ffi-seams.md)
- [ABI 就绪](docs/research/abi-freeze/abi-freeze-readiness.md) ·
  [ABI 操作手册](docs/research/abi-freeze/abi-freeze-closed-loop-runbook.md) ·
  [Apple](docs/testing/apple.zh-CN.md) · [桌面](docs/testing/desktop.zh-CN.md) ·
  [移动端场景](docs/testing/mobile-scene-lanes.zh-CN.md)
- [研究](docs/research/README.zh-CN.md) · [报告](docs/testing/reports/README.zh-CN.md) ·
  [打包](docs/research/integrations/packaging.md) ·
  [原生渠道](docs/research/integrations/native-package-channels.md) ·
  [包命名](docs/research/integrations/package-naming.md)
- [RN 架构](docs/research/react-native/react-native-host-tooling-architecture.md) ·
  [ubrn 桥](docs/research/react-native/ubrn-bridge.md) ·
  [iOS 场景批处理](docs/research/react-native/ios-scene-batching.md)
