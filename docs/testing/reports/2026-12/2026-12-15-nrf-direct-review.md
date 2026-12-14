# 2026-12-15 直连 BTP、固件和故障恢复复审

## 适用范围

本轮在 macOS 上使用两块指定的 nRF52840 DK。`nrftest` 使用单一 Python 直连 BTP 运行时。两块板均声明相同的 15 项有序能力，包含 244 字节故障值、40 秒 HELD 上限、可选择 ATT 拒绝码和通知观测。早期 [12 / 13 项能力候选](2026-12-14-nrf-firmware-upgrade.md)的结论仅适用于当时的固件。

Zephyr 从 `21c416d58944fd5be0215dc244fa97ff70df6f7f` 依次更新至 `e9a13fa188f9e6f9f091a4196250187bc4c2a06d` 和 `2b54f0f750242d2e24d312f08dfabe3386b383b8`。两个本地提交使用当前 Git 身份的 sign-off，未推送。`nrftest/upstream.lock.toml` 固定最后一个提交。其他机器复现时须能取得该提交。`nrftest` 和 BLEngine 均有未提交的工作树变更。

## 复审结论与回归

- 同名 USB 端口换板和两个请求竞争同一个证明输出文件，都曾让错误设备通过验收。现由同一租约核对打开前后、返回和关闭后的身份。验收使用本次 BTP 读回的不可变对象。证明文件以独占方式原子发布。
- 独立探针先校验设备板型、非零镜像摘要和已评审契约。`GET_LIMITS` 与 `QUERY 0x23` 分别保留拒绝原因，能力跳过也要求清理成功。完整响应匹配后遭遇尾随残帧超时不能进入重试。断言覆盖了查询容量、所有者、序列窗口、批处理配置和计数关系。
- GATT 清理读取服务声明的值并检查 Include 引用，逐项核对删除结果。过大的 `GET_ATTRIBUTES` 响应由固件明确拒绝，主机按句柄区间收窄查询并核对结果顺序。若 `ADD_SERVICE` 导致旧草稿被自动注册，主机报告清单变化并停止配置。现有协议不能提前枚举未注册的草稿，异常断电或进程死亡后仍需根据真实库存处理。
- Indication 忙时先拒绝存储变更，在途参数由 `destroy` 释放。打开观测时，忙拒绝保留请求字节和未更新状态。加密 CCC 不得经普通值存储设置密钥长度。两套 Zephyr 宿主 harness 分别通过 453 个 GATT 响应和 3,475 项通知检查，使用 ASan/UBSan。13 份 C 样本保持相同的请求和响应字节。
- 移动测试的扫描节流、IPC 和故障交接共享绝对截止时间。宿主核对实际执行的交接顺序、票据及裁决，接管前后失败均须释放本地资源。相关验证使用模拟设备和离线测试。本轮没有执行移动实机矩阵。

## 固件及现场证明

`pixi run --frozen --no-install just verify-upstream` 验证了 Zephyr、69 个 West 项目及 SDK 1.0.1。每个槽位均完成两遍 `firmware-build-dk-image`、`firmware-export-contract`、`firmware-check-contract`、`firmware-provision-dk` 和 `host-notification-observation`。构建日志仍有 Kconfig 依赖与未使用函数警告。

| 槽位 | 确认的 HEX SHA-256 | BTP 读回的归一化 SHA-256 |
|---|---|---|
| [A](../../../../tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-a.json) | `c9f767348d8c7b924466ca751b9d2c03d390bab6a53c0f87c6cc15351461f8d8` | `b12fe8657545b81d5d7c9a0ff80e430daf0ea342be74899e327665d143f2645e` |
| [B](../../../../tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-b.json) | `bc88b1cf5c4103768a628c5ace1f192e22f8e3a36d741d3c90ef54363d63e14e` | `a72a4f8b54e29a531d015ddce11ac5e86ffeb44ef73913565f2cb8f2cb5eeceb` |

两块板各占用 FLASH 386,140 B、RAM 110,440 B。首次修复候选和最终观测修复候选各刷写一次，均通过各自的安装证明。最终版 A 的附加独立读回曾遇到一次 EOF，在新的只读会话中确认已经安装，未因此重复刷写 A。两板冷启动查询后 GAP 和 GATT 都未注册，探针报告 `profile=2`、`batch_flags=3`、`flush_ms=1`、`enabled=false`。RF 结束后重查的启动标识与各自冷启动时一致，两把锁均可重新获取。未启用调试器恢复或整片擦除。

本机证据位于 `nrftest/.work/release-dk-2b54f0f7-20261215/`。`reports-a/firmware-provision-dk/` 和 `reports-b/firmware-provision-dk/` 的报告分别以 `8928a7d6f15f4596adf8d810e73103e5.json` 和 `71d1a349399545a084df0188f88e52fb.json` 结尾。`post-rf-{a,b}/` 保存收尾查询。下列首轮 RF 验证使用的运行时 SHA-256 为 `8294966330e1a68cedd6fcc9987662114ac2632c66e1854b92f74a4fe1beb780`。复审补齐长驻驱动和独立采集入口的 USB 复核、禁止覆盖已有证明和来源记录后，最终 [ZIP](../../../../tests/peripherals/nrftest-fixture.zip) 的 SHA-256 为 `54df10ef70fbf59d150bae8d5be1a3844490997a02420bba43c13f6428b5ba8e`，导出器复核通过。固件未随此主机改动再次刷写。

