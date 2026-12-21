# 2026-12-21 Rust 桌面 native peer-loss 实机证据

本报告记录 Rust 桌面 peer-loss 候选的最新物理证据。它是有范围的 RF 结果，本身不是 Zephyr
退役、发布或 ABI 冻结门禁。

## 范围与拓扑

- Central：Apple CoreBluetooth Rust `bleng-desktop-window`。
- 受管外设：DK-A、DK-B，均运行新的 Rust/Embassy DK 制品。
- PCA10059：没有打开、刷写或复位，也没有作为受管夹具使用；官方 Sniffer 仍只是被动辅助设备。
- Zephyr/`DirectFixture`：没有参与本轮运行。
- Native 命令：`tauri::apple-native-peer-loss --soak-seconds 5`。

## 固定输入

| 输入 | SHA-256 |
|---|---|
| Rust host CLI | `c080ceaca43e5aede4dea744d809c0ec31937ab675df80fbd170c78182cea683` |
| DK-A manifest | `26eca49e8324af141ba9d9479a42642913951afd1c6e4c7a00d7abec81ac96a9` |
| DK-B manifest | `96e6cee902693f11662c4047f3d33fdd92080fd399330f33eabcc1775538c34c` |
| DK-A image | `705b43c2d9fa439dc6cbf405a26be173cbc855c002f215bab5e813ccd1000d15` |
| DK-B image | `c64e4b9c85a30a2a4e923434f54a2eeef4327211e62cbcff9dcfb8ab6946f07b` |
| Apple workbench window | `1850616903a58fd73a049c487c93b89fd13a9610e866ef7b6c832e642f60a7bf` |
| `receipt.json` | `b2cd9471b29165201bfda012d50ddb8667d0edd55e129942668d6615a7a15f5e` |
| `native-peer-loss.json` | `d6aa4093f2061f7f7feb9dc5ff245efd1f2542c81cfbf16cdd939d4ccafd920c` |

保留的本轮目录：

```text
.work/desktop-radio/native-peer-loss-adfba9eb-1299-451f-92c5-b508af92a392/
```

## 实测结果

最终运行通过。回执证明：

- 两个 Rust owner 均建立连接；
- DK-A owner 发布冻结的 `ef` 值；
- DK-A 收到与当前连接 binding 完全匹配的 `GAP_DISCONNECT` 请求；
- CoreBluetooth 观察到 `link ended (unrequested): 2`；
- DK-A 恢复常驻广播；
- DK-B 作为 `connection 3` 存活，并读回 `READ_1`；
- 五秒 dwell 完成；
- Dashboard 最终资源为 `callbacks=0`、`connections=0`、`pending_io=0`、`peripherals=0`；
- 两个 owner 的最终 inspection 均为 `idle=true`、`observation_enabled=false`。

运行结束后的 native inspect 又独立确认两块板仍匹配固定 Rust manifest 且处于 idle。最终 close
snapshot 为：

```text
DK-A: f2136553b8df4009fa6bf02c18ddbf11a026f80dae51e047f6239286e4d5f8b7
DK-B: d9f739f1f471404df56fd77dba210b414410c955bc67993154588210f925f3a3
```

## 本轮证据实际覆盖的修复

- DK UART adapter 现在只接受 service/opcode/index、7-byte peer 以及当前 link binding 全部匹配的
  标准 BTP `GAP_DISCONNECT`，先回 ACK，再请求 TrouBLE 断链；其他命令仍走私有 control service。
- Rust host 会等待 `Starting/Closing` 的 `restarts=0 -> 1` 过渡，之后才要求
  `Advertising + restarts=1`。
- SWD worker 识别已审核的同槽位 A/B RustBuild preserve-policy 迁移。
- 桌面 runner 使用声明的本地协调 marker；owner 已正常退出时，会先读取其最终 idle receipt，再完成清理。

前面的失败尝试仍保留在 `.work` 作为诊断，不计入通过证据。

## 仍然未覆盖的边界

本报告关闭了这一 Rust DK A/B 候选的 native peer-loss 最新实机证据缺口，但不代表长时间 soak、移动/桌面
跨平台、正式 Python/PyO3 发布切换、Windows/Linux 验证或最终 Zephyr 退役 review 已全部完成。PCA10059
仍是可选的被动 Sniffer，不属于受管夹具退役门禁。
