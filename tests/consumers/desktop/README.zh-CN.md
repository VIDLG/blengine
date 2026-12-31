# `tests/consumers/desktop` — 桌面守护进程真实浏览器端到端套件

[English](README.md) · [简体中文](README.zh-CN.md)

面向桌面守护进程浏览器承载（`bleng-desktop serve --http`）的隔离端到端测试宿主。本套件启动真实编译出的 `bleng-desktop` 二进制，读取其输出的临时回环端口与 `#token=...` 片段，使用 **Playwright + 本机真实 Chrome** 打开共享工作台 [`frontends/dashboard`](../../../frontends/dashboard/README.zh-CN.md) 并逐条执行 [`tests/scenes/`](../../scenes/README.zh-CN.md) 中的声明式场景计划。

## 为什么放在 `tests/consumers/` 而非 `frontends/dashboard`

根据分层规则，`frontends/dashboard` 不能反向依赖 [`apps/bleng-cli`](../../../apps/bleng-cli/README.zh-CN.md) 的二进制；因此纯前端单测留在 `frontends/dashboard`（`just desktop::web-test`），而拉起真实守护进程与浏览器的全链路验证归属本消费者目录。

## 运行命令

```sh
pixi run just desktop::consumer-deps   # 首次安装本目录 Playwright 依赖
pixi run just desktop::desktop-e2e     # 编译 bleng-desktop 并在真实 Chrome 中跑完所有 fake 场景与安全拒绝用例
```

该门禁同时验证了 WebSocket 子协议令牌握手、无令牌/跨源连接拒绝、严格 CSP 无内联违规以及完整的前后端协议帧交互。默认使用 `fake` 模拟后端（不构成射频证据）；完整的 macOS CoreBluetooth 故障、订阅、看门狗、断链恢复与双板射频场景统一在 Layer 1 纯 Rust 套件执行（`pixi run just rf::rust-apple`，21 个真机场景），本浏览器消费者仅保留轻量级 UI/WebSocket 射频冒烟（`desktop::apple-native-basic-scenes`）与被动扫描（`desktop::apple-scenes`）：

```sh
pixi run just desktop::apple-native-basic-scenes \
  --native-cli PATH --native-cli-sha256 SHA \
  --native-manifest PATH --native-manifest-sha256 SHA
```

桌面轻量冒烟使用固定摘要的单轨 Rust `nrfix gatt` owner，参数缺失或不匹配会在打开通道前直接失败。
