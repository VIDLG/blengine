# `tests/consumers/desktop` — 桌面守护进程真实浏览器端到端套件

[English](README.md) · [简体中文](README.zh-CN.md)

面向桌面守护进程浏览器承载（`bleng-desktop serve --http`）的隔离端到端测试宿主。本套件启动真实编译出的 `bleng-desktop` 二进制，读取其输出的临时回环端口与 `#token=...` 片段，使用 **Playwright + 本机真实 Chrome** 打开共享工作台 [`frontends/dashboard`](../../../frontends/dashboard/README.zh-CN.md) 并逐条执行 [`tests/scenes/`](../../scenes/README.zh-CN.md) 中的声明式场景计划。

## 为什么放在 `tests/consumers/` 而非 `frontends/dashboard`

根据分层规则，`frontends/dashboard` 不能反向依赖 `examples/desktop/cli` 二进制；因此纯前端单测留在 `frontends/dashboard`（`just desktop::web-test`），而拉起真实守护进程与浏览器的全链路验证归属本消费者目录。

## 运行命令

```sh
pixi run just desktop::consumer-deps   # 首次安装本目录 Playwright 依赖
pixi run just desktop::desktop-e2e     # 编译 bleng-desktop 并在真实 Chrome 中跑完所有 fake 场景与安全拒绝用例
```

该门禁同时验证了 WebSocket 子协议令牌握手、无令牌/跨源连接拒绝、严格 CSP 无内联违规以及完整的前后端协议帧交互。默认使用 `fake` 模拟后端（不构成射频证据）；真实蓝牙外设场景通过 `desktop::apple-scenes` / `apple-faults` / `apple-two-peers` 显式授权运行。

桌面 native fixture 使用已核验的 `nrfix gatt` owner，显式传入 Rust CLI、镜像清单、Profile 和 Idle 快照。桌面/Tauri 的 rejection、被动恢复和 two-peer 入口已经切到 native owner：

```sh
pixi run just desktop::apple-faults \
  --native-cli PATH --native-cli-sha256 SHA \
  --native-manifest PATH --native-manifest-sha256 SHA \
  --native-profile PROFILE_BIN --native-snapshot IDLE_SHA
pixi run just desktop::apple-native-recovery \
  --native-cli PATH --native-cli-sha256 SHA \
  --native-manifest PATH --native-manifest-sha256 SHA \
  --native-profile PROFILE_BIN --native-snapshot IDLE_SHA
pixi run just desktop::apple-two-peers \
  --native-cli PATH --native-cli-sha256 SHA \
  --manifest-a PATH --manifest-a-sha256 SHA \
  --manifest-b PATH --manifest-b-sha256 SHA \
  --profile-a PROFILE_A --profile-b PROFILE_B \
  --snapshot-a IDLE_A --snapshot-b IDLE_B
```

当前 native 桌面路径已经覆盖写入拒绝、CCC enable/disable 拒绝、被动断链/END_LINK 和双板 two-peer 场景；`tauri::apple-native-basic-scenes` 还提供基础单 peer 场景的 native 候选。native 参数缺失或不匹配会在打开通道前失败，不会静默回退 Python。indication 和 generic notification 已有 native subscription owner；旧 `radio-fixture` notification 模式仍明确保留为 reference。`tauri::apple-native-peer-loss` 已提供 native `GAP_DISCONNECT` 候选，但仍需新的实机 RF 证据；caller-selected ATT error-code 仍显式保留 legacy，直到其语义被接受。
