# `tests/peripherals/` — 受控硬件测试外设底座

[English](README.md) · [简体中文](README.zh-CN.md)

本目录存放用于验证 BLEngine Central 协议栈的受控 BLE Peripheral 硬件夹具驱动。它们属于**测试基础设施**，而非 BLEngine 对外提供的外设角色产品 API。

- **当前唯一活跃的射频测试外设：[`nrf52840/`](nrf52840/README.zh-CN.md)**（独立 **nRF52840 Multifunction Fault v2 + BTP** 控制协议）。开发板通过串口 BTP 协议由宿主机 Mac 直接编排广播、发包、挂起读请求、精确拒绝特征/CCCD 写请求以及主动断链，配合真实的 Android / iPhone 手机（运行 React Native、Flutter 或 Tauri 宿主）及 macOS 桌面端完成端到端射频门禁。
- 历史上用过的 Android 外设角色、Linux/BlueZ BLESS 虚拟外设及 QEMU 虚拟机镜像均已退役移除（相关历史实测仍保留在 `docs/testing/reports/` 中供查阅）。
- 在 `nrf52840/` 内部，常规模块为真机外设控制代码，`tests/test_*.py` 为零硬件协议回归测试，`support/` 仅存放供测试引用的合成模拟器（由 `tools/tests/test_layout.py` 强制禁止生产控制代码反向导入 `support/`）。