## 30 秒看门狗与平台先行断链

[原生测试](../../../../backends/apple/tests/rf_timeout.rs)使用实际发现的主服务和冻结的特征 UUID。夹具在发现 GATT 后才 ARM，只有同一票据进入 HELD 才承认读取已被捕获。原生层要求超时错误来自看门狗，退役连接上的后续读取必须被拒绝。先收到同一连接的断链回调，再确认固件退役和清理，最后才调用 `dispose()` 并检查原生计数。每轮使用独立目录。

| 目录，均相对 `.work/desktop-radio/` | 配置与观察 | 判定 |
|---|---|---|
| `watchdog-edd82a21-dd1c-4e12-98f5-74f6beef5e66` | 前一候选，30.012 s 收到 `Connection` | 失败 |
| `watchdog-21711414-7ff3-40a3-a043-ddf8d7601803` | 前一候选，29.975 s 收到 `Connection`，后续只读 STATUS 证实同一票据已退休 | 失败 |
| `watchdog-a5cd7f0a-256b-4835-bca8-4232a0b60a43` | 最终候选，5 s 对照，5,002 ms 收到 `Timeout` | 通过 |
| `watchdog-a2d18f8c-cc3b-4c2f-9bdd-31ed2aa5177a` | 最终候选，生产默认 30 s，30,012 ms 收到 `Timeout` | 通过 |

两个通过的回执均为 `DISCONNECT` 和 `DISCONNECTED_UNCOMMITTED`，六项固件资源归零。前两次系统先行断链保留为失败。一个成功样本只能说明默认路径可达，无法估计平台与看门狗竞争时的成功率。

## 最终固件 RF 回归

`just peripheral::nrf52840-multi-readiness` 在 `.work/peripheral/nrf52840/multi/readiness-p_hbp64l/` 通过两板就绪和退出检查。下表其余目录均相对 `.work/desktop-radio/`。

| 命令 | 结果 | 目录 |
|---|---|---|
| `just tauri::apple-peer-loss 0` | 38 步通过，A 断开后 B 保持连接 3 并读回，资源归零 | `peer-loss-967e21b9-cf04-4477-8204-7b08f8e73927` |
| `just tauri::radio-recovery` | 38 步通过，连接 2 结束，连接 5 重新发现并读回 `READ_1` | `faults-61904fda-39d3-473e-baf4-17c7ebfc1a17` |
| `just tauri::radio-indication` | 16 步通过，指示及退订交接完成 | `faults-ea4496f8-9a61-40c2-9ac3-a86422a39914` |
| `just tauri::apple-radio-faults` | 响应写、启用 CCC、禁用 CCC 各 18、13、19 步通过 | `faults-b0863e73-c63f-492b-9cb1-aaf94b7565dc` |
| `just desktop::apple-faults` | 相同三个场景均通过，浏览器回执匹配本轮会话 | `faults-afc177af-85c4-465d-972d-7c02b16f623f` |
| `just tauri::apple-radio-write-reject 0x03` | 18 步通过，58 字节请求末字节为 `03`，Central 收到 ATT 3，值保持 `00` | `faults-d5e1b59b-f91d-4908-8e7b-4ae0e8347347` |

两端默认拒绝均使用 57 字节 RESOLVE，Central 收到 ATT 14，外设分别保留 `00`、`0000` 和 `0100`。新回执绑定当前进程身份、输入摘要、控制文档、RESOLVE 请求和固件 STATUS。实际 ATT 码须由 Central 的独立观察确认。

最终 ZIP 的双板独立证明与来源记录位于 `direct-review-c8f237cb-98da-4b47-8871-9736317699b1/`。`readiness-1po0abgd` 通过两块板的现场核验。双板断线场景 `peer-loss-8d2af1af-2bf6-4152-8b96-c7c108c4f294` 通过 38 步，用时 3,332 ms。自定义 ATT 3 拒绝场景 `faults-edb3dc64-ed66-4032-b404-d7daff111139` 通过 18 步。

## 离线验证

- `nrftest` 的 `just lint`、`just test`、`just fixture-runtime-check` 通过。1,294 项测试及 952 个子测试通过，1 项 Windows 专用测试跳过。
- `just tauri::gate` 通过，含 24 项工作台测试和两个前端嵌入检查。`just desktop::desktop-e2e` 的 27 项通过。
- BLEngine `just fmt`、`just lint`、`just test::tools-fixture` 和 `just verify` 通过。工具与夹具 1,590 项通过。Rust 工作区 950 项通过、10 项忽略。六份 API 快照与六个本地包核对通过。各套件的覆盖范围有交集。
