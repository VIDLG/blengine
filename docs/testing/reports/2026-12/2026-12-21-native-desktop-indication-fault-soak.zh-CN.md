# 2026-12-21 原生桌面指示、自定义 ATT 拒绝码与 30 秒双板断链稳态实测

本报告记录 macOS CoreBluetooth 桌面工作台对运行已评审 Rust/Embassy 固件的 DK-A 与 DK-B
完成的最新现场 RF 证据，关闭了该候选在桌面端的 indication 订阅关闭协调、调用方指定 ATT
拒绝码和 30 秒双板断链稳态验证缺口；本报告不单独构成完整的 Zephyr 退役或发布/ABI 冻结签收。

## 范围与拓扑

- Central：Apple CoreBluetooth Rust `bleng-desktop-window`（`1850616903a58fd73a049c487c93b89fd13a9610e866ef7b6c832e642f60a7bf`）。
- 受控外设：运行固定 Rust/Embassy DK 制品的 DK-A 与 DK-B。
- PCA10059：未接触（仅官方被动 nRF Sniffer，不属于受控夹具退役门禁）。
- Zephyr / `DirectFixture`：未参与。

## 固定输入

| 输入 | SHA-256 |
|---|---|
| Rust 宿主 CLI | `c080ceaca43e5aede4dea744d809c0ec31937ab675df80fbd170c78182cea683` |
| DK-A 清单 | `26eca49e8324af141ba9d9479a42642913951afd1c6e4c7a00d7abec81ac96a9` |
| DK-B 清单 | `96e6cee902693f11662c4047f3d33fdd92080fd399330f33eabcc1775538c34c` |
| DK-A 镜像 | `705b43c2d9fa439dc6cbf405a26be173cbc855c002f215bab5e813ccd1000d15` |
| DK-B 镜像 | `c64e4b9c85a30a2a4e923434f54a2eeef4327211e62cbcff9dcfb8ab6946f07b` |
| Apple 工作台窗口 | `1850616903a58fd73a049c487c93b89fd13a9610e866ef7b6c832e642f60a7bf` |

## 实测结果

### 1. 原生桌面指示（`tools.desktop.native_subscription --mode indication`）

- 运行目录：`.work/desktop-radio/native-indication-d5c3c01d-c33c-4c5f-adfe-48e465b2f508/`
- 起始 DK-A 空闲快照：`f2136553b8df4009fa6bf02c18ddbf11a026f80dae51e047f6239286e4d5f8b7`（第 11 代）
- `receipt.json` SHA-256：`9582660027c4c2c0daecc19532e449c6bf06f5f6983374d4d61af3230cc1ec24`
- `native-indication.json` SHA-256：`65d5547fb1c4771453b248e437c4e2d01a4a56a88d34fed69dd6dbaa568a4c6d`
- 观察事实：`indications` 角色成功投递 `ef`（`delivery=indicate`，`sequence=1`，
  `status_sha256=627c140d9dfcd72aea9bb6711a92cb96247d46bb87e15bd07c1530b162f7bf0e`），开启与取消订阅
  握手均通过；事后独立 `nrfix inspect` 确认 `idle=true`、`observation_enabled=false`、第 13 代，
  快照为 `4537c90d47fc619cbed00f3f482f6539877170c1f8f034a03f6abc1465e424cd`。

### 2. 原生桌面自定义 ATT 写拒绝（`--mode desktop-write-reject --write-error 0x03`）

- 运行目录：`.work/desktop-radio/native-faults-634e9ffd-9160-4f61-a717-7e954fcdc9b8/desktop-write-reject/`
- 起始 DK-A 空闲快照：`4537c90d47fc619cbed00f3f482f6539877170c1f8f034a03f6abc1465e424cd`（第 13 代）
- `receipt.json` SHA-256：`6e7edc4a00e51add34b89530650457391358c521f281234605d34d909efaebf0`
- `nrfix-native-terminal.json` SHA-256：`63cfab39b56e31944f0767654fc35993c021eb1574b92bf7411200977046dd13`
- 观察事实：`operation=write`、`role=read-write`、`outcome=rejected`、`att_code=3`（`0x03`）、
  `after=00`（未修改）、`ticket_sha256=a8ab2fd206bbe9e82868ea29b9186ea5ca442863b83990190ba4c667cdf9ce70`，
  Central 侧观测到 `att 3`；事后独立 `nrfix inspect` 确认 `idle=true`、`observation_enabled=false`、
  第 15 代，快照为 `d3986c2ac6324068001d85da613e7abff46863b3198d4825c844d32b0e0bb322`。

### 3. 原生桌面双板断链 30 秒稳态（`--soak-seconds 30`）

- 运行目录：`.work/desktop-radio/native-peer-loss-949da6b9-7a22-4df0-832e-9687b8a7a0dd/`
- 起始快照：
  - DK-A：`d3986c2ac6324068001d85da613e7abff46863b3198d4825c844d32b0e0bb322`（第 15 代）
  - DK-B：`c0c4d2a37f1402ed873cee0e495ff6e86905440f2349320e16d07ae0f0eb10b4`（第 1 代）
- `receipt.json` SHA-256：`f870d5ae61c0113b8d4b89ad4810e1d22de4cf3509db3ba1f70b19dc742832d1`
- `native-peer-loss.json` SHA-256：`fb0fdd44310c336f0bc698ce179752de54c73013881385f80d1795542edfe06a`
- 观察事实：30 秒分段驻留（断链前双连接 15 秒 + DK-A `GAP_DISCONNECT` 后单连接存活 15 秒），
  CoreBluetooth 观测到 DK-A 非请求断链，DK-B 保持存活并读回 `READ_1`，双板所有者均以空闲状态关闭。
  事后独立 `nrfix inspect` 与关闭快照完全一致：
  - DK-A：`idle=true`、`generation=17`、`observation_enabled=false`，快照 `b0be83817f2913e6d61880c4afd69b0633f0d5544673f3c0c0a7061f556bde4a`
  - DK-B：`idle=true`、`generation=3`、`observation_enabled=false`，快照 `a069e22382a2a91d3a164c7bd7b0451c61de5eee31e683e956d0a59dfb081bc6`

## 剩余边界

超过单次 `nrfix gatt` 60 秒窗口的更长时间连续稳态测试、正式 Python/PyO3 发布与消费者切换、
Windows/Linux 宿主范围以及最终 P7 Zephyr 退役评审仍属独立门禁。
