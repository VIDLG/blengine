# `nrfix gatt` 合同快照 v1

[English](README.md) · [简体中文](README.zh-CN.md) · [外设归属](../README.zh-CN.md)

[NDJSON](nrfix-gatt-v1.ndjson) 和 [SHA-256 固定值](nrfix-gatt-v1.ndjson.sha256) 逐字节来自 `nrfix` 的 `crates/nrfix/tests/contracts/`，只作测试数据。原生宿主通过真实分发路径检查 `SessionCommand` 输入，将同步响应和合成板端事件投影为 `OutEvent` 并序列化。**v1 只标记样本版本**，不是设备协议、wheel 或固件版本。两个夹具运行时都不使用这些文件。

先看 `event`：即使 ACK 还带有 `op`，它也是 stdout。只有 `op` 而没有 `event` 的行才是 stdin。`finished` 后的无标签对象是关闭检查 `Inspection`。第一段正常关闭；第二段发生帧重同步，即使回到空闲也必须拒绝判为干净关闭。固定行序只用于确定性回放，不保证实机 ACK 和异步事件的先后顺序。合成身份、角色和句柄不能用作现场目标或 RF 证据。

## 离线检查

从 BLEngine 仓库根目录执行。两条命令都不需要提供方的源码、已安装的 CLI、设备配置或无线电。

```sh
pixi run --frozen cargo test --locked --offline -p bleng-rf-rust --test nrfix_gatt_contract
pixi run --frozen python -B -m unittest tests.peripherals.nrf52840.tests.test_nrfix_gatt_contract
```

- [Rust](../../rf-rust/tests/nrfix_gatt_contract.rs) 使用 `FixtureCommand` 和 `FixtureEvent` 覆盖全部 15 种命令和 18 种事件。按 JSON 对象整体比较，防止字段被省略、忽略或补默认值，不要求键顺序一致。
- [Python](../nrf52840/tests/test_nrfix_gatt_contract.py) 核验摘要，捕获控制器实际写入的 stdin，每次写入后才投递相应的 stdout 片段。没有 Python 便捷方法的操作只覆盖传输层。两套测试都验证两种关闭检查结果。

## 更新快照

1. 只接收宿主侧已评审的 `.ndjson` 和 `.sha256`。对照上游评审记录核实摘要，不能只看随附的校验文件。不读取相邻源码，不从消费端反向生成样本。
2. 在本目录执行 `shasum -a 256 -c nrfix-gatt-v1.ndjson.sha256`。逐行评审双向消息和关闭检查，保留 UTF-8 原始字节和末尾 LF。不兼容变更另起版本。
3. 运行上面的两项检查。它们也分别由 `pixi run just rf::rust` 和 `pixi run just peripheral::nrf52840-test` 收集。导入不改 wheel、冻结 profile 或历史证据。
