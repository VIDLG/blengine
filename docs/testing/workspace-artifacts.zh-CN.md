# 本地生成产物保留与清理策略（`.work/`）

[English](workspace-artifacts.md) · [简体中文](workspace-artifacts.zh-CN.md)

BLEngine 将本地编译缓存、预编译原生过渡包与真机射频证据包统一存放在已加入 `.gitignore` 的 `.work/` 目录下，并由 [`tools/clean_work.py`](../../tools/clean_work.py) 中的单一声明式策略表（`POLICY` 与 `ACTIVE_WORK_DIRS`）集中治理。日常 `build`、`test`、RF 与打包命令**绝不自动清理 `.work/`**，确保任何一次失败的真机运行现场与日志都能完整保留供事后排查。

```mermaid
flowchart TD
    Entry[".work/ 子目录"] --> Cited{"被测试报告引用?"}
    Cited -->|"是"| Keep["默认受保护不清理"]
    Cited -->|"否"| Kind{"clean_work.py 策略"}
    Kind -->|"run-window"| Win["保留最新 N 次运行"]
    Kind -->|"retired whole"| Ret["整目录清理退役产物"]
    Kind -->|"活跃构建缓存"| Cache["默认保留 (显式开关清理)"]
    Kind -->|"未登记孤儿目录"| Orph["dev::work-audit 告警提示"]
```

## 活跃根目录与保留策略

| 路径位置 | 存放内容 | 保留与清理规则 |
|---|---|---|
| `.work/{rn-managed,flutter-android-managed,flutter-ios-managed,android-native-sequence,ios-native-sequence,...}/*` | 封存的真机 RF 单场景与序列证据目录 | `run-window`：每个通道默认保留最新 `1` 次运行（可通过 `--keep-runs` 调整），且凡被仓库 Markdown 报告引用的运行目录永久受保护 |
| `.work/staged/{android-bleng-maven,apple-bleng}` | 本地预编译 Android AAR 与 Apple SwiftPM XCFramework 过渡产物 | 活跃构建输入缓存，默认 `dev::work-clean` 不删除 |
| `.work/{ubrn-port,uniffi-dart-port}` | 锁定的 `VIDLG/uniffi-bindgen-react-native` 与 `VIDLG/uniffi-dart` 生成器二进制 | 维护者工具链缓存，默认 `dev::work-clean` 保留 |
| `.work/cargo-target` | Rust 编译目标缓存（含 `apple`、`tauri-apple` 等专用隔离目录） | 重建成本高，默认保留；仅在显式传 `--include-cargo-target` 时清理 |
| `.work/logs` | 静默构建与测试包装器（`run_quiet.py`）输出的详细日志 | 默认保留；可通过 `--include-logs` 显式清理 |
| `tests/consumers/react-native-bleng/{node_modules,ios/Pods,ios/build,android/app/build}` | 正式 RN 消费者的依赖树与原生构建产物 | 默认保留；可通过 `--include-formal-host-generated` 显式清理 |
| `.pixi/` | Pixi 虚拟环境与包缓存 | 完全由 `pixi clean` 独立管理，`clean_work.py` 绝不触碰 |

## 常用审计与清理命令

```sh
pixi run just dev::work-audit                                        # 审计 .work/ 活跃白名单目录占用，并列出所有未登记的孤儿目录
pixi run just dev::work-report                                       # 只读预演：列出可回收路径与磁盘体积，不执行任何删除
pixi run just dev::work-clean                                        # 清理超出保留窗口的旧运行目录（保留最新 1 次 + 报告引用项）与已退役目录
pixi run just dev::work-clean --include-orphans                      # 在默认清理基础上额外清理未在白名单登记的顶层孤儿目录/文件
pixi run just dev::work-clean --include-archive-local --include-cargo-target  # 全量深度清理（额外删除 .work/archive-local 与 .work/cargo-target 编译缓存）
```
