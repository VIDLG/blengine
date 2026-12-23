# 外设夹具的职责划分

[English](peripheral-provider-ownership.md) · [夹具指南](../../../tests/peripherals/nrf52840/README.zh-CN.md) · [架构计划](../../../.plan/PLAN.md)

## 改动放在哪里

| 源码位置 | 职责 |
|---|---|
| `nrfix/crates/nrfix-protocol`（`#![no_std]`、`#![forbid(unsafe_code)]`） | 唯一规范全双工 COBS + IEEE CRC-32 帧协议、`Request` / `Response` / `Event` 模式、`BoardCaps`、`ImageAttestation` 与动态 `ProfileHandles`。 |
| `nrfix/embedded/nrfix-board` 与 `nrfix/embedded/nrfix-dk` | 纯 Rust `#![no_std]` 板端状态机（`FixtureController`）与 Embassy + TrouBLE + `nrf-sdc` nRF52840 DK 固件（多连接隔离、ATT 读/写/CCC 故障规则、动态 GATT 变更、突发流、动态广播、LE 1M/2M PHY 与连接参数控制）。 |
| `nrfix/crates/nrfix` 与 `nrfix/crates/nrfix-probe` | 原生 Rust SDK（`FixtureClient`、`Session`）、顶层 CLI（`nrfix {ping, inspect, gatt, flash, verify-image, project-profile, dk inventory}`）、跨进程物理锁（`~/.cache/nrfix/resource-locks/`）与 `probe-rs` SWD 探针。 |
| `nrfix/bindings/python` | 唯一 `nrfix` Python 分发包（`cp312-abi3` PyO3 wheel，零第三方 Python 依赖）：`project_profile`、`load_profile`、`canonical_identity`、`dk_inventory`、`ping`、`inspect`、`VerifiedImage` 与 `DeviceLease`。 |
| BLEngine 的 [Layer 1 Rust RF 框架](../../../tests/rf-rust/)、[测试外设](../../../tests/peripherals/)、[RF 工具](../../../tools/rf/)、[场景](../../../tests/scenes/)和[测试宿主](../../../tests/consumers/) | 在 `tests/peripherals/wheels/<sha256>/`（`pixi.toml` / `pixi.lock`）按 SHA-256 固定受审 PyO3 `nrfix` wheel，冻结 A/B Profile 输入，编排 Central 动作并封存/复验 RF 证据。 |

旧版 Zephyr 工具链、BTP、AutoPTS、`socat`、纯 Python `nrfix/src/nrfix/`、`nrfix-fault`、`nrfix-update` 与 PCA10059 受管夹具路径均已彻底退役。

## 每块板只有一把物理锁和一条传输通道

所有原生 Rust CLI（`nrfix`）与 PyO3（`DeviceLease`）调用方共享同一物理锁目录（`~/.cache/nrfix/resource-locks/`），按规范化的 J-Link / nRF USB 序列号互斥。设备被占用或身份不符时在打开串口前立即失败退出。禁止在已租用的 DK 上另开第二条传输通道或接管归属不明的连接。

- **Layer 1（纯 Rust 直连 RF，`tests/rf-rust`）**：进程内直接驱动 `bleng::Bleng` 对接 `FakeBackend`（18 个离线契约场景）及真实 macOS CoreBluetooth + DK-A/DK-B（`just rf::rust-apple`，21 个实机射频场景），通过 `nrfix gatt` 与板端宣告的 `ProfileHandles` 动态解析全部 10 个特征/CCCD/描述符句柄（零硬编码）。
- **Layer 2（Python 跨平台集成编排，`tools/rf/` + `tools/desktop/`）**：通过统一单轨 `NrfixGattController`（`tests/peripherals/nrf52840/nrfix_controller.py`）和 `fixture_profile.py` 经由 `nrfix gatt` + `nrfix inspect` 驱动移动端测试宿主（iOS / Android 上的 RN、Flutter、Tauri）及薄桌面 UI 冒烟，写出 v2 封存 `bundle.json` / `session.json` 并由 `python -m tools.rf.evidence` 离线验签。

## 刷新与校验测试依赖

在 `nrfix` 修改源码后，从 `nrfix` 根目录执行校验并构建受审 PyO3 wheel：

```sh
pixi run just verify
pixi run just python-native-check <MATURIN_PATH> <DK_ARTIFACT_DIR> <MANIFEST_PIN>
```

按照[测试依赖更新流程](../../../tests/peripherals/README.zh-CN.md)，BLEngine 将受审 wheel 按 SHA-256 固定在 `tests/peripherals/wheels/<sha256>/`。安装前执行 `python -m tools.fixture_runtime` 校验字节，安装后运行 `pixi run just peripheral::profiles-check` 核对已安装 PyO3 绑定及冻结的 A/B Profile（`tools/rf/check_profiles.py`）。生产发布包不依赖任何测试夹具。

执行 `pixi run just test::tools-fixture`（或 `pixi run just peripheral::nrf52840-test`）可直接针对已固定 wheel 运行[外设控制器、盘点、就绪与槽位测试](../../../tests/peripherals/nrf52840/tests/)，无需相邻源码检出或 `sys.path` 钩子。

## 固件与实机证据

`embedded/nrfix-dk` 在 `nrfix` 仓库内通过 `pixi run just firmware-build-dk` 离线可复现构建，产出绑定 `image_sha256` / `profile_sha256` 的受审清单供 `dk_a`（`RF-Test-A`，`fd600000-0000-4000-8000-000000000000`）与 `dk_b`（`RF-Test-B`，`fd700000-0000-4000-8000-000000000000`）使用。

后续发布构建须使用已固定版本的干净源码。刷写指定 DK 须明确授权并取得新租约（`nrfix flash`）。常规检查与 RF 运行绝不刷写或复位开发板；每轮真机 RF 前后均执行 `nrfix inspect` 空闲证明（`mode == 0`、`active_connections == 0`、`active_fault_rules == 0`）。

[早期独立化提案](nrf52840-provider-independence.md) · [实测证据](../../testing/reports/README.zh-CN.md)
