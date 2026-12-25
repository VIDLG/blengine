# 修改与排障 · 如何确定责任边界

[English](maintenance.md) · [维护者手册](README.zh-CN.md) · [跟踪一次读取](read-path.zh-CN.md)

## 从一个故障报告开始

“页面关了，设备还在扫描。”先确认应用调用的是停止扫描、结束迭代还是关闭整个 owner。这三个动作各有结果。`detach()` 只结束本地观察。要结束原生扫描，提交停止操作并检查回执。要释放整个后端，等待关闭完成并核对资源计数。一个空列表无法回答无线电是否还在工作。

重现时先记下系统和宿主、候选版本或摘要、外设槽位、操作种类、能取得的关联 ID、事件顺序和结构化错误。区分页面、进程、owner 和连接是否更换。只记录必要的本地关联信息，避免写入设备地址、原始业务数据和凭据。

| 症状 | 先检查 | 能区分原因的实验 |
|---|---|---|
| `begin_*` 返回了句柄，外设没有动作 | [提交](../../crates/bleng/src/runtime/owner.rs)、[actor 准入](../../crates/bleng/src/runtime/actor.rs)、[gate](../../crates/bleng-core/src/gate.rs) | 观察命令有没有到达 `BleBackend::dispatch`。分别注入队列满、旧会话、后端同步拒绝和已接纳后失败 |
| 读超时，随后返回旧值 | [读取走读](read-path.zh-CN.md)、[I/O 记录](../../crates/bleng/src/runtime/reservations/io.rs) | 让两次读使用相同特征和不同字节，交换回调和终态到达顺序。确认旧命令的消息无法完成新命令 |
| 服务变更后 RSSI 或读取卡住 | [Apple `discovery_blocks_io`](../../backends/apple/src/model.rs)、[Android 入队](../../backends/android/src/backend.rs) | 先使正在发现的会话失效。旧原生回调尚未排空时，新 I/O 必须被挡住。分别测试回调到达和看门狗到期 |
| A 设备的通知积压影响 B | [`BackendPort`](../../crates/bleng/src/runtime/backend_port.rs)、[通知回归](../../crates/bleng/src/lanes/notification_tests.rs) | 暂停 A 的读取，保持 B 消费。检查 `overflow_on_a_slow_link_does_not_drop_or_reorder_peer_batches` |
| Tauri 限时扫描未停止 | [`begin_scan`](../../integrations/tauri-plugin-bleng/src/commands/scan.rs)、[`ScanTimer`](../../integrations/tauri-plugin-bleng/src/host/scan.rs) | 提供 `millis`，暂不领取启动回执。倒计时应从引擎确认启动后开始。核对旧会话的停止不会命中新会话 |
| JS 退出迭代后仍然轮询 | [RN](../../integrations/react-native-bleng/src/facade/events.ts)、[Tauri](../../integrations/tauri-plugin-bleng/guest-js/index.ts) 的 `pullLaneEvents` | 在空闲 `next()` 等待期间请求 `return()`。当前轮询返回后应结束，不再重试。调用 `detach` 不会自动停止扫描或禁用订阅。`delivery.pull_busy` 的失败方不拥有别人的拉取 |
| 关闭后仍报占用 | [装配与清理](../../crates/bleng/src/cleanup.rs)、[FFI 关闭回归](../../crates/bleng-ffi/src/tests/close.rs) | 区分装配前取消、已接管后取消、清理失败和进程被杀。查看 `last_close()` 与 `callbacks`、`connections`、`pending_io`、`peripherals` 的结果 |

## 沿生命周期查一次启动失败

假设宿主在 `start()` 尚未返回时退出。先确认**后端的清理责任已经移交给谁**。以下三处断点比单看 `Central` 是否关闭更有用。

1. **装配前。** Rust 的 [`Bleng::new`](../../crates/bleng/src/facade/mod.rs) 只创建运行时，`Bleng::open` 才把装配和初始化串起来。RN 和 Flutter 从 [`Central::start` 和 `AssemblyBackend`](../../crates/bleng-ffi/src/central.rs) 进入。若还没进入 gate 构造，FFI 交接对象负责回滚。用 [启动取消测试](../../crates/bleng-ffi/src/tests/close.rs) 对比移交前后 `dispose()` 的调用次数。
2. **装配中。** [`BackendPort::assemble_backend`](../../crates/bleng/src/runtime/backend_port.rs) 在生命周期许可范围内构造 gate。`BackendGate::new` 接手后，校验能力或绑定入口失败会执行回滚。即使 `dispose()` 返回成功，也要检查剩余资源。若关闭与装配并发，沿 [`AssemblyAdmission`](../../crates/bleng/src/cleanup.rs) 查看许可何时提交或释放。
3. **关闭中。** [`ShutdownCoordinator::coordinate_shutdown`](../../crates/bleng/src/runtime/owner.rs) 撤销观察、发起清理，并等待 actor 和清理结果。`BackendGate::dispose` 取走后端后释放命令锁，再排空事件入口并清理平台对象。丢弃最后一个 `Bleng` 会请求关闭，显式 `shutdown()` 才能让调用方核对结果。看[装配竞争测试](../../crates/bleng/src/runtime/tests/assembly.rs)中的 `cancelled_close_waiter_does_not_cancel_owner_shutdown`，理解为什么等待任务退出后清理仍需继续。

