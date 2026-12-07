# 官方平台蓝牙 API 参考快照（`docs/platform-api-reference/`）

[English](README.md) · [简体中文](README.zh-CN.md)

本目录保存由脚本抓取并锁定哈希的各操作系统官方 BLE Central API 文档/源码摘录，作为设计 BLEngine 跨平台统一契约与后端错误映射的第一手事实依据。

> **注意**：此处文件是上游系统 API 的参考快照，**不是** BLEngine 自身的公开 API 定义。BLEngine 的契约定义见 [`.plan/PLAN.md`](../../.plan/PLAN.md)，关于各平台语义差异、信息损益与兼容性取舍的分析见 [`docs/research/platform/platform-abstraction-and-compatibility.md`](../research/platform/platform-abstraction-and-compatibility.md)。

## 更新方式

```sh
pixi run just docs-update
```

`docs-update` 会校验 UTF-8 与内容哈希、原子替换四个平台子目录（`apple/`、`android/`、`windows/`、`bluez/`），并将上游提交号、URL、哈希与拉取时间写入 `sources.lock.json`。四个子目录内的文件均为自动生成，请勿手工修改。

## 版权与来源说明

各快照文件仍受对应上游项目（Apple CoreBluetooth 文档、Google Android SDK 36 源码、Microsoft WinRT 文档、BlueZ D-Bus 文档）原有许可证与商标条款约束，详细出处记录于 `sources.lock.json`，不因存放在本目录而变更为本项目的 MIT 许可证。
