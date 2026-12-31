# Rust daemon client

[English](README.md) · [简体中文](README.zh-CN.md)

Use two terminals at the repository root. Start the [CLI](../../apps/bleng-cli/README.md) with a new private socket path, then run the sample with the same path:

```sh
bleng-desktop serve --backend fake --socket /tmp/my-bleng-example.sock
```

```sh
pixi run cargo run --locked -p bleng-rust-client-example -- /tmp/my-bleng-example.sock
```

The Unix client calls `bleng_client::status`, prints the adapter and contract version and releases its lease without stopping the daemon. Stop the daemon with Ctrl+C. This uses the typed daemon protocol, not MCP or live radio.
