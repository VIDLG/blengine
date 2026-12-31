# 2026-12-31 · React Strict DOM 工作台与 nrfix DK 候选实机验证

[English](2026-12-31-workbench-rf.md) · [简体中文](2026-12-31-workbench-rf.zh-CN.md) · [制品与会话摘要](2026-12-31-workbench-rf.json)

## 核验范围

BLEngine 0.5.3 基于 `8e79165`、nrfix 0.3.1 基于 `72d72c4`，均包含未提交改动，**不是已发布二进制**。环境：macOS 27.2.1、Xcode 27.2、一台 USB Android API 36 arm64 手机、一台有线 iOS 27.2.1 iPhone、两块已配置的 nRF52840 DK。未操作嗅探器、切换手机蓝牙或执行系统中断实验。结果只证明本轮候选的 RF 行为，不是 ABI 冻结、宿主门禁或发布批准。

本机私有运行目录为 `.work/rf-live-20261231-01/`。[索引](2026-12-31-workbench-rf.json)记录每个完整批次的 APK 或签名 App 文件树、`session.json` 的 SHA-256。移动矩阵结束后的源码清单摘要为 `eecbc471821b7522f8e9a9adf90d5f12db3bc6a9c5a7feaf97c13759345b5d3b`。补强直连测试前后，清单中只有 Apple RF 测试文件变化。设备原始标识、签名应用和私有日志不随报告发布。

| 输入 | SHA-256 |
|---|---|
| nrfix Release CLI | `91b9078b950dc524aaf5dd56caf8c3deaaf248e78e3e3cdfb346e5f88b835c4c` |
| SWD worker | `d4776e253f749cc150d2f5faef2527f4872cf8346ffa0300406bcd20ba399956` |
| DK 源码快照 | `13d0f317667f8dd2fa3460c6a1c3a37a9881f9d0cfaabd8a364a3ceb3c602486` |
| A manifest | `52fd6b7332eef1e9ba9693f91d5c665e8bdc6beea568ac0dcfdbd9ce674a6925` |
| B manifest | `1b045ba10f873f2082947aa7fd62073f666a6c8aa8411a3e2faf2d502e3102c1` |
| A 实读镜像 | `69fe8e0a34223ebc969bcdb059851ec0e685216257217da6a70cfea329046e45` |
| B 实读镜像 | `b34443efcb134499ca14e87e1f8b4b31edf610ce9ddef699afa46305ee6e4ae3` |

## 执行与结果

原镜像与[12 月 25 日候选](2026-12-25-0.5.3-release-rf.zh-CN.md)逐板匹配。A/B 分别按冻结 Profile 双构建，确认 ELF 与 BIN 逐字节一致后，在新物理租约下用 `nrfix flash` 串行刷写。每块整段读回 181,320 字节，重启后在线证明、每板 10 项动态句柄和 `pixi run just peripheral::nrf52840-multi-readiness` 均通过。未替换原有审核 wheel。

固定 CLI 及两板 manifest 摘要，执行 `pixi run just rf::rust-apple hardware_apple_`，[增强两个既有场景](../../../../tests/rf-rust/tests/apple_hardware.rs)前后各 **21/21**。补测验证了已捕获的读请求 Abort 后收到 ATT `0x0E`、同链路下一读成功；两个延迟无响应写中，200 ms 的后提交项先完成，两项都不早于板端时钟下界，1200 ms 的值最终读回。不是延迟精度承诺。增强后测试源码 SHA-256：`e49e3b561d50371a72b7c2929600b3f81737e9f7bde6c8cf30c5d22e3dc7ad0c`。

各行执行 `pixi run just rf::sequence SURFACE PLATFORM --tier full` 及[受管准入参数](../../mobile-scene-lanes.zh-CN.md)，使用 DK-A、独立手机租约和新输出目录。秒数是批次命令单调时钟耗时，不含后续复验。Android RN、Flutter 使用 R8 Release，Tauri 使用工作台 Debug；iOS 三端均为开发签名 Release。Android 普通 shell 安装，root 仅授权测试宿主权限和 IPC。iOS 安装前在租约内核对指定测试宿主的 bundle 和安装目录，不按进程名单独判断。

| 批次 | 封存 | 秒 | DK-A 代次 | 拒绝关闭 CCC 后 |
|---|---:|---:|---|---|
| `rn-ios-full-02` | 18/18 | 179.0 | 37 → 55 | 未证实续传 |
| `rn-android-full-03` | 18/18 | 221.2 | 55 → 73 | 收到后续值 |
| `flutter-android-full-01` | 18/18 | 219.2 | 73 → 91 | 收到后续值 |
| `tauri-android-full-01` | 18/18 | 222.5 | 91 → 109 | 收到后续值 |
| `flutter-ios-full-01` | 18/18 | 176.0 | 109 → 127 | 未证实续传 |
| `tauri-ios-full-01` | 18/18 | 182.0 | 127 → 145 | 未证实续传 |

六次手机会话均释放且清理错误为空。逐次执行 `pixi run just rf::verify DIR` 独立复验，得到 108 个不同的子运行，顺序均符合完整档。[CCC 探针](../../../../tools/rf/observations/subscriptions.py)允许如实返回 `unverified`，**iOS 拒绝关闭通知后，原订阅继续收值仍未获证实**。最终两块板均为空闲，镜像、Profile 与句柄未漂移，代次为 A=166、B=2。

## 保留的失败

- `rn-android-full-01` 在 15 个子场景封存后失败。这 15 个子场景均能单独复验。第 16 项 `ccc-disable-reject` 的六个 App 阶段通过，但夹具 CLI 在 `finished` 后、最终 Inspection 返回前报 `operation deadline reached`。手机正常释放，整批未封存。单场景 `rn-android-ccc-disable-02` 收到 `Busy`。非持续广播退回 Idle 仍可保有 owner，超时具体发生在哪个 RPC 尚不确定。未强制复位、接管、放宽超时或拼接证据；等原 300 秒租约窗口结束后再运行。
- `rn-ios-full-01` 在安装前识别到旧测试宿主，拒绝接管并释放租约。新批次使用 `--release-before-install`，只释放明确识别的测试宿主；同名但安装目录不同的进程不在目标范围内。

## MCP 复核

官方 Python MCP 客户端通过六个授权别名调用[本机 stdio 适配器](../../../../tools/agent/README.zh-CN.md)。`lab_verify_evidence` 复核六份真实会话，`lab_compare_runs` 确认 RN 两个目标不同、场景顺序相同。`hostGate` 保持 `not_assessed`。本机诊断：初始化加发现一次 272.9 ms，`lab_list_scenes` 20 次中位数 1.04 ms，冷进程复验 RN Android 5 次中位数 158.3 ms。未调用 DSH 模型服务，未对照测试 Rust MCP。
