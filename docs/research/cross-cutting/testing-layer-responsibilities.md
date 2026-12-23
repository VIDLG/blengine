# BLEngine 分层测试：职责、执行选择与证据边界

[架构计划](../../../.plan/PLAN.md) 是唯一验收来源。本文说明一个问题应在哪一层测、每层能证明什么。命令入口见[测试指南](../../testing/README.zh-CN.md)，候选结果与失败证据见[测试报告](../../testing/reports/)。

### 1. 核心原则

- 在最接近事实所有者的地方构造失败、乱序、取消和并发场景。跨层用少量代表性测试验证业务结果一致，不在每一层复制所有排列组合。
- 低层通过不替代上层证据。模拟器、fake backend、构建、真实系统回调、物理无线链路和长时间负载分别回答不同问题。
- 观察者必须看到与引擎一致的事实。判断一次断连，既要检查 waiter 和 reservation，也要检查连接终态、通知游标和后续合法操作。不能只检查某个内部字段。
- 同一操作只允许一个终态。等待超时不消耗结果，取消回执不证明回滚，watchdog 到期不证明原生回调已经排空，进程退出也不证明资源归零。

### 2. 分层职责表

这里按证据分类，和 Rust 依赖层 L0–L3 分开。默认运行不安装工具、不启动设备、不切换无线状态。

| 验证对象 | 入口（`pixi run just`）与责任方 | 应检查的事实 |
|---|---|---|
| 核心与引擎 | `test::bleng-core`、`test::bleng`、`test::conformance`；`crates/bleng-core`、`crates/bleng`、`testkits/bleng-testkit` | ID、准入、事件归属、并发、绝对截止时间、等待与取消、资源清理 |
| 后端 | `test::all` 中适用的宿主测试；`backends/apple`、`backends/android` | callback 与原生对象的关联、串行 I/O、隔离失效 session、watchdog、回滚、注销；记录实际编译目标和特性 |
| FFI 与生成物 | `test::uniffi`、`binding::snapshot-check`、`binding::ts-check`、`binding::freeze-inventory-check` | 仅 `crates/bleng-ffi` 交付外部 FFI 镜像，含 `bleng_core` 和 `bleng_ffi` 两个组件；快照不等于冻结或独立 Swift/Kotlin SDK |
| 跨框架接口 | `binding::api-parity`、`test::facade-contract` | 前者检查成员与命令清单；后者验证真实 facade 的参数、错误、等待和取消。原生层仍由测试替身提供 |
| Tauri 与桌面 | `tauri::plugin-test`、`desktop::test`、`desktop::web-test` | 插件 owner 重开、游标身份、命令回执、daemon 的 lease 与请求关联、断开后的清理、界面状态 |
| 主机工具 | `test::tools`、`peripheral::nrf52840-test` | 模拟真实 SDK 调用边界，验证设备选择、租约、deadline、scene、receipt、失败封存与清理。不能证明安装或 RF 已发生 |
| 交付包 | `package::test`、`package::gate`，另行显式执行 `package::smoke` | 结构与来源、符号、头文件、依赖解析；只有安装 tarball 的独立消费者能验证打包后可用性。空 `dist/` 可通过结构门禁，不是交付证据 |
| 真实平台和 RF | [移动端场景](../../testing/mobile-scene-lanes.md)和各平台指南 | 仅按授权在指定设备、候选、真实 backend 和已租用外设上确认系统回调、远端交付、故障和恢复；App 成功不替代 host 验证 |
| 压力与资源 | 在有证据的对应链路上复用已有测试宿主 | 先定义持续时间、速率、重连节奏、基线、增长阈值、失败预算和停止条件；循环次数不能替代长期负载，逻辑计数不代表系统内存趋势 |

### 2.1 正式 RN consumer 的具体责任落点

- `react-native::formal-host-install` 显式准备锁定依赖。`formal-host-check` 做类型和接线检查，`formal-host-test` 的 Jest discovery 覆盖宿主 `src/` 和 `integrations/react-native-bleng/tests/`，不包含设备 E2E。
- RN 的 ubrn JSI 和 Flutter 的 Dart FFI 均消费 `bleng-ffi`。Tauri 直接装配 `bleng`，不通过 UniFFI，也不依赖 daemon。各自的构建、原生加载和设备运行必须单独取证。
- 三端共同读取 [facade-contract.json](../../../testkits/facade-contract.json)。新增可比行为时，同步添加正常值、拒绝值与副作用断言。例如：拒绝越界 MTU 时不应调用 native；等待超时后允许重试；ATT 细节不能丢失。暂停、异步迭代器退出等语言专属行为在相应端测试。
- Tauri 源码门禁只借用已安装的 Jest 工具链。它不代替 [packaged](../../../tests/consumers/packaged/README.md) 的无源码别名测试。正式移动端执行使用统一的进程内 harness、`frontends/scene-contract` 和 `tools/rf`，不是组件 Jest。

### 3. 当前设备怎么分工

真实 Mac 是控制机和独立 macOS 验证目标。macOS 通过不能推导 iOS 通过。Android 和 iPhone 的结果只覆盖实际记录的设备、系统和 ABI，不宣称覆盖未测 OEM。两块 nRF52840 DK 使用独立 Multifunction Fault v2 + BTP，按场景持有所需租约；被动抓包只辅助区分空口、平台 callback 和应用交付。模拟器不能替代真实 BLE。

设备身份来自本地配置、显式选择和 live discovery/receipt。身份不明确时停止，不自动选择其他设备、不认领未知会话、不关闭未知应用。当前对话未授权时，不运行物理设备或 RF。刷写、切换无线状态等破坏性操作需要独立明确授权和新鲜租约。

### 4. 改了什么，就从哪层开始测

先让最小用例区分错误和正确实现，再运行受影响层及 `pixi run just verify`。工具变更另跑 `pixi run just test::tools`；Markdown 另跑 `pixi run just docs-check-mermaid`。测试代码不能被生产代码引用，共用 fixture 放在 `testkits/` 或 `tools/tests/support/`，不从另一个 `test_*.py` 导入。

跨平台故障先用可控的回调、时钟或同步屏障复现。代表性交错包括：旧回调晚于新提交、超时后重试、关闭与重开交错、排队时取消、交付者消失后资源才创建。避免用固定睡眠替代状态确认。受影响的真实系统行为按计划另行取证。

### 5. 一次结果怎样才说得清楚

每份报告沿用所属 runner 的 schema，写清候选和产物身份、冻结状态、主机与设备、真实或模拟后端、操作命令与终态、run/session 和进程身份、原始日志、host verdict、cleanup 及未证明项。失败、未执行、不适用分别记录，不拼接不同候选或不同 session 的证据。

例如，iOS CCC disable REJECT 后的空口数据与系统回调缺口有[独立 Native HIL 报告](../../testing/reports/2026-10/2026-10-24-ios-native-hil-ccc-disable-reject.md)。不得合成回调、静默重订阅或把接受平台限制写成该门禁通过。

## Technical reference

The architecture [plan](../../../.plan/PLAN.md) defines release gates. The [execution guide](../../testing/README.md) lists commands; [consumer ownership](../../../tests/consumers/README.md) distinguishes source, artifact and physical-device tests. The same public input must yield the same observable contract, not necessarily identical platform calls. A successful deterministic test is not evidence of OS callback timing, radio delivery or a release-ready binary.

## Keychain policy

Authorized device tests may sign development builds of repository test hosts with existing credentials. System prompts, keychain unlock and distribution signing remain human-only. Ordinary checks must never accept, store or pass passwords. Device work stops when the authorized identity or signing prerequisites are missing.
