# `tools/tests/` — 零硬件宿主工具链回归测试套件

[English](README.md) · [简体中文](README.zh-CN.md)

`tools/tests/` 是全仓所有无硬件 Python 工具链测试的**唯一发现根目录**，其子目录结构与 `tools/` 一一镜像对应：

- 根目录（`test_clean_work.py`、`test_layering.py`、`test_layout.py`、`test_loc.py`、`test_naming.py`）：校验 Cargo 分层依赖边、`tools/` 无环分层、`.work/` 清理策略、源码行数统计与引擎词汇/命名守卫；
- `abi/`：6 份 API 快照校验、RN / Tauri / Flutter 三端方法与错误码对齐、人可读冻结清单与冻结闭环检查；
- `desktop/`：前端构建指纹印章、macOS `.app` 包结构与图标校验；
- `io/`：有界子进程日志捕获、超时进程树终止与安静进度运行器；
- `packaging/`：`dist/` 打包产物完整性、全仓 `VERSION` 与 `MIT` 许可证一致性、Android AAR 与 Apple XCFramework 校验；
- `platform/android/` 与 `platform/ios/`：ADB / CoreDevice 驱动、设备独占租约、权限对账、R8 DEX 混淆接缝审计与 iOS 状态恢复规则；
- `rf/`：统一移动端（`rn` / `tauri` / `flutter`）射频运行器、CLI、封存证据包校验、动作账本、工作台控件 ID 对齐与外设配置校验；
- `scenes/`：跨语言 `handoffs.json` / `receipts.json` 词表一致性、场景能力目录与计划 Schema；
- `react_native/` 与 `tauri/`：框架专属构建、SwiftPM 消费者构建与拓扑校验、TypeDoc/API 文档同步与配方连通性校验；
- `observed/`：**真机观测回归集**——专门使用物理设备真实返回过的历史原始报文作为测试输入（强制以 `test_regression_*` 命名并附带日期出处注释，由 `observed/test_population.py` 守卫）；
- `support/`：仅供测试引用的共享假对象与测试夹具（严禁被生产工具模块导入）。

## 运行方式

```sh
pixi run just test::tools          # 使用 pytest -n auto 并行运行全部工具链测试
pixi run just test::tools-fixture  # 使用 unittest discover 联合运行 tools/tests 与 nRF52840 协议测试
```

按改动范围二选一。联合入口已经包含全部宿主工具测试。外设夹具含名为 `test_*` 的辅助函数，联合入口用 `unittest` 发现用例，避免 pytest 误收集。运行时为进程设置有限的等待时间，超时后根据日志排查卡住的用例。

每次执行默认显示摘要和 `.work/logs/` 下的独立日志路径。失败时保留进程退出码和简短的错误片段。需要实时输出时设置 `BLENG_VERBOSE=true`。

```sh
pixi run just test::tools android_
pixi run just test::tools lifecycle
pixi run just test::tools regression_
pixi run just test::tools 'candidate or deadline'
BLENG_VERBOSE=true pixi run just test::tools lifecycle
```

定向入口共用 `tools/tests` 发现根和 pytest `-k` 筛选语义，覆盖范围可能重叠，不能累加统计。未选中用例时返回退出码 5。[发现检查](test_discovery.py)验证测试入口可达、筛选范围一致和综合检查中 ABI 用例只执行一次。
