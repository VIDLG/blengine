# nRF52840 Multifunction Fault v2 测试夹具

[English](README.md) · [简体中文](README.zh-CN.md) · [夹具职责划分](../../../docs/research/peripheral/peripheral-provider-ownership.zh-CN.md) · [更新测试包](../README.zh-CN.md)

同一 v2 固件族支持常规 RF、取消测试所需的非阻塞读挂起、响应写故障和受管 CCC 故障。夹具仅用于测试。[v1 声明](firmware/images/README.zh-CN.md)只保留为历史证据。

```mermaid
flowchart TD
    Scene[BLEngine 场景交接] --> Driver[nrfix 直连驱动与物理锁]
    Driver -->|串口 BTP| Board[nRF52840 DK A 或 B]
    Board <-->|BLE RF| Central[手机或 Mac Central]
```

## 冻结的 A/B 输入

`nrfix`（`src/nrfix/`、`firmware/`、`profiles/`）是直连驱动、原生 `DeviceLease`、协议编解码和静态固件输入的唯一来源（Python 侧通过 `nrfix.resources` 访问）。BLEngine 通过 `pixi.toml` / `pixi.lock` 固定打包后的 `nrfix` wheel。两块 DK 均已刷写 Zephyr `d3e0d6716ef8` 的最终两遍构建产物。即时 BTP 读回与各自契约一致，含中性命名的 profile ID、广播名和有序能力列表。

| 输入 | A（`dk_a`） | B（`dk_b`） |
|---|---|---|
| 运行 profile | [Profile A](firmware/profiles/multifunction-rf-v2-a.json) | [Profile B](firmware/profiles/multifunction-rf-v2-b.json) |
| 预期镜像身份 | [契约 A](firmware/contracts/multifunction-rf-v2-a.json) | [契约 B](firmware/contracts/multifunction-rf-v2-b.json) |
| 广播名 | `RF-Test-A` | `RF-Test-B` |
| 能力 | 统一 15 项有序能力（含 `att-fault-hold-timeout-40000`、`att-fault-value-244`、`att-reject-error-v1`、`notification-tx-observation-v1`） | 与 A 完全一致的统一 15 项有序能力 |
| 主服务 UUID | `fd600000-0000-4000-8000-000000000000` | `fd700000-0000-4000-8000-000000000000` |

在 BLEngine 根目录执行 `pixi run just peripheral::profiles-check`。它通过 `nrfix.resources` 逐字节比对两份 profile、两份契约与已安装 `nrfix` wheel 内的副本，并检查两个槽位身份各异、GATT 语义一致。

宿主按冻结的 profile 通过 BTP 下发广播数据、GATT 值和描述符。两个槽位的厂商 ID 都是 `0x0059`，载荷不同。`read-only` 的值 `READ_1` 与 `updates` 的描述 `Events` 可区分两个读取目标。选择目标特征下的 `0x2902` 描述符，数据库中第一个 CCC 可能属于其他特征。

`nrfix/firmware/contracts/multifunction-rf-v2-{a,b}.json`（经由 `nrfix.resources.contract_path` 读取）是唯一的现行契约。旧版 v1 / 旧品牌契约与 `installed-v2.json` 兼容层均已退役；`prepare_session()` 与 `attest_session()` 严格要求中性 v2 身份和统一的 15 项能力集。

## 安全启动会话

1. 在本机配置 `blengine.local.toml` 的 `peripheral_nrf52840.devices` 下填写每块 DK 的完整 USB 序列号、BTP 端口和 profile，参见[配置示例](../../../blengine.local.example.toml)。该文件不纳入版本控制。双连接需要两块独立开发板，各自冻结请求并取得实时证明。
2. 驱动按规范化的 USB 身份加锁，重新核对端口并匹配请求后才打开串口。Python 驱动与独立 Rust CLI 复用同一把物理锁。禁止在已租用的 DK 上另开传输通道。
3. 驱动通过 BTP 读取已装镜像身份，在配置 GATT 或广播前确认故障引擎空闲且对端未连接。拒绝接管未知会话。故障票据结算、迟到事件排空和清理均在同一条传输通道与同一租约内完成。
4. 每次会话都要声明[广播策略](advertising-policy.md)。固件默认 `one-shot`，桌面会话准备工具默认 `persistent`。[Tauri 恢复和指示场景](../../../docs/testing/desktop.zh-CN.md)各自在 `dk_a` 上新建 `one-shot` 会话。

板卡冷启动后，`nrfix` 直连 BTP 探针 `host-notification-observation` 核验镜像证明及 `GET_LIMITS`、`QUERY 0x23` 响应中一致的启动随机数，报告 `supported` 且观测器关闭（`enabled=false`），查询前后 GAP 和 GATT 均未注册。统一 15 项能力固件下 DK-A 与 DK-B 均声明 `notification-tx-observation-v1`（若某自定义镜像未声明该能力，探针止于镜像证明并返回 `unsupported`，CLI 退出码 `2`）。禁止用 `0x20` 探测或回退。它设置广播策略，发送 `01` 会启用持久广播。

## 场景交接与证据

BLEngine 的 [DirectFixture 子类](direct_fixture.py)继承包内的 `DirectFixture`，导入时别名为 `FixtureSessionDriver`。子类只增加测试宿主的场景文件交接。[Provider](provider.py)负责启动、就绪检查和关闭本次启动的进程。应用执行生产 BLE 命令并上报观测，UART 由 Mac 控制。RN 工作台切换视图时须保留当前运行。

注入故障前先连接并发现目标属性。宿主核验对端、句柄和初始状态，收到 `ARMED` 后才放行应用操作。只有匹配的 `HELD` 回执能证明已捕获请求。包内 `nrfix.btp.fault` 实现厂商服务及索引 `0xff/0xff`、协议 v2 和操作码 `0x10–0x16`。三类操作共用一个槽位。无响应写命令、准备写和长写不能占用该槽位。

| 场景 | 必须取得的证据 |
|---|---|
| `cancellation` | 挂起首个读请求，取消排队读，再结算首个读并验证恢复。读成功记为 `NORMAL_NO_COMMIT`。 |
| `write-reject` | 匹配响应写，不调用目标回调即拒绝请求，验证应用收到失败并读回原始字节。 |
| `ccc-enable-reject` 和 `ccc-disable-reject` | 匹配 CCC 描述符和方向。关闭前须证明已启用。分别验证远端保留的配置和应用订阅行为。 |
| `recovery` 和 `recovery-ten` | 在同一个 Central 实例下验证外设主动断连并恢复，分别执行一轮和十轮。 |

固件通过 `GET_LIMITS` 动态通告实时上限：**ARM 上限为 10 秒**，**HELD 上限为 40 秒**，**响应结算上限为 2 秒**，**退役上限为 5 秒**，**故障载荷上限为 244 B**。STATUS 不续期。Apple 和 Android 共用 [30 秒生产 I/O 看门狗](../../../crates/bleng-backend-kit/src/lib.rs)，40 秒 HELD 上限可直接覆盖生产 30 秒看门狗。

COMMIT 沿用正常权限、授权和回调路径。REJECT 默认返回 ATT Unlikely Error（`0x0E`），也可由调用方指定任意合法 ATT 错误码（`0x01–0x13`、`0x80–0x9F`、`0xE0–0xFF`），不调用目标回调；HELD 期间的 ABORT 或挂起超时返回 `0x0E`。分别记录回调结果、提交字节、响应顺序和 TX 完成情况。应用是否收到数据须由 Central 侧证明。

断连后可用精确票据读取保留的 STATUS。旧票据无权对已退役连接执行 RESOLVE 或 ABORT。重新 ARM 前须确认 `RETIRED`、`REARMABLE`、无基础设施错误，且连接引用、承载固定计数、响应缓冲区、结算任务、待完成 TX 和待发送证据六项计数全部归零。迟到清理不能撤销隔离失败。另行验证原生资源归零、旧事件隔离和本次会话的清理结果。进程退出本身无法证明这些事实。

桌面[响应写](desktop_fault.py)和 [CCC](desktop_ccc_fault.py) 检查会解码保留的 STATUS，核对会话随机数、票据、操作、目标、对端、载荷、决策、存储值和清理结果。CCC 执行器在打开夹具前和实际执行时都会核对请求方向。BLEngine 汇总回执、应用观测和清理证据后给出最终判定。

## Rust DK 就绪检查

两块 DK 均已安装 Rust 固件时，使用[原生启动器](native_readiness.py)。它只用 Python 标准库读取 `dk_a`、`dk_b` 的本机映射和 Profile，核对 CLI 私有副本并通过标准输入传入设备选择。只有 Rust 宿主打开串口。程序和两份构建清单的 SHA-256 均需从独立审核记录取得。

```sh
pixi run just peripheral::nrf52840-multi-readiness \
  --native CLI CLI_SHA256 --image BUILD_A MANIFEST_SHA256_A \
  --b-image BUILD_B MANIFEST_SHA256_B --authorize-advertising
```

运行期间请勿让 Central 连接。两板各广播约两秒。`overlap_ms_min` 为正表示板端报告的广播窗口确有重叠。手机实收需另跑 RF 场景。失败后先分别检查两块板。程序不会复位、刷写或自动切换协议。没有 Pixi 时可用 Python 3.11+ 在仓库根目录运行 `python -BS -m tests.peripherals.nrf52840.native_readiness` 并传入相同参数。见[验证报告](../../../docs/testing/reports/2026-12/2026-12-20-native-readiness.md)。

## 运行夹具

单板使用 `pixi run just peripheral::nrf52840-direct-start <fixture-request>` 传入冻结的 v2 请求。用 `peripheral::nrf52840-status` 和 `peripheral::nrf52840-stop` 查看和关闭已记录的进程。`python -m tests.peripherals.nrf52840.provider direct-start --help` 列出协调模式。除 `notification` 外都需要协调目录。

