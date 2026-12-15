# nRF52840 Multifunction Fault v2 非阻塞 ATT 故障控制

[夹具职责划分](peripheral-provider-ownership.zh-CN.md) · [运行指南](../../../tests/peripherals/nrf52840/README.zh-CN.md) · [架构计划](../../../.plan/PLAN.md)

DK-A 和 DK-B 均已刷写 Zephyr `d3e0d6716ef8` 的最终两遍构建产物。即时 BTP 读回确认两板的 profile ID、广播名均采用中性命名，能力顺序与各自契约一致。DK-B 冷启动后的只读查询结果见[广播与通知观测](#广播与通知观测)。此前的手机 RF 结果仅适用于当时的候选。

## 1. 固件范围与职责

正常 RF、通知、指示、被动断连和故障测试共用一个固件族。读请求、响应写和受管 CCC 写共用一个非阻塞 ATT 槽位。旧 v1 信号量实现和 GATT 服务 `0x02` 的 `0x24–0x27` 命令已退役。[v1 声明](../../../tests/peripherals/nrf52840/firmware/images/README.zh-CN.md)仅供历史查证。

| 位置 | 职责 |
|---|---|
| Zephyr 的 Bluetooth host 与 `tests/bluetooth/tester` | 捕获真实请求，执行原生回调，管理承载、响应缓冲区、期限、回执、隔离和退役。板端处理程序定义命令与响应布局。 |
| `nrftest/src/nrftest/`（`btp/`、`fixture/`、`testing/`、`resources.py`、`profile.py`、`resource_lease.py`） | 通用直连驱动、原生物理锁、直连 BTP 协议代码（含 `QUERY 0x23` 通知观测查询）、公开资产入口（`nrftest.resources`）与合成测试工具包（`nrftest.testing`）的唯一来源。`fixture/direct.py` 管理完整会话，`btp/fault/` 编解码并核验故障票据。 |
| `nrftest/src/nrftest/cli.py` 与 `fixture/host_ops.py` | 基于 `nrftest.btp` / `nrftest.fixture` 的统一 Typer 宿主 CLI、USB 串口选择、遥测与宿主操作（AutoPTS 与 `socat` 已退役）。 |
| `nrftest/src/nrftest/{firmware,setup}/` 与 `toolchains.lock.toml` | 固件构建、契约导出、授权刷写、J-Link 复位和安装核验。`firmware/policy.py` 单独校验多功能夹具的身份、能力和配置。 |
| `nrftest/firmware/{boards,images,contracts}/` 与 `profiles/` | 统一静态固件资产（板卡配置、DFU 配置、15 项能力 A/B 镜像声明、现行契约与 profile），随 wheel 打包至 `_bundled/`。 |
| BLEngine [测试外设](../../../tests/peripherals/README.zh-CN.md)与 [RF 工具](../../../tools/rf/) | 通过 `pixi.toml` / `pixi.lock` 安装 `nrftest` wheel，冻结输入，选择目标、动作时机和预算，协调宿主，核验 Central 观测、清理结果和最终证据。 |
| Central 测试应用 | 执行生产 BLE 操作并报告结果。RN 沿用 Tests → Current run → Evidence 工作台，切页保留当前会话。UART 控制留在 Mac。 |

`CONFIG_BTTESTER_ATT_FAULT=y` 启用默认关闭的 `CONFIG_BT_TESTING_ATT_FAULT` 和镜像证明（`CONFIG_BTTESTER_FIXTURE_ATTESTATION=y`）。固件要求 `CONFIG_BT_MAX_CONN=1`、`CONFIG_BT_EATT=n`，仅支持固定 ATT 承载、单连接、单活跃槽位；支持最多 **244 字节**故障值、**40 秒**挂起上限、写入长于原值的数据以及在 `RESOLVE(REJECT)` 中指定自定义 ATT 错误码。`CONFIG_BT_TESTING_ATT_FAULT_REGRESSION` 只用于测试注入，正式候选须关闭。

无响应写没有可延迟的 ATT 响应。签名写、Write Command、准备写、执行写和长写均不能领取故障票据。冲突写入会使当前尝试失败并隔离连接。场景可在固件上限内选择期限和目标，不能放宽资源限制、延长已生效的期限或解除隔离。

## 2. 会话与资源生命周期

### 启动和清理

`nrftest.fixture.direct.DirectFixture` 通过 `port_lease()` 获取或核验进程内的 `DeviceLease`。系统文件锁按规范化的 J-Link 或 nRF USB 序列号互斥。加锁后重新核对 USB 身份，确认端口、资源身份和冻结请求相符，才打开串口。独立 CLI 探针共用同一把物理锁。每块 DK 同时只允许一条传输通道。

`DirectFixture._start()` 先核验实机镜像，再注册所需服务并通过 `GET_LIMITS` 确认引擎空闲。若 `peer_present` 为真，立即拒绝启动。禁止接管或断开归属不明的连接。通过检查后才允许初始化 GATT 和广播。场景交接、票据结算、迟到事件排空与清理共用原 BTP 会话和租约。单独关闭本地资源无法证明广播已停或对端已断开。

常规检查和 RF 测试绝不刷写或复位 DK。卡住的测试板须先确认归属，取得针对该板的明确授权和新租约，核对 J-Link 序列号后才能单独恢复。目标软件复位不改写镜像。BTP 没有 `CORE_RESET`。Android 手机的已有锁目录也不能按 PID 推定失效，须由操作者确认归属后显式处理。

### 板端请求与响应

ACL 接收、ARM 准入、请求结算和数据库控制在同一 Bluetooth RX 工作队列执行。BTP 命令线程只移交有界副本。超时且尚未开始的控制不得迟到执行。锁只保护元数据，不跨越回调、UART、阻塞分配或原生发送。

| 资源 | 约束 |
|---|---|
| RX 请求 | 在目标回调前复制匹配请求，立即交还 RX 缓冲区。断连无需等待 RELEASE、ABORT 或宿主确认。 |
| 连接和承载 | 按连接代际持有引用，分别固定 ATT 上下文和通道存储。断开时先使旧槽位失效，资源排空后才回收。代际检查不能代替存储固定。 |
| 响应 | ARM 用 `K_NO_WAIT` 预留一个缓冲区，正常响应、校验失败、REJECT、ABORT 和到期均使用它。 |
| 回执 | 在提交前预留空间，分别复制操作前的值、请求字节和操作后的值。 |
| UART | 响应、异步 GATT 完成和事件共用九个静态块与八项指针队列。仅 TX 线程等待 UART，在途帧仍计入待发送证据。溢出记为基础设施失败。 |
| 退役 | 等待缓冲区释放、TX 完成、证据和结算任务排空、承载解除固定。逾期隔离，禁止提前复用。 |

活跃槽位或待发送证据会阻止服务重置、增删属性和宿主改值。GAP 断连仍可执行。固件在 ARM、捕获和 COMMIT 前复核初始值，只读取已知 Tester 值或受管 CCC 元数据。每个 CCC 描述符独立保存配置，沿用 `bt_gatt_attr_write_ccc`。

原响应尚未排入固定承载的 L2CAP FIFO 时，同一承载上的第二个 ATT Request 会触发连接保护。固件不执行第二个回调，也不发送第二个响应，以免无句柄的 WRITE_RSP 被误认成首次完成。确认、通知和合法的非冲突命令仍可处理。

进入 FIFO 即达到 `ANSWER_ORDERED`。此后普通请求可以继续，新 ARM 仍须等旧资源排空。TX 完成只证明本地协议栈或控制器的进度。冲突或发送失败时只提交一次非阻塞 HCI 断连。若分配失败或缺少完成事件，固件保留资源并最终隔离连接。

## 3. 状态、期限与证据

```mermaid
flowchart TD
    Idle -->|准入并预留响应| Armed
    Armed -->|已复制匹配请求| Held
    Armed -->|取消、到期或断连| Retiring
    Held -->|提交、拒绝、取消或到期| ResolutionQueued
    Held -->|断连或基础设施失败| Retiring
    ResolutionQueued -->|原连接有效且提交获准| Committing
    ResolutionQueued -->|拒绝或失败| Retiring
    Committing -->|记录结果和响应归属| Retiring
    Retiring -->|期限内排空| Retired
    Retiring -->|超时或不可恢复错误| Quarantined
    Retired -->|新票据| Armed
```

| 阶段 | 固件期限 |
|---|---|
| ARM 等待请求 | 100–10,000 ms |
| HELD 挂起已捕获请求 | 100–40,000 ms |
| 响应结算 | 2,000 ms |
| 退役 | 5,000 ms |

所有期限均基于单调时钟。`now >= deadline` 时到期优先。STATUS、就绪检查和重复请求均不续期。宿主另有独立预算。

Apple 和 Android 共用 [30 秒生产 I/O 看门狗](../../../crates/bleng-backend-kit/src/lib.rs)。固件 **HELD 最长 40 秒**，可直接覆盖 30 秒生产看门狗；也可按需在场景中配置更短的测试看门狗并记录固件到期前的原生终态。固件到期只能证明固件保护生效。

- `RESOLVE(COMMIT)` 的 ACK 只证明受理。固件通过原 `perform_write`、`read_cb` 或 `att_chan_read` 路径处理权限、授权和回调。读成功记为 `NORMAL_NO_COMMIT`。写提交须同时有回调结果和目标写后快照，不能只看 `perform_write()` 返回零。
- REJECT、HELD 期间的 ABORT 或到期均跳过目标回调，返回 ATT Unlikely Error `0x0e`。尚未捕获请求时，ARM 取消或到期立即停止拦截，不发 ATT 响应。
- 断连先发生时记 `DISCONNECTED_UNCOMMITTED`。若提交已获准，不能承诺回滚。后续资源错误单独记录，不覆盖原裁决或提交结果。
- STATUS 只保留当前或最后一份回执。断连后可用精确票据读取。旧票据无权 RESOLVE 或 ABORT，新 ARM 会覆盖旧回执。
- 重新 ARM 前须满足 `RETIRED`、`REARMABLE`、无基础设施错误，且连接引用、承载固定计数、响应缓冲区、结算任务、待完成 TX 和待发送证据六项计数全部归零。退役前先检查期限。迟到完成允许安全回收，不能撤销隔离。

`GET_LIMITS` 的 `BUSY` 也可能来自仍在发送的 Tester 响应或 GAP 事件。启动和 ARM 需通过 `require_idle()`。恢复广播等允许短暂排空的操作只能在原预算内等待，并重新读取空闲状态。遇到隔离、未知标志或超时立即失败。最终判定还需核验 Central 账本、对端断开、旧事件隔离和租约内清理。

## 4. 厂商协议

服务和索引均为 `0xff`。镜像证明沿用 `0x01` 和 schema 1。故障协议版本为 2，整数按小端序逐字段编码，随机数保留原始字节。直连端使用 `nrftest.btp.fault`（`src/nrftest/btp/fault/`），BLEngine 通过已安装的 `nrftest` wheel 导入。

| 操作码 | 命令 | 请求内容 | 请求长度（字节） |
|---|---|---|---|
| `0x10` | GET_LIMITS | 版本 | 1 |
| `0x11` | ARM_WRITE | 公共头、带长度的初始值和预期请求值 | 最多 552 |
| `0x12` | ARM_CCC | 公共头、初始值和请求值，各为 u16 | 66 |
| `0x13` | RESOLVE | 版本、票据、决策（1 COMMIT 或 2 REJECT）及可选 ATT 错误码 | 57 或 58 |
| `0x14` | ABORT | 版本、票据 | 56 |
| `0x15` | STATUS | 版本、票据 | 56 |
| `0x16` | ARM_READ | 公共头、带长度的初始值 | 最多 307 |

ARM 公共头含版本，共 62 字节。票据为 55 字节。字段按下列顺序编码。

```text
ARM
u8 version, boot_nonce[16], owner_nonce[16], u32 expected_connection_epoch,
u32 expected_bearer_epoch, u32 expected_database_epoch, peer[7], u16 handle,
u32 arm_budget_ms, u32 hold_budget_ms

Ticket
boot_nonce[16], owner_nonce[16], u64 sequence, u32 connection_epoch,
u32 bearer_epoch, u32 database_epoch, u8 operation, u16 handle
```

`owner_nonce` 使用本次运行 UUID 的规范字节。`boot_nonce` 不允许用常量兜底。对端地址沿用 GAP 编码，禁止再次反转。序列号非零且不可回绕复用。操作编号 1、2、3 分别代表响应写、受管 CCC 写和读。支持位掩码为 7。固件可以捕获精确的 CCC 模式变更或同值写，最终由受管 CCC 路径决定结果。直连驱动拒绝用同值写模拟状态变化。

故障响应以 `u8 version, u8 result` 开头。失败响应恰好 2 字节。成功时 GET_LIMITS 为 61 字节，ARM、RESOLVE 和 ABORT 为 58 字节，STATUS 最多 834 字节。下列布局省略响应头。

```text
GET_LIMITS
boot_nonce[16], u8 supported_operations, u8 bearer_policy, u8 max_connections,
u8 max_live_slots, u8 max_value_length, u16 engine_flags, u32 arm_max_ms,
u32 hold_max_ms, u32 resolution_max_ms, u32 retirement_max_ms, u8 peer_present,
peer[7], u32 connection_epoch, u32 bearer_epoch, u32 database_epoch

ACK
ticket[55], u8 phase

STATUS
ticket[55], u8 phase, u8 winner, u16 flags, u8 request_opcode, u8 derived_write_flags,
u16 offset, peer[7], u8 normal_att_result, i16 callback_result,
u8 observed_length, observed_bytes, u8 before_length, before_bytes,
u8 after_length, after_bytes, u8 conn_refs, u8 bearer_pins, u8 response_buffers,
u8 resolver_work, u8 tx_pending, u8 evidence_pending, u32 arm_remaining_ms,
u32 hold_remaining_ms, u32 resolution_remaining_ms, u32 retirement_remaining_ms,
u8 outcome, u8 infrastructure_error
```

`bearer_policy` 只能为 0。`engine_flags` 的位 0 表示隔离，位 2 表示忙碌，其余位为零。无对端时地址和三项代际均为零，禁止 ARM。三段值各最多 244 字节。未知版本、枚举、保留位、错误长度或多余字节均导致校验失败。

| 字段 | 从 0 开始依次编号 |
|---|---|
| Result | OK、BUSY、BAD_STATE、STALE_TICKET、MISMATCH、RESOURCE_EXHAUSTED、INVALID_ARGUMENT、NOT_READY、UNSUPPORTED_PROTOCOL、TOO_LATE |
| Phase | IDLE、ARMED、HELD、RESOLUTION_QUEUED、COMMITTING、RETIRING、RETIRED、QUARANTINED |
| Winner | NONE、COMMIT、REJECT、ABORT、ARM_EXPIRE、HOLD_EXPIRE、DISCONNECT、PROTOCOL_FAILURE、RESOURCE_FAILURE |
| Flags 位 0–9 | REQUEST_CAPTURED、CALLBACK_INVOKED、COMMIT_OBSERVED、RESPONSE_QUEUED、TX_COMPLETED、TX_FAILED、INFRASTRUCTURE_FAILED、REARMABLE、NORMAL_PATH_EVALUATED、ANSWER_ORDERED |
| Outcome | PENDING、ARM_CANCELLED、ARM_EXPIRED、INJECTED_REJECT、HOLD_EXPIRED_UNCOMMITTED、DISCONNECTED_UNCOMMITTED、NORMAL_VALIDATION_FAILED、COMMITTED、NORMAL_NO_COMMIT、PROTOCOL_FAILURE、RESOURCE_FAILURE |
| Infrastructure error | NONE、CONFLICTING_TRAFFIC、PRECONDITION_CHANGED、RESPONSE_ADMISSION_TIMEOUT、RESPONSE_SEND_FAILED、RETIREMENT_TIMEOUT、EVIDENCE_OVERFLOW、OWNERSHIP_INVARIANT |

### 广播与通知观测

| 厂商操作码 | 用途 |
|---|---|
| `0x20` | 设置广播策略。`00` 为单次广播，`01` 为持久广播。 |
| `0x21` | CONFIGURE，配置通知观测。 |
| `0x22` | READ，读取通知观测记录。 |
| `0x23` | QUERY，只读查询通知观测状态。请求为版本字节 `01`，成功响应为 156 字节。 |

`nrftest` 的直连 BTP 探针 `host-notification-observation` 在同一租约和传输通道内先核验镜像。仅当镜像声明 `notification-tx-observation-v1` 时，才用 `GET_LIMITS` 取得启动随机数，发送一次 `QUERY 0x23` 并核对响应类型和启动随机数。禁止重试或回退到 `0x20`，相同的 `01` 载荷会启用持久广播。

- DK-B 冷启动后，探针确认 `supported`，观测器为 `disabled`（`enabled=false`），CLI 退出码为 `0`。查询前后 GAP 和 GATT 均未注册。
- DK-A 未声明该能力，探针止于镜像证明，返回 `unsupported`，CLI 退出码为 `2`。已声明能力却收到 `UNKNOWN_CMD` 则为 `query-unsupported`，退出码为 `1`。

通知观测默认关闭，保留原有批处理策略。只在关闭状态切换观测归属。旧标识只可更新原回执或记为未匹配。分别记录 SET_VALUE 存储、CCC 检查、订阅者选择、GATT 受理、ATT 排队、L2CAP 提交、缓冲区释放和 TX 回调。须另取 Central 回调及应用交付证据。观测轮询避开 HELD，在物理清理前尝试取得最终记录。保留原始错误、诊断错误和清理错误。

## 5. 镜像声明、运行输入与安装证明

`nrftest` 在 `firmware/images/`、`profiles/` 和 `firmware/contracts/` 维护镜像声明、运行输入和契约（Python 侧通过 `nrftest.resources` 读取）。下表列出当前 A/B 身份。每轮现场 RF 均须按冻结的现行契约核验本次 BTP 证明。

| 字段 | A | B |
|---|---|---|
| image_id | `nrf-multifunction-rf-v2-a` | `nrf-multifunction-rf-v2-b` |
| image_version / fixture_role | `"2"` / `multifunction-rf` | `"2"` / `multifunction-rf` |
| profile_id | `nrf52840-multifunction-v2-a` | `nrf52840-multifunction-v2-b` |
| 广播名 | `RF-Test-A` | `RF-Test-B` |
| 主服务 UUID | `fd600000-0000-4000-8000-000000000000` | `fd700000-0000-4000-8000-000000000000` |

BLEngine 通过 `pixi.toml` / `pixi.lock` 安装打包交付的 `nrftest` wheel。`pixi run just peripheral::profiles-check` 通过 `nrftest.resources` 逐字节比对本地冻结的 [profiles](../../../tests/peripherals/nrf52840/firmware/profiles/) 和 [contracts](../../../tests/peripherals/nrf52840/firmware/contracts/) 与包内副本，并核对槽位身份和 GATT 语义。刷新和只读校验命令见[测试包说明](../../../tests/peripherals/README.zh-CN.md)。

现行契约为 `contracts/multifunction-rf-v2-{a,b}.json`。旧版 v1 / 旧品牌契约与 `installed-v2.json` 兼容层已退役。实时会话回执严格使用 schema 2 保留能力顺序；镜像证明 TLV 和独立 JSON 使用 schema 1。

DK-A 与 DK-B 统一声明以下 15 项有序能力（两槽位能力完全一致，仅身份与服务 UUID 隔离）：

```text
normal-rf
gatt-reset
notification
indication
passive-disconnect
att-read-fault-v2
att-write-fault-v2
att-ccc-fault-v2
att-precommit-defer-v2
att-fault-arm-timeout-10000
att-fault-hold-timeout-40000
att-fault-value-244
att-reject-error-v1
advertising-persistent-v1
notification-tx-observation-v1
```

两槽位均启用 `CONFIG_BTTESTER_FIXTURE_ATTESTATION=y`、`CONFIG_BTTESTER_NOTIFY_OBSERVATION=y`、`CONFIG_BT_GATT_NOTIFY_MULTIPLE=y` 和 `CONFIG_BT_GATT_NOTIFY_MULTIPLE_FLUSH_MS=1`。两遍构建都须核实私有 host hook 已启用。

Tester 的 BTP MTU 为 1024 字节，扣除 5 字节头部，证明载荷最多 1019 字节。五个文本字段的 UTF-8 总长度为 T，能力数量为 N，能力名称总长度为 S，载荷长度为 `75 + T + N + S`。通用构建器允许 1 至 16 项能力，单名最多 32 字节，五个文本字段合计最多 320 字节，超限直接拒绝。按上表的 15 项统一能力计算，A 与 B 均为 451 字节，远低于 1019 字节上限。

### 构建和授权刷写

1. 在 `nrftest/toolchains.lock.toml` 固定已评审的 Zephyr 提交和 SDK 版本（AutoPTS 已退役）。核对 West 完成标记、活动项目、实际构建目录与受测提交。拒绝版本不符、未提交源码、未跟踪源码和链接输入。
2. 复用 `nrftest` 两遍构建。检查声明、板型、受限配置和协议长度。源码审计保存 Tester、蓝牙协议栈和公共头文件的清单、哈希与归档，记录板级配置、覆盖文件、声明、profile 和锁文件。
3. 核对编译命令与依赖，确认使用锁定的 ATT 源码。两遍之间及发布前复核输入。归一化摘要稳定后才发布清单，失败时撤销旧清单授权。
4. 通过多功能夹具策略后从实际产物导出契约。构建、导出、校验和更新 `nrftest` wheel 均不能证明安装。重放证据须绑定对应的源码提交、外部版本、输入、命令和产物哈希。源码清单只覆盖审计范围。
5. 刷写须明确授权指定 DK，取得新租约并确认原始 HEX 文件的 SHA-256。在同一租约内完成刷写和 BTP 即时读回后，才可更新现行契约。保留历史契约及其摘要绑定。后续 RF 会话仍需独立的实时证明。

## 6. 场景验收与历史证据

BLEngine 的 [DirectFixture 子类](../../../tests/peripherals/nrf52840/direct_fixture.py)只扩展场景文件交接。应用连接并发现目标属性后，宿主核验当前对端、句柄、初始状态和预算，收到 `ARMED` 后放行操作。只有匹配的 `HELD` 回执证明外设捕获了请求。请求字节、回调结果和 Central 的唯一终态须分别关联，不能从相同载荷推断命令 ID。

| 场景 | 验收条件 |
|---|---|
| 响应写 REJECT | 请求匹配且未提交，应用收到失败，同连接排队读返回旧值，后续正常写可完成。 |
| CCC 启用 REJECT | 描述符与目标值正确，应用收到失败，后续启用、收值、关闭可完成。仅凭没有通知无法证明本地补偿。 |
| CCC 关闭 REJECT | 起始订阅确已启用，拒绝后远端配置仍在，原订阅能继续收值。禁止用重新订阅替代连续性证明。 |
| HELD 期间原生超时 | 使用更短的测试看门狗，分别核验目标操作、排队操作、物理断连和新连接恢复。 |
| HELD 期间被动断连 | 不预先 COMMIT、REJECT 或 ABORT，RX 仍能处理断连，旧票据未提交即退役。 |
| 旧路由或令牌 | 旧控制不能操作新路由。迟到回调和到期事件被隔离，资源归零。 |

CCC 初始值不能只依赖 Tester 读取结果。Android 实测中，Central 已收到通知时读取受管 CCC 仍可能得到默认值 `0000`。宿主须声明已证明的初始状态，固件在捕获时复核。选取目标特征下唯一可读写的 `0x2902` 描述符，拒绝歧义或无变化的写入。

[响应写拒绝](../../testing/reports/2026-10/2026-10-19-rn-response-write-reject.md)、[CCC 启用拒绝](../../testing/reports/2026-10/2026-10-19-rn-ccc-enable-reject.md)和 [CCC 关闭拒绝](../../testing/reports/2026-10/2026-10-19-rn-ccc-disable-reject.md)各有独立候选。[旧通知观测候选](../../testing/reports/2026-10/2026-10-19-nrf-notification-observation.md)当时仅刷写 DK-B，A 只完成构建。Android 的 CCC 关闭拒绝和完整套件通过，iPhone 缺少原订阅的回调和应用交付证据，RecoveryTen 另有停止广播失败。这些结果不适用于新版 `0x23`。

Mac 控制实体 DK，Android 与 iPhone 分别保存应用产物、会话和账本。Mac CoreBluetooth HIL 需要独立会话，不得与手机争用单连接 DK。Linux/BabbleSim 不影响手机 RF 启动。第二个并发 ATT 请求、观测延迟、资源池耗尽、TX 或 HCI 完成缺失或迟到、UART 饱和及期限相等时的裁决，仍须通过真实 ATT 或目标板受控注入逐项验证。编译与模拟结果不能替代实机证据。

历史资料包括[首轮实现](../../testing/reports/2026-10/2026-10-18-nrf-fault-firmware-v2.md)、[机制与策略分离](../../testing/reports/2026-10/2026-10-18-nrf-fault-mechanism-policy.md)、[Linux 环境预检](../../testing/reports/2026-10/2026-10-18-nrf-linux-runtime-preflight.md)、[真实 Central 预检](../../testing/reports/2026-10/2026-10-18-real-central-rf-preflight.md)、[首次刷写失败](../../testing/reports/2026-10/2026-10-18-dk-b-v2-provision-attempt.md)及 [DK-B 恢复和双手机实测](../../testing/reports/2026-10/2026-10-18-v2-dk-b-mobile-full-suite.md)。
