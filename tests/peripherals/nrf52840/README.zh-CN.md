# `tests/peripherals/nrf52840` — nRF52840 Multifunction Fault v2 硬件测试外设

[English](README.md) · [简体中文](README.zh-CN.md)

BLEngine 真机射频测试使用的独立硬件外设套件：**单一 v2 固件族同时支撑常规 GATT 通信与非阻塞故障注入（挂起读请求以验证排队取消、精确拒绝特征写入、精确拒绝 CCCD 启用/关闭写入、对端主动断链与按需恢复广播）**。

```mermaid
flowchart LR
    subgraph Host["宿主机 Mac (DirectFixture)"]
        LEASE["串口与 J-Link 独占租约"]
        BTP["串口 BTP 协议控制器"]
    end

    subgraph Board["nRF52840 Multifunction Fault v2 (dk_a / dk_b)"]
        ATT["5 类 GATT 特征角色"]
        FAULT["非阻塞故障注入钩子"]
    end

    subgraph DUT["被测客户端 (Central)"]
        APP["手机或 Mac 客户端"]
    end

    LEASE --> BTP
    BTP -->|"UART BTP"| FAULT
    BTP -->|"UART BTP"| ATT
    ATT <-->|"2.4 GHz 真实蓝牙射频"| APP
    FAULT -.->|"ATT 错误码 / 链路终止"| APP
```

## A / B 双槽位规范输入与身份校验

所有受维护的固件声明、GATT Profile 与构建契约三元组均位于 `firmware/` 下（本地物理板串口与 J-Link 序列号映射在 `.gitignore` 忽略的 `blehub.local.toml` 中配置）：

| 输入类型 | 槽位 A（`dk_a`） | 槽位 B（`dk_b`） |
|---|---|---|
| 镜像声明 | [`firmware/images/multifunction-rf-v2-a.json`](firmware/images/multifunction-rf-v2-a.json) | [`firmware/images/multifunction-rf-v2-b.json`](firmware/images/multifunction-rf-v2-b.json) |
| 规范 Profile | [`firmware/profiles/multifunction-rf-v2-a.json`](firmware/profiles/multifunction-rf-v2-a.json) | [`firmware/profiles/multifunction-rf-v2-b.json`](firmware/profiles/multifunction-rf-v2-b.json) |
| 期望构建契约 | [`firmware/contracts/multifunction-rf-v2-a.json`](firmware/contracts/multifunction-rf-v2-a.json) | [`firmware/contracts/multifunction-rf-v2-b.json`](firmware/contracts/multifunction-rf-v2-b.json) |
| 主服务 UUID / 广播名 | `fd600000-...` / `BleHubMultiRfV2DKA`（含厂商 ID `0x0059`） | `fd700000-...` / `BleHubMultiRfV2DKB` |

`dk_a` 与 `dk_b` 拥有各自独立的广播名与服务 UUID，允许同一实验室环境下 Android 与 iOS 真机并行执行互不串扰的射频测试，也支撑桌面端双外设并发连接场景（`radio-two-peers` / `radio-two-links`）。

## 固件支持的受控故障注入能力

| 故障能力 | 对应真机场景 | 固件侧精确行为 |
|---|---|---|
| **非阻塞挂起读（Read Hold）** | `cancellation` | 挂起首个到达的特征读请求不立即回复，使客户端队列后方的第 2 个读请求处于排队状态并可被确定性取消，随后由宿主释放挂起读验证链路恢复 |
| **特征写拒绝（Write Reject）** | `write-reject` / `radio-write-reject` | 拦截下一次匹配写入并返回 ATT 拒绝错误码，保证特征底层存储字节保持原值不变（`after == before`） |
| **CCC 启用/关闭拒绝** | `ccc-enable-reject` / `ccc-disable-reject` | 精确拒绝客户端对 `0x2902` CCCD 的启用或关闭写入，验证客户端订阅状态回滚与错误上报 |
| **对端主动断链与重广播** | `recovery` / `recovery-ten` | 由外设主动终止当前 BLE 连接，随后按宿主指令重新开启广播，验证客户端 `unrequested` 断链检测与同 Owner 连续恢复 |

## 安全租约与无硬件回归检查

- **显式租约与严禁隐式刷机**：每次射频运行前通过 `resource_lease.py` 获取串口/J-Link 独占锁，并由 `DirectFixture` 在线核验开发板当前运行固件的身份与契约哈希；任何日常命令绝不静默刷写或复位开发板。
- **离线软件测试**：

```sh
pixi run just test::nrf52840
pixi run just peripheral::profiles-check
```
