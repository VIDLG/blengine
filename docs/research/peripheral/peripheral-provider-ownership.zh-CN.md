# 外设夹具的职责划分

[English](peripheral-provider-ownership.md) · [夹具指南](../../../tests/peripherals/nrf52840/README.zh-CN.md) · [架构计划](../../../.plan/PLAN.md)

## 改动放在哪里

| 源码位置 | 职责 |
|---|---|
| Zephyr 分支的 `tests/bluetooth/tester` 和蓝牙协议栈 | 实现板端命令处理、ATT 故障机制、资源生命周期和 BTP 响应布局。测试覆盖真实分派表。 |
| `nrftest/host/nrftest_fixture/` | 纯 Python 直连 BTP 驱动、协议编解码（含只读通知观测 `QUERY 0x23`）、原生物理锁、统一 15 项能力 A/B 镜像声明、profile 与现行契约的唯一来源，零 AutoPTS、`socat` 及旧版 v1/旧品牌兼容层。 |
| `nrftest/host/nrftest/` | 基于 `nrftest_fixture` 的直连 BTP 宿主 CLI（`attestation`、`notification-observation`、`doctor`、`clean-profile`）、USB 串口选择、J-Link 复位、遥测报告和跨进程租约代理。 |
| `nrftest/tools/` 和 `nrftest/upstream.lock.toml` | 固定源码和工具链版本，负责固件构建、契约导出、授权刷写和调试器恢复。 |
| BLEngine 的[测试外设](../../../tests/peripherals/)、[RF 工具](../../../tools/rf/)、[场景](../../../tests/scenes/)和[测试宿主](../../../tests/consumers/) | 固定测试依赖，冻结 profile、契约与会话请求，协调 Central 动作，核对观测、清理结果和最终证据。 |

## 每块板只有一把物理锁和一条传输通道

直连驱动在夹具进程内获取或核验原生 `DeviceLease`，按规范化的 J-Link 或 nRF USB 序列号加锁。取得锁后重新核对 USB 身份，打开串口前再比对请求中的端口和资源身份。设备被占用或身份不符时，驱动拒绝启动。

驱动在同一条 BTP 会话内完成实时镜像证明、GATT 配置、广播、故障结算、迟到事件排空和清理。BLEngine 的 [DirectFixture 子类](../../../tests/peripherals/nrf52840/direct_fixture.py)只增加测试宿主的场景文件交接。`nrftest` 独立宿主 CLI 同样直接走 `nrftest_fixture` 并共享同一把物理锁（AutoPTS 与 `socat` 已退役）。禁止在已租用的 DK 上另开传输通道或接管归属不明的连接。

## 刷新与校验测试依赖

在 `nrftest/host/nrftest_fixture/` 修改源码，从 `nrftest` 根目录执行命令。两条命令都要求提供 `<zip>`，建议填入 BLEngine 中 `tests/peripherals/nrftest-fixture.zip` 的绝对路径。

```text
pixi run --frozen --no-install just fixture-runtime-export <zip>
pixi run --frozen --no-install just fixture-runtime-check <zip>
```

导出会同时更新 ZIP 和 `nrftest-fixture.zip.sha256`。校验会从 Python 和 JSON 源文件在内存中重建归档，只读比对两个文件。核查现有依赖时单独执行校验命令即可。

在 BLEngine 根目录执行 `pixi run just peripheral::profiles-check`。[检查程序](../../../tools/rf/check_profiles.py)逐字节比对本地冻结的 A/B profile、契约与 ZIP 内副本，还会检查两个槽位的 profile ID、广播名和服务 UUID 各不相同，GATT 语义一致。[测试加载器](../../../tests/peripherals/__init__.py)在导入前核验摘要。发布包不依赖夹具。

配置 `toolchains.nrftest_root` 或 `BLENG_NRFTEST_ROOT` 后，`pixi run just test::tools-fixture` 会运行[跨仓检查](../../../tests/peripherals/nrf52840/tests/test_resource_lease.py)，核对导出内容、USB 别名、锁互斥和构建器对各槽位 profile 的解析。未配置源码目录时跳过这些对照。

## 固件与实机证据

`nrftest/upstream.lock.toml` 仅固定 Zephyr 分支与 Zephyr SDK 1.0.1；AutoPTS 已退役。Zephyr 分支全面使用中性 `FIXTURE` 命名（`CONFIG_BTTESTER_FIXTURE_*`、`btp_fixture_attestation.c`、`FIXTURE_ATTESTATION_SHA256_SLOT_V1`），并在 DK-A 与 DK-B 上统一采用 15 项能力固件：放开 `ARM_WRITE` 变长写入、支持自定义 `RESOLVE(REJECT)` ATT 错误码（`att-reject-error-v1`）、`244` B 故障值上限（`att-fault-value-244`）、`40` s 挂起上限（`att-fault-hold-timeout-40000`）、放宽 GATT 服务器配额并内置通知 TX 观测（`notification-tx-observation-v1`）。

两块板卡冷启动后，`nrftest` 通过基于 `nrftest_fixture` 的直连 BTP 探针 `host-notification-observation` 核对 `GET_LIMITS` 和 `QUERY 0x23` 的启动随机数，确认查询受支持（`supported`）且观测器关闭（`disabled`），查询前后 GAP 和 GATT 均未注册。禁止用 `0x20` 探测或回退。它设置广播策略，发送 `01` 会启用持久广播。

现场 RF 使用 `nrftest/host/nrftest_fixture/firmware/contracts/` 中的 `multifunction-rf-v2-{a,b}.json`。旧版 v1 / 旧品牌契约与 `installed-v2.json` 兼容层均已移除。

后续发布构建须使用已固定版本的干净源码。刷写指定 DK 需要明确授权和新租约，并须在同一租约内通过 BTP 核验已装镜像。常规检查与 RF 测试绝不刷写或复位开发板。

[早期独立化提案](nrf52840-provider-independence.md) · [实测证据](../../testing/reports/README.zh-CN.md)
