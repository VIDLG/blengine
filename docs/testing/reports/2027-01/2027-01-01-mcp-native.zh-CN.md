# BLEngine 0.6.0 · 真机 MCP 候选 · 2027-01-01

[English](2027-01-01-mcp-native.md) · [简体中文](2027-01-01-mcp-native.zh-CN.md)

macOS arm64 本地 `rc-0.6.0-05`，基于 `06efcb8` 和本轮桌面改动。`ble_*` 命名、启动权限和线协议 v13 以本轮为准，[早先的 CLI](2027-01-01-desktop-cli.zh-CN.md) 保留原记录。不是 GitHub 构建、ABI 冻结或分发签名证明。

| 项目 | SHA-256 |
|---|---|
| 解压后的 `bleng-desktop` | `f56c6af63838aef582beaeb4fdd1b173c7b2bd2b264124efc03e5022507aa054` |
| CLI 归档 | `b6d1470f1cc66740563a60e4224c94bb950f0adb12a9c602748e7b0c7f399122` |
| 六份归档的 `release.json` | `c0c34374239be2fcf7d7a0afb0a0615598e85bae23d9d58753853e2ef0ed3118` |

- 上一候选 `rc-0.6.0-04` 修正初始化失败结算顺序后重建了 Apple 和 Android，Rust 直连 Apple 21 项通过。本轮五份 SDK 归档与其逐字节一致。开发扩展复验[六份已有移动端证据](../2026-12/2026-12-31-0.6.0-candidate.zh-CN.md)，不是重新跑移动端，不增加对 iOS 拒绝关闭订阅后续传的保证。
- `pixi run just verify`：Rust 1,117 项通过、28 项忽略，Dashboard 185，RN/Tauri/Flutter 门面 140/79/80，打包 203，六份快照不变。`test::tools-fixture` 1,104，`desktop::desktop-e2e` 27，`test::offline-stress` 5。先前并行重建 Dashboard 和执行 CLI 测试时嵌入资产短暂缺失，随后串行重建与桌面测试通过。
- `test::agent`：标准版 stdio 七项、开发扩展单测六项、开发版 stdio 八项。锁定的正式构建另通过优化版七个测试。严格新鲜度、完整导出检查、校验和与 83 项安装测试通过。官方 MCP 客户端协商 2025-11-25，验证默认 3 个、仅扫描 5 个、显式 fake 18 个、另开写入 19 个工具的 schema。开发版全部授权后 28 个；离线 conformance 和同请求找回任务通过。
- DSH 0.2.2-rc.2 成功合成四份配置。用内置 MCP 客户端、解压的 CLI 和 Apple 样例，服务取自 DK-A 冻结 Profile。`nrfix gatt` 确认本轮连接后，RSSI、链路信息查询、缓存与发现结果一致、特征与描述符读取、断连、确认关闭均通过，未授予写入和订阅。另开新租约使用默认 Apple 后端，单独同时授权写入与订阅，发现五个特征，验证重复写入找回同一票据、随机字节回读、跨缓存查询的通知、取消订阅与确认关闭。
- 使用此前[同一组 nrfix 输入](../2026-12/2026-12-31-0.6.0-candidate.zh-CN.md)，前后独立检查双板空闲，镜像、Profile、句柄不变，代次 A 320 → 321 → 322，B 4 → 4。未刷写、未调用模型、未运行 Zed 原生界面。
