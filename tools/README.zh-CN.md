# `tools/` — 无环分层宿主工具链、ABI 守卫、打包与真机 RF 编排

[English](README.md) · [简体中文](README.zh-CN.md)

本目录存放由 `just` 配方（`pixi run just ...`）调用的 Python、Node 与 Shell 维护者工具链，负责构建编排、跨端 API/ABI 机械对齐校验、`dist/` 产物打包审计、真机独占租约管理以及统一的移动端真机射频（RF）场景运行器——**自身绝不充当第二套蓝牙后端或生产运行时**。

## 无环分层依赖架构（DAG）

`tools/tests/test_layout.py` 对 `tools/` 下所有子包的 `import` 关系执行静态 AST 审计，强制保持严格的有向无环分层，并禁止任何生产工具模块导入测试桩（`support/`）：

```mermaid
flowchart TD
    Top["RN 与 Tauri 移动编排"] --> Mid["rf / packaging"]

    Mid --> Base["scenes / platform / abi"]
    Base --> IO["io"]
```

| 子目录 / 脚本 | 核心职责 |
|---|---|
| `tools/io/` | 原子 JSON 读写、目录 SHA-256 快照（`evidence_io.py`）、受控子进程超时与树级回收（`host_command.py`）及安静进度日志包装器（`run_quiet.py`）。 |
| `tools/scenes/` | 跨语言协调动作与回执规范加载器、18 场景能力目录（`catalog.py`）及静态场景计划 Schema 校验（`plan_schema.py`）。 |
| `tools/platform/{android,ios}/` | ADB / Android SDK 与 CoreDevice / Xcode 驱动、物理手机独占射频租约、R8 混淆 DEX 接缝审计（`minified_seam.py`）、候选包进程身份绑定及宿主↔App 原子文件 IPC（`app_ipc.py`）。 |
| `tools/abi/` | 6 份公共 API 快照校验（`snapshots.py`）、RN / Tauri / Flutter 三端方法面与错误码机械对齐（`parity.py`）、人可读冻结清单生成（`freeze_inventory.py`）、冻结闭环检查器（`closed_loop.py`）及官方平台文档抓取（`platform_docs.py`）。 |
| `tools/desktop/` | 前端构建产物内容指纹印章（`assets.py`）、macOS `.app` 包结构校验（`bundle.py`）与窗口图标一致性检查（`icon.py`）。 |
| `tools/rf/` | **统一移动真机单轨 RF 场景内核**（`python -m tools.rf {scene,sequence,probe} --surface {rn,tauri,flutter} --platform {android,ios}`）：覆盖全部 18 个托管场景计划生成（`plans.py`）、进程内文件 IPC 驱动（`inproc_driver.py`）、nRF52840 抓包辅助与离线 v2 封存证据链校验（`evidence.py`）。 |
| `tools/rf/observations/` | 各场景的纯事实推导、动作账本与轨迹校验。执行仍归原 driver，观察模块不启动外部工具。 |
| [`tools/rf/desktop_catalog.py`](rf/desktop_catalog.py) | 为[启用实验室特性的 CLI](../apps/bleng-cli/README.zh-CN.md#实验室工具仅限显式启用的源码构建)生成内嵌场景及角色清单。标准构建不含实验室参数。可选的开发环境复验调用 `tools.rf.evidence --summary-json`，不另起 Python MCP。 |
| `tools/packaging/` | 本地可交付包构建与新鲜度/洁净度校验（`dist/` 下的 npm tarball、Flutter `pub` 包、`dev.blengine:bleng` Maven 仓库、`BlengFfi` SwiftPM 目录树、macOS arm64 CLI 及 GitHub Release 清单）。 |
| [`tools/react_native/`](react_native/README.zh-CN.md) | React Native 专用 SwiftPM 暂存与构建驱动、Autolinking 缓存清理、Quickstart Babel/React Compiler 验证与 Android 引擎热重载测试驱动。 |
| `tools/tauri_mobile/` | Tauri Android / iOS 移动端启动校验与场景运行器。 |
| [`tools/ubrn/`](ubrn/README.zh-CN.md) | 锁定版 `VIDLG/uniffi-bindgen-react-native`（`0.32.2-vidlg.1`）构建脚本与上游分支同步规范。 |
| [`tools/uniffi-dart/`](uniffi-dart/README.zh-CN.md) | 锁定版 `VIDLG/uniffi-dart`（`0.32.2-vidlg.1`）构建脚本与上游同步规范（驱动 `flutter_bleng` 绑定生成）。 |
| [`tools/tests/`](tests/README.zh-CN.md) | 零硬件依赖的 Python 工具链全量回归测试套件（`pixi run just test::tools`，含基于真机历史报文提取的 `observed/` 回归集）。 |
| `clean_work.py`、`loc.py`、`local_config.py`、`check_mermaid.mjs` | `.work/` 窗口化保留与孤儿目录审计（`just dev::work-audit`）、发布源码行数统计（`just loc`）、本地配置 `blengine.local.toml` 读取（`just dev::toolchain-paths`）及 Markdown Mermaid 语法校验（`just docs-check-mermaid`）。 |
