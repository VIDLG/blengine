# Rust 守护进程客户端

[English](README.md) · [简体中文](README.zh-CN.md)

在仓库根目录打开两个终端。先用新的私有套接字路径启动 [CLI](../../apps/bleng-cli/README.zh-CN.md)，再用相同路径运行示例：

```sh
bleng-desktop serve --backend fake --socket /tmp/my-bleng-example.sock
```

```sh
pixi run cargo run --locked -p bleng-rust-client-example -- /tmp/my-bleng-example.sock
```

Unix 客户端通过 `bleng_client::status` 输出适配器状态和契约版本，释放自身租约，不终止守护进程。按 Ctrl+C 停止守护进程。这里用的是类型化 daemon 协议，不是 MCP，也不访问真实蓝牙。