[多板入口](multi_fixture.py)要求每块选定的 DK 都有本轮新冻结的请求。启动任何子进程前，控制器核对各板的端口、物理身份和 profile。现场回执通过核验后才确认就绪。两块板均运行 Zephyr v2 时，使用 `pixi run just peripheral::nrf52840-zephyr-readiness` 分别准备一次性广播请求并检查两侧的退出结果。后台双板模式按板记录启动 ID、PID、进程组和日志，只向身份仍匹配的进程组发送信号。

多板路径复用 `COORDINATION_MODES`，另支持 `persistent-peer-loss`。`pixi run just tauri::apple-peer-loss 0` 执行 macOS 双连接短测。断连未确认、停止广播失败或本地清理失败都会使本轮失败。重试须使用新请求。

[移动端 RF 指南](../../../docs/testing/mobile-scene-lanes.zh-CN.md)介绍受管宿主流程，工作台行为见[宿主工具说明](../../../docs/research/react-native/react-native-host-tooling-architecture.md)。

```sh
pixi run just react-native::formal-host-android-managed-sequence --help
pixi run just react-native::formal-host-ios-managed-sequence --help
pixi run just flutter::consumer-android-managed-sequence --help
pixi run just flutter::consumer-ios-managed-sequence --help
pixi run just tauri::android-managed-sequence --help
pixi run just tauri::ios-managed-sequence --help
```

无硬件回归可用 `pixi run just test::nrf52840` 单独检查夹具，或用 `pixi run just test::tools-fixture` 一并检查工具和夹具。[本地测试](tests/)覆盖交接、准入、回滚和清理。通用仿真器与合成夹具资源位于 `nrfix.testing`；[本地辅助目录](support/)仅保留 BLEngine 场景辅助且实机代码不引用。通用驱动和协议回归由 `nrfix/tests/{btp,core,fixture,testing}/` 维护。

## 固件构建与刷写

在 `nrfix` 根目录使用已配置的工具链执行固件命令。从 `firmware/images/` 与 `profiles/` 选择同槽位的声明和 profile。使用本次构建打印的 `build_dir/images/<image_id>/nrfix-build-manifest.json`。

```text
pixi run just firmware-build-dk-image <declaration.json> <profile.json>
pixi run just firmware-export-contract <build-manifest.json> <declaration.json> <profile.json> <new-contract.json>
pixi run just firmware-check-contract <build-manifest.json> <declaration.json> <profile.json> <tracked-contract.json>
```

清单绑定输入快照、实际源码、配置和两遍构建的归一化摘要。导出拒绝覆盖已有契约，校验只读核对已有契约。两者均无法证明安装状态。

**刷写指定 DK 需要明确授权和新物理租约。** 确认值取自清单中的原始 HEX 文件 SHA-256。归一化镜像摘要不能用于授权刷写。

```text
pixi run just firmware-provision-dk <build-manifest.json> <raw-hex-sha256> <contract.json> <new-installed-attestation.json>
```

刷写和 BTP 实时核验在同一租约内完成。单独执行 `firmware-flash-dk` 无法取得安装证明。授权安装且实时核验通过后，在 `nrfix` 更新现行契约，保留历史绑定，再刷新测试包与已评审的快照。常规构建、检查和 RF 测试绝不刷写或复位开发板、安装工具、接受许可或重试破坏性操作。

## 历史证据

镜像证明 TLV 和独立 JSON 使用 schema 1。实时会话回执严格使用 schema 2 保留能力顺序；schema 1 旧回执与已退役旧契约均被拒绝。

对已退役的 profile，[read_historical_scan_bundle()](../../../tools/rf/evidence.py) 核验封存清单和哈希，返回原始结果并标记 `current_policy_verified=False`。`verify_scan_bundle()` 按现行规则检查槽位、GATT 和描述符。保留原始文件。

[DK-B 恢复与手机实测](../../../docs/testing/reports/2026-10/2026-10-18-v2-dk-b-mobile-full-suite.md)仅适用于当时的候选。[真实 Central 预检](../../../docs/testing/reports/2026-10/2026-10-18-real-central-rf-preflight.md)记录各平台范围。手机 RF、Mac HIL 和 Linux/BabbleSim 需要各自的证据。手机 RF 可独立于 Linux/BabbleSim 启动。

早期报告包括 [iPhone 挂起 ATT](../../../docs/testing/reports/2026-09/2026-09-27-react-native-ios-dk-pending-att-maintained.md)、[常规 RN RF](../../../docs/testing/reports/2026-10/2026-10-13-normal-attested-rn-rf-lab.md)、[原生看门狗 RF](../../../docs/testing/reports/2026-10/2026-10-13-rn-native-watchdog-rf.md) 和[多功能 A/B RF](../../../docs/testing/reports/2026-10/2026-10-14-multifunction-nrf-rn-rf.md)。历史报告不能授权新会话。
