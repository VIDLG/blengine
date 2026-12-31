# BLEngine 0.6.0 · 桌面 CLI 归档候选 · 2027-01-01

[English](2027-01-01-desktop-cli.md) · [简体中文](2027-01-01-desktop-cli.zh-CN.md)

基于 `ba56e2b` 的本地 `rc-0.6.0-03`，**不是** GitHub 构建。新增第六份归档 `bleng-desktop-0.6.0-macos-arm64.tar.gz`（SHA-256 `410642019400c6d8becc5af0fa592e1bd8a7b668797810db80c111648113d8a0`），包含唯一可执行程序（SHA-256 `4bb0aece6e8b7a0036300e880443f2358b8b3c5f447fbc2a588e1f385aa34009`）、许可证、说明与清单。未做分发签名或公证。五份 SDK 由[上一候选](../2026-12/2026-12-31-0.6.0-candidate.zh-CN.md)重新导出，摘要一致。`tools.packaging.dist verify --complete`、全部校验和及 83 项发布冒烟通过。Cargo 集成测试可能重新链接二进制，因此用 `BLENG_TEST_CLI` 指向解压后的程序完成优化版 stdio 测试，六项均通过。

- 离线：DeepSeek Harness 自带 MCP 客户端 0.2.2-rc.2 通过 fake 样例完成扫描、连接、等待、发现、读取（`aGVsbG8=`）、断开与关闭，客户端返回 `closeConfirmed`。三份 DSH 配置成功合成，不使用模型或凭证。Zed 仅校验配置，未操作 Agent 界面。Rust 示例成功查询独立 fake daemon（契约 9）。仅开发构建的 `lab` 通过六个单测、七个 stdio 测试。
- 实机：Apple Silicon 上使用官方 MCP 客户端在空 PATH 下启动解压程序，指定 `--backend apple`、冻结的 DK-A 服务，单独授权写入。MCP 2025-11-25，14 对 schema；扫描唯一命中，由锁定摘要的 `nrfix gatt` 持有者确认实际连接，发现五个特征。重复提交写入得到相同票据。应答写、随机字节回读、通知载荷、取消订阅、断连及确认关闭均通过。夹具正常回收。独立前后检查确认双板空闲，镜像、Profile、句柄不变，代次 A 296 → 297，B 3 → 3。未刷写或复位。
- 边界：本轮验证 CLI 和已授权的 DK-A 路径，不代表重新运行移动矩阵、执行模型推理、冻结 ABI 或验证未来 CI 二进制的身份。