## 分别确认 owner、连接和数据库的状态

`shutdown()` 返回原始资源计数。`shutdown_checked()` 还要求全部归零。需要保留原始回执的宿主在安装下一代之前调用 `verify_resource_zero`。若替换过程在装配期间中断且无法证明清理成功，前一代的成功回执不能授权下一次尝试。

`Requested` 记录断开意图。断开命令失败时，连接可能依然存活，也可能已经丢失。[Daemon 观察器](../../crates/bleng-server/src/serve/connection.rs)按连接协调断开等待者与终态交付，两种事件顺序下租约都能得知实际断开。传输中断后，根据租约仍持有的资源恢复，丢弃无法确认的 GATT 树。详见[会话生命周期走读](read-path.zh-CN.md)。

设备清单查询与平台身份认领各允许 32 条未结算命令。等待超时后，命令在结算前仍占用预留。发现进行时，RSSI 与 Android MTU 协商可以排在发现之后。旧回调未排空时禁止接纳新操作。MTU 快照和连接优先级请求已经交接且没有待决取消时，不再阻止发现。

## 保持跨端一致的三个判断

**同一条错误由谁定义。** 先读 [`failure.rs`](../../crates/bleng/src/failure.rs) 和[共享样例](../../testkits/facade-contract.json)，再看 [FFI 投影](../../crates/bleng-ffi/src/failure.rs)和 [Tauri 投影](../../integrations/tauri-plugin-bleng/src/error.rs)。业务判断依据 `domain` 和 `code`，需要诊断平台问题时保留 `platform`。同样是超时，`bleng.timeout` 可以再次等待，`bleng.operation.timeout` 已经结算。接入层校验参数类型、IPC 编码和窗口句柄等传输输入。生产路径仍由 Rust 执行归属、准入、期限和清理规则。接入层须保留由此产生的失败域、错误码和平台详情。

[Tauri 扫描终态](../../integrations/tauri-plugin-bleng/src/views.rs)为 `reason: "failed"` 时，按结构化 `failure` 判断。原 `error` 字符串保留用于显示，内容与 `failure.message` 相同。正常结束时没有 `failure`，`error` 为 `null`。交付失败则拒绝本次拉取。

**哪个预算耗尽了。** 新命令受 [owner 提交队列](../../crates/bleng/src/runtime/owner.rs)约束。每条连接的 I/O 与订阅变更共用 [`MAX_PENDING_IO_PER_CONNECTION`](../../crates/bleng-core/src/contract/types.rs)，L2 在[预留](../../crates/bleng/src/runtime/reservations/connection.rs)时检查，L1 在[入队](../../crates/bleng-backend-kit/src/lane.rs)时再次检查，保护直接通过 gate 派发的调用者。发现、稳定订阅路由和连接生命周期另有规则。容量检查分别可能产生 `OperationBusy` 和 `ResourceExhausted`，需保留失败发生的阶段。

**丢失哪种事件还能继续。** `BackendPort` 在提交到 actor 前分开申请控制和数据许可。数据入口过载可以丢弃并统计广播。通知值丢失会让关联的通知观察失败。控制事件无法入队时，运行时进入故障关闭，因为继续运行可能永远缺少结算证据。这里的入口预算与每个消费者的有界积压是两处不同的检查。调整其中一处时，分别构造两个压力源。

**JS 公共逻辑。** RN 与 Tauri 的迭代退出、空闲重试、MTU、扫描数值和等待期限校验由 [shared-js.ts](../../tools/abi/shared-js.ts) 维护。两端分别传入自己的错误类型和拉取、分离函数。修改后运行 `pixi run just binding::shared-js-update`，将生成的两份包内文件随源码一起提交。`pixi run just binding::shared-js-check` 核对内容。Rust 的等待上限和每批上限定义在 [bleng-core](../../crates/bleng-core/src/contract/types.rs)，修改时同步扩展[共享用例](../../testkits/facade-contract.json)。

## 一次改动从哪里动手

以“给特征读取增加一个选项”为例，先确定它是否会改变所有后端都需要理解的命令。若只是页面等待多久，已有 `wait(timeout_ms)` 可以表达，修改调用方即可。若它改变平台应执行的操作，按下面的顺序追踪。

