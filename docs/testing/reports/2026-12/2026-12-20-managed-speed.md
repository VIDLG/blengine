# 2026-12-20 三平台受管场景提速实测

本报告记录 RN、Flutter、Tauri 在 iOS 和 Android 上的六个受管宿主如何提速，以及提速后的实际 RF 结果。它不替代各平台发布门禁，也不把快速档当成完整验收。

## 结果

旧基线来自 [`2026-12-20-managed-native.md`](2026-12-20-managed-native.md) 的六个完整 `18` 场景序列：六条命令合计约 **5,149.396 秒（85 分 49 秒）**。旧报告的墙钟由每个输出目录的 macOS birthtime/mtime 推导，因此这里把它作为可比较的历史基线，不冒充单调时钟测量。

### 日常快速档

`--tier quick` 固定执行 `io → disconnect → write-reject`，保留扫描/发现、读写、通知/断链、真实 ATT 拒绝和恢复判据，但不覆盖完整场景目录。六个独立手机会话、18 个场景和 19 个连续边界均通过：

- 运行墙钟：**268.447 秒（4 分 28 秒）**；
- 含每批独立离线复验：**271.611 秒（4 分 32 秒）**；
- 不是 `gate`、`full` 或发布证据，不能替代完整矩阵。

可复验的脱敏索引是 [`2026-12-20-managed-quick.json`](2026-12-20-managed-quick.json)，索引摘要为 `bd3dbb4bb59d75ad34f8027b6173e728c7abbd3c70e1dcc68dbb85562a007988`。

### 完整档

新 `--tier full` 仍执行全部 18 个场景。六个独立会话从第 1083 代连续推进到第 1359 代，108 个场景和 109 个连续边界全部通过；每个平台只安装、启动和释放一次 App 会话。

| 宿主 | 平台 | 场景 | 运行秒数 | 启动代次 → 关闭代次 |
|---|---|---:|---:|---:|
| Flutter | iOS | 18 | 341.592 | 1083 → 1129 |
| Tauri | iOS | 18 | 349.221 | 1129 → 1175 |
| React Native | iOS | 18 | 346.539 | 1175 → 1221 |
| React Native | Android | 18 | 415.279 | 1221 → 1267 |
| Flutter | Android | 18 | 407.911 | 1267 → 1313 |
| Tauri | Android | 18 | 444.797 | 1313 → 1359 |
| **合计** |  | **108** | **2305.339（38 分 25 秒）** |  |

含六次独立离线复验的总耗时为 **2316.321 秒（38 分 36 秒）**。相对旧完整基线，运行墙钟降低 **55.23%**，约 **2.23 倍**加速。快速档的 19.18 倍只反映场景数量减少，不能与完整档混为一谈。

完整索引是 [`2026-12-20-managed-speed.json`](2026-12-20-managed-speed.json)，索引摘要为 `dfa2f5a2d817760885c8743387f6099fe5479402b1f361538d7fa6f38e10019e`。六份 `index.json` 的摘要、App 步骤数量、平台/Surface、镜像、宿主和绑定摘要均由独立复验再次核对。

## 为什么变快

瓶颈不是构建或离线检查，而是每个场景边界的 Flash 回读。旧边界间隔合计 **3081.169 秒**；新运行的诊断阶段合计 `initial-readback + readback = 321.947 秒`，其余时间仍用于真实 App 操作、手机交接、连接、恢复和清理。

1. **SWD 回读使用受审的 32 位批量读取。** `nrfix/spikes/probe-rs/examples/verify_dk.rs` 仍逐页读取完整的 `197,336` 字节并计算 SHA-256，但从逐字节 AP 传输改为 `read_mem_32bit`。只有 `Action::Read` 请求 `2000 kHz`；安装和复位不切换时钟，不支持该时钟时沿用探针默认值，其他配置错误直接失败，不自动重试。
2. **独立绑定替代每轮同启动 Python Apple 参考。** `nrfix dk bind` 只读核对稳定 UART Idle、释放租约后发布本机私有的 `rust-idle-v1` 证明。受管矩阵仍逐场景保留 SWD 边界，绑定只证明设备/启动关联，不能宣称 Apple RF 对照通过。
3. **场景层提供明确的快速档。** `tools/rf/sequence.py` 的 `quick` 是有意选择的开发反馈回路；`smoke`、`gate`、`full` 保持既有语义，`full` 仍包含十轮恢复耐力场景。
4. **已知顺序的 iOS 交接减少无效 receipt 拉取。** `tools/platform/ios/app_ipc.py` 只对声明的 handoff 顺序做预测；未完成交接时按短间隔检查，ACK 后不再额外等待固定 settle 时间。复合后台动作不走该优化，意外请求仍失败。
5. **受管运行新增稀疏阶段计时。** `progress.jsonl` 记录 `staging`、初次回读、手机会话、准入、执行、回读、释放和最终复验；最后的 `event=managed` 才代表整个批次（含释放和验证）结束。它是诊断，不进入封存证据，也不改变判定。

## 失败处理与证据边界

本轮没有把失败尝试拼入成功索引：

- Flutter Android 曾出现 App 的 33 个步骤全部成功、手机已释放，但 Rust `serve-once` 在恢复连接的外设窗口内达到截止时间。随后用原私有 owner witness 做只读 `connected-expiry` 复核，确认外设在租期届满后才进入 Idle；没有复位、接管或自动重发。
- Tauri iOS 曾在 `recovery-ten` 第四轮收到 `rssi=not reported`。这不是可接受的扫描事实，因此整批失败；重新取得新会话后六宿主完整档通过。RSSI 不可用、越界或缺失现在有单测覆盖。

“App receipt 通过”与“外设释放并完成 SWD 边界”是两个独立事实。任何一边失败都不能发布 `index.json`，必须先实读设备，再用新输出目录开始新的会话。

## 复验

完整矩阵只读取本地证据，不访问设备：

```sh
pixi run --locked --no-install python -B -m tools.rf.verify_native_mobile \
  .work/managed-speed-23 \
  --index docs/testing/reports/2026-12/2026-12-20-managed-speed.json \
  --pin dfa2f5a2d817760885c8743387f6099fe5479402b1f361538d7fa6f38e10019e \
  --source .work/dk-native-dual-22/host-a-26 \
  --binary .work/managed-speed-23/nrfix \
  --image .work/dk-native-dual-22/build-a-23 \
  --binding-kind rust-idle-v1 \
  --binding .work/managed-speed-23/a.private \
    ee814844e924caf53a8561ce1dcce5e932ff75e4a97fed3b100e78944d92241a
```

真实设备的完整重跑使用新鲜 Idle 快照和新输出目录。不要把历史快照、旧 `failed.json` 或旧会话目录作为当前状态使用。

## 当前限制

- 新矩阵的 `host_gate_status` 仍为 `pending`，`apple_rf_reference_verified` 为 `false`；它证明了 Rust CLI 受管路径、六个宿主、手机回执和外设边界，不是 ABI freeze 或发布批准。
- `quick` 只适合日常开发反馈。合并前至少跑目标平台的 `gate`，发布候选仍跑六宿主 `full`，并单独执行需要人工系统授权的 bonding、长期长测和平台异常恢复。
- 这次没有切换手机系统蓝牙、撤销系统授权或触发 iOS 后台进程恢复；这些系统级中断仍按现有 Apple 恢复报告单独验收。
