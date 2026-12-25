# 物理 RF 测试外设（`tests/peripherals/`）

[English](README.md) · [简体中文](README.zh-CN.md) · [测试总览](../README.zh-CN.md)

`nrfix` 是纯 Rust 单轨 BLE 测试夹具平台（COBS + CRC-32 全双工协议、Embassy/TrouBLE DK 固件、跨进程物理租约锁、原生 Rust CLI/SDK、`probe-rs` SWD 刷写/核验进程及唯一 PyO3 `abi3` Python 绑定）。BLEngine 仅负责测试宿主、场景握手、冻结 Profile 快照与封存证据链。

## 目录结构与职责

- **[`nrf52840/firmware/profiles/`](nrf52840/firmware/profiles/)**：冻结的 A/B Multifunction v2 Profile（`multifunction-rf-v2-{a,b}.json`）。每次实机会话通过 `nrfix inspect` / `nrfix gatt` 实时核验板端固件与 Profile 摘要。
- **[`nrf52840/nrfix_controller.py`](nrf52840/nrfix_controller.py)**：第二层共用的单轨 `nrfix gatt` 全双工 NDJSON 控制器（`NrfixGattController` / `NativeGattOwner`），统一服务桌面、Tauri 与移动端 RF 编排。
- **[`nrf52840/fixture_profile.py`](nrf52840/fixture_profile.py)**：Profile 加载器，优先调用纯 Rust PyO3 `nrfix.load_profile`，未安装时严格回退到冻结 JSON 解析。
- **[`nrf52840/slot_config.py`](nrf52840/slot_config.py)**、**[`nrf52840/device_config.py`](nrf52840/device_config.py)**、**[`nrf52840/inventory.py`](nrf52840/inventory.py)**、**[`nrf52840/native_readiness.py`](nrf52840/native_readiness.py)**：本机 `dk_a` / `dk_b` 配置解析（`blengine.local.toml`）、基于 `nrfix._native.dk_inventory()` 的 USB 盘点以及双板 `nrfix inspect` 就绪检查。
- **[`wheels/<sha256>/`](wheels/)**：受审并按内容寻址固定的纯 Rust PyO3 `abi3` `nrfix` wheel，在 `pixi.toml` 中钉死路径。禁止链接相邻源码检出或就地修改 wheel。

## 运行时准入与 Wheel 更新流程

每次运行 `python -m tools.rf` 与 `python -m tools.rf.evidence` 均应使用全新进程。在导入 `nrfix` 之前，[`tools/fixture_runtime.py`](../../tools/fixture_runtime.py)（`rf_runtime()`）会拒绝预先加载的 `nrfix` / `nrftest` 模块，校验 wheel SHA-256 与原生二进制头（macOS 下为 Mach-O 架构校验），逐字节比对已安装文件，并在整条命令期间隔离字节码缓存。

所有调用方共享同一物理锁根目录（`~/.cache/nrfix/resource-locks/`），按规范 J-Link / nRF 序号互斥。设备被占用或身份不匹配时在打开串口前失败即闭环；禁止在已租用 DK 上并发开启第二条传输，也不要认领未知 peer。详见[外设夹具的职责划分](../../docs/research/peripheral/peripheral-provider-ownership.zh-CN.md)。

更新固定的 `nrfix` wheel 时按以下步骤执行：

1. 将受审 wheel 复制到 `tests/peripherals/wheels/<小写sha256>/`。
2. 更新 `pixi.toml` 中对应目标平台的 wheel 路径（同版本重编也必须更新）。
3. 执行校验流程：

```sh
python3 -m tools.fixture_runtime
pixi lock
pixi install --locked
pixi run just peripheral::profiles-check
pixi run just peripheral::nrf52840-test
```

## 使用 Rust CLI 的受管场景

- **第一层（直连 Rust RF）**：`pixi run just rf::rust`（18 个 `FakeBackend` 离线场景）与 `pixi run just rf::rust-apple`（21 个 macOS CoreBluetooth + nRF52840 DK-A/DK-B 真机场景，自动从 `blengine.local.toml` 读取 `dk_a` / `dk_b`）。
- **第二层（移动端 RF）**：`pixi run just rf::{scene,sequence} <rn|flutter|tauri> <ios|android> ...`（封装 `python -m tools.rf {scene,sequence} --fixture-backend native`，详见 [`docs/testing/mobile-scene-lanes.zh-CN.md`](../../docs/testing/mobile-scene-lanes.zh-CN.md)）。
- **离线证据复验**：`pixi run just rf::verify <scene_or_session_dir>`（`python -m tools.rf.evidence`）。
