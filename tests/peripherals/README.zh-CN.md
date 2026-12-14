# BLEngine 测试外设

[English](README.md) · [简体中文](README.zh-CN.md) · [夹具职责划分](../../docs/research/peripheral/peripheral-provider-ownership.zh-CN.md)

当前 RF 测试使用 [nRF52840 Multifunction Fault v2 夹具](nrf52840/README.zh-CN.md)。Mac 协调实体 DK 与运行 React Native、Flutter 或 Tauri 的 Android 手机和 iPhone，也支持 macOS CoreBluetooth Central。夹具仅用于测试，BLEngine 不对外提供 Peripheral API。

## 目录内容

- [测试加载器](__init__.py)拒绝符号链接，先用 [SHA-256 摘要](nrftest-fixture.zip.sha256)核验 [ZIP](nrftest-fixture.zip)，再通过 `tests.peripherals.nrftest_fixture` 加载。`nrftest` 源码目录不会加入 `sys.path`。
- [Profiles](nrf52840/firmware/profiles/) 和 [contracts](nrf52840/firmware/contracts/) 保存冻结的 A/B 输入。每次实机会话都要重新核验已装镜像。
- BLEngine 的 [DirectFixture 子类](nrf52840/direct_fixture.py)负责场景文件交接。BLEngine 协调测试宿主并核验 [RF 证据](../../tools/rf/evidence.py)。[回归测试](nrf52840/tests/)无需硬件，[辅助目录](nrf52840/support/)存放合成夹具和模拟器。

`nrftest/host/nrftest_fixture/` 是纯 Python 直连 BTP 驱动、协议编解码、原生物理锁、A/B 声明和已装镜像身份绑定的唯一来源（AutoPTS 与 `socat` 已退役）。禁止在已租用的 DK 上另开传输通道。

## 更新测试包

在 `nrftest` 根目录执行以下命令。两条命令都必须把 `<zip>` 替换为 BLEngine 中 `tests/peripherals/nrftest-fixture.zip` 的路径。导出会同时更新 ZIP 和摘要。只读校验时仅执行第二条命令。

```text
pixi run --frozen --no-install just fixture-runtime-export <zip>
pixi run --frozen --no-install just fixture-runtime-check <zip>
```

在 BLEngine 根目录执行 `pixi run just peripheral::profiles-check`，逐字节比对本地冻结的 profile、契约与包内副本，并检查槽位身份隔离和 GATT 语义。这些检查不会刷写或复位开发板。

[v1 声明](nrf52840/firmware/images/README.zh-CN.md)以及已退役的 Android Peripheral、BLESS 和 QEMU [测试报告](../../docs/testing/reports/README.zh-CN.md)仅供历史查证。