1. **写出语义和反例。** 请求有哪些身份？不支持时何时失败？成功需要哪些事件？取消、超时、失效、断开和迟到回调各自保留什么？从[脚本后端](../../testkits/bleng-testkit/src/scenario_backend.rs)构造一个原实现会失败的例子。
2. **定义最小契约。** 在 [commands](../../crates/bleng-core/src/contract/commands.rs) 和 [events](../../crates/bleng-core/src/contract/events.rs) 检查 DTO、验证与完成条件。只有确实共用的原生规则才下沉到 [backend-kit](../../crates/bleng-backend-kit/src/)。平台支持范围要与 [capabilities](../../crates/bleng-core/src/contract/capabilities.rs) 一致。
3. **覆盖平台和引擎。** Apple、Android、内存实现都要有明确行为。按 [messages](../../crates/bleng/src/runtime/messages/) → [reservations](../../crates/bleng/src/runtime/reservations/) → [门面](../../crates/bleng/src/facade/) 检查提交、关联和结果。只有连续观察需要额外考虑 [lanes](../../crates/bleng/src/lanes/)。新增等待者时验证另一台设备仍可推进。
4. **核对每个消费者。** RN 与 Flutter 共用 [FFI views](../../crates/bleng-ffi/src/views/)。Tauri 另查 [命令](../../integrations/tauri-plugin-bleng/src/commands/)、[权限](../../integrations/tauri-plugin-bleng/permissions/)和 [guest](../../integrations/tauri-plugin-bleng/guest-js/index.ts)。桌面协议变更另查 [wire](../../crates/bleng-wire/) 和 [server](../../crates/bleng-server/)。先决定该能力是否应该经该入口公开。对齐行为，保留传输和平台真实限制。
5. **选择验证层并记录结论。** 白盒时序放在同模块的 `*_tests.rs` 或 `src/tests/`（生产模块不写内联 `mod tests`），测试专用 helper 留在测试模块里，不要散落成生产类型上的 `#[cfg(test)]` 方法。crate `tests/` 下的黑盒测试只使用公开 API、线协议或场景表面。三端共用行为放入[门面契约](../../testkits/facade-contract.json)。改动公开 API 时同步双语文档，生成文件只通过所属生成器更新。六份 [API 快照](../../api-snapshots/)的更新需要独立评审，差异出现时先定位原因。

## 诊断输出去向

库、后端与适配层只通过 `tracing` 发出记录，不安装 subscriber；由进程入口（CLI、应用、测试宿主）安装落点。`eprintln!` 只用于 CLI 输出与回执，统一带 `bleng: ` 前缀。不要为方便在生产代码里加打印。

## 从小到大运行检查

以下命令在仓库根目录运行。首次使用先读[项目设置](../../README.zh-CN.md)及[测试准备](../testing/README.zh-CN.md)。

| 改动 | 优先执行 | 再覆盖 |
|---|---|---|
| 引擎和生命周期 | `pixi run just test::bleng` | `pixi run just test::core test::conformance` |
| 两个平台共用的队列 | `pixi run cargo test --locked -p bleng-backend-kit --lib` | 在 macOS 运行 `pixi run cargo test --locked -p bleng-backend-apple -p bleng-backend-android --lib`，确认目标平台测试确实被发现 |
| 跨端接口和错误 | `pixi run just binding::api-parity test::facade-contract` | `pixi run just react-native::ubrn-generated-check flutter::generated-check`，再跑受影响的宿主 |
| 工具与夹具 | `pixi run just test::tools lifecycle` | `pixi run just test::tools-fixture` |
| 交付物 | `pixi run just package::test` | `pixi run just package::smoke` 验证安装后的 npm 包，原生交付看[打包指南](../testing/README.zh-CN.md) |

提交前运行 `pixi run just fmt`、`pixi run just lint`、`pixi run just verify`。Markdown 修改再运行 `pixi run just docs-check-mermaid`。`verify` 包含接口清单和共享门面测试。完整工具套件、`test::offline-stress`、`tauri::gate`、`desktop::desktop-e2e` 和物理射频测试各有独立入口。`package::gate` 允许空 `dist/`，无法证明可交付包已经生成。配方以 [justfile](../../justfile) 为准。

## 如何判断已经修好

一条好的回归测试能在旧实现上复现问题，修复后还会验证相邻对象没有受损。比如验证取消 A 的排队读取时，也断言 B 的值仍按序到达，A 的下一条操作没有收到迟到数据，关闭后资源归零。需要真实平台证据时，按[移动端指南](../testing/mobile-scene-lanes.zh-CN.md)选择指定设备、构建摘要、独立租约与新输出目录。区分离线模型、真机常规路径和系统中断专项，在[报告](../testing/reports/README.zh-CN.md)中明确未覆盖的路径。
