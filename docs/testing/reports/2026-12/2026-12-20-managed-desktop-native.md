# 2026-12-20 桌面 native fixture 完整第一阶段

本报告在先前 rejection 切片基础上，继续完成桌面 Rust fixture 的被动断链和双板场景。它仍不是完整桌面 provider 退役：桌面长期 notification/indication、PCA10059 和正式 nrfix 发布仍分别核销。

## 已完成范围

本轮 native owner 已覆盖：

- `radio-write-reject`
- `radio-ccc-enable-reject`
- `radio-ccc-disable-reject`
- `radio-recovery`（passive-disconnect + END_LINK + 第二 owner）
- `radio-two-peers`（两个 owner 顺序双连接）
- `radio-two-links`（两个 owner 同时双连接、A 断开、B survivor）

真实 Central 是 Apple Rust workbench；外设是两个已安装 Rust candidate 的 nRF52840 DK。旧 Python `DirectFixture` 没有参与这些 native provider 运行。

## Rust seam 的新增能力

### 单连接 END_LINK

`nrfix gatt` JSON stream 现在支持：

```json
{"op":"end-link","binding_sha256":"..."}
```

Rust owner 在同一个连接 owner 内：

1. 接收 Central 已完成读/通知的 handoff；
2. 校验连接 binding；
3. 提交一次 `END_LINK`；
4. 发出 `link-ended`；
5. 接收 `finish`；
6. 输出最终 inspection；
7. 完成资源清理。

`connected` event 现在包含 `binding_sha256`，避免外部重新推导或猜测连接身份。

### 恢复窗口 ready event

`serve-once --events` 在确认 Rust owner 已经进入 Advertising 后输出：

```json
{"event":"advertising"}
```

native desktop runner 只有看到该事件才 ACK `resume`，然后让 Central 重新扫描和连接。

### 双 owner

`native_two_peers.py` 为 A/B 各建立独立：

- manifest pin
- profile projection
- port
- probe serial
- opening snapshot
- Rust CLI process group

两个 owner 不共享 UART、不共享设备租约，也不在同一块板上并发打开第二 transport。

## 真实 macOS / DK 结果

固定制品摘要：

| 输入 | SHA-256 |
|---|---|
| Rust CLI（rejection/two-peer 候选） | `250c4ed05bb5907b6ebd3ebfb1073c676f243b4bc54b6b7c28eda83954703891` |
| Rust CLI（END_LINK/recovery 候选） | `3a63c86cd0b9ed10b1c10422642295e2af304e697b3c97ca64624bc9ad8c5002` |
| Rust DK A manifest | `46fed301f78fae7be610e3cc8635bcdc9c716b4c676b0eb42a3d19a411f7878c` |
| Rust DK B manifest | `f9130833cb10280160c53dcf38294119137bd63f5acba219c2236f0a96504fc4` |
| Apple workbench window | `1850616903a58fd73a049c487c93b89fd13a9610e866ef7b6c832e642f60a7bf` |

### Rejection

| 场景 | 结果 |
|---|---|
| write rejection | passed |
| CCC enable rejection | passed |
| CCC disable rejection | passed |

三类场景均核对 ATT `0x0e`、Rust terminal receipt、Central 观察和拒绝后的值未改变。

### Passive disconnect

`radio-recovery` native 实测最终通过。最终成功批次使用 END_LINK/recovery CLI 摘要 `3a63c86cd0b9ed10b1c10422642295e2af304e697b3c97ca64624bc9ad8c5002`：

- 第一 owner 连接并发布 `ef` notification；
- Central 写入 `connected` handoff；
- Rust owner 通过同一 gatt stream 提交 `END_LINK`；
- Central 观察到未请求断链；
- 第一 owner 输出最终 inspection 并退出；
- Central 写入 `resume`；
- 第二 `serve-once --events` owner 确认 Advertising 后 ACK resume；
- Central 重新扫描、连接、读回 `READ_1`；
- Central 断开，第二 owner 完成最终清理。

成功批次的第一 owner close generation 为 1401，第二 owner close generation 为 1403；两次均由独立 owner 完成 inspection 和退出。中间失败尝试均保留为失败，不计入通过。期间修复了三个真实问题：

- connected binding 未投影到 gatt event；
- END_LINK 成功后 gatt stream 没有显式 finish；
- END_LINK 直接进入 Idle 时被误判为 interruption。

### 双板顺序和同时连接

双板场景使用 Rust CLI 摘要 `250c4ed05bb5907b6ebd3ebfb1073c676f243b4bc54b6b7c28eda83954703891`，A/B manifest 分别使用本报告表中的固定摘要。

#### `radio-two-peers`

两个 Rust owner 顺序运行：

1. A 广播并连接；
2. A 断开并清理；
3. B 广播并连接；
4. B 断开并清理。

场景通过，独立终态 snapshot：

```text
A: bc660cd560d99849f902c8261ac4a510b3e713fb9a25a9d8c5948d6ccd55164d
B: 4f8d1f6504130cf1a96d56cece316511a2e1945d798a87b8bdda9149255e8ce9
```


#### `radio-two-links`

两个 Rust owner 同时保持连接：

- Central 同时建立 A/B 两条连接；
- 读取 A 和 B 的 GATT；
- 主动断开 A；
- B 继续读取并保持正确的 link identity；
- 最终断开 B；
- 两个 owner 分别完成 `finish` 和清理。

场景通过。最终现场独立 Idle：

```text
A generation=1400 disconnects=800 records=205
B generation=86 disconnects=40 records=0
```

最终 snapshot：

```text
A: 1787bed4fa8023015823f260aa56aa16642a2bc782c58cdd165f2f0f8f5a8d93
B: 1d1b9bf5bd99f9268334e4a06d0311448525d7ba83c4003f0e8daa20e44ef87c
```

两板最终均为：

```text
idle=true
observation_enabled=false
```

## 测试和验证

Rust：

```text
pixi run --locked --no-install just native-check
```

通过：

- Clippy
- Rust unit tests：86 passed、2 ignored
- 绑定/交付测试
- 物理锁测试
- CLI build

BLEngine native desktop 定向测试、handoff vocabulary、legacy desktop fault/peer-loss 回归均通过。完整工具 fixture suite 继续保持通过。

## 当前退役边界

这一阶段已经核销了桌面 provider 中最重要的：

- 写拒绝
- CCC enable/disable 拒绝
- 单连接被动断链和 END_LINK
- 两个 DK 顺序连接
- 两个 DK 同时连接和 survivor link

仍未核销：

- 桌面 notification/indication 长测；
- 其它 desktop-specific soak；
- PCA10059；
- nrfix 正式 Python/PyO3 发布入口切换；
- Windows/Linux 宿主支持；
- iOS 系统蓝牙切换、授权撤销和后台恢复。

因此 Zephyr 仍不能删除，但 BLEngine 桌面 `DirectFixture` 的 native 替换已经从单一 rejection 切片推进到主要故障、恢复和双板拓扑。