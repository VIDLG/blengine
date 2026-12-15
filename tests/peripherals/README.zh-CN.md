# BLEngine 测试外设

[English](README.md) · [简体中文](README.zh-CN.md) · [夹具职责划分](../../docs/research/peripheral/peripheral-provider-ownership.zh-CN.md)

当前 RF 测试使用 [nRF52840 Multifunction Fault v2 夹具](nrf52840/README.zh-CN.md)。Mac 协调实体 DK 与运行 React Native、Flutter 或 Tauri 的 Android 手机和 iPhone，也支持 macOS CoreBluetooth Central。夹具仅用于测试，BLEngine 不对外提供 Peripheral API。

## 目录内容

- BLEngine 通过 `pixi.toml` / `pixi.lock` 直接安装打包交付的 `nrftest` Python wheel（`nrftest.btp.*`、`nrftest.fixture.*`、`nrftest.resources`、`nrftest.testing`、`nrftest.resource_lease`、`nrftest.profile`），不会把外部 `nrftest` 源码目录加入 `sys.path`。
- [Profiles](nrf52840/firmware/profiles/) 和 [contracts](nrf52840/firmware/contracts/) 保存冻结的 A/B 输入。每次实机会话都要重新核验已装镜像。
- BLEngine 的 [DirectFixture 子类](nrf52840/direct_fixture.py)负责场景文件交接。BLEngine 协调测试宿主并核验 [RF 证据](../../tools/rf/evidence.py)。[回归测试](nrf52840/tests/)无需硬件。通用 BTP/故障仿真器与合成夹具资源已迁至 `nrftest.testing`，本地[辅助目录](nrf52840/support/)仅保留 BLEngine 场景辅助。

`nrftest`（`src/nrftest/`、`firmware/`、`profiles/`）是纯 Python 直连 BTP 驱动、协议编解码、原生物理锁、A/B 声明和已装镜像身份绑定的唯一来源（AutoPTS 与 `socat` 已退役）。禁止在已租用的 DK 上另开传输通道。

## 更新 `nrftest` 依赖包

在 `nrftest` 根目录运行全量校验并构建 wheel：

```text
pixi run --frozen just verify dist-check
```

随后在 BLEngine 中更新 `pixi.toml` 的 `nrftest` wheel 依赖并执行 `pixi install`，再运行 `pixi run just peripheral::profiles-check`，逐字节比对本地冻结的 profile、契约与包内副本，并检查槽位身份隔离和 GATT 语义。这些检查不会刷写或复位开发板。

[v1 声明](nrf52840/firmware/images/README.zh-CN.md)以及已退役的 Android Peripheral、BLESS 和 QEMU [测试报告](../../docs/testing/reports/README.zh-CN.md)仅供历史查证。
