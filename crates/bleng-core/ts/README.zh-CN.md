# `@blengine/bleng-core`

[English](README.md) · [简体中文](README.zh-CN.md)

由 `crates/bleng-core` 通过 `ts-rs` 自动生成的规范 TypeScript 数据模型、扫描过滤条件与结构化错误类型包（供 `@blengine/tauri-bleng` 与 `frontends/dashboard` 直接依赖，严禁手工编辑 `index.ts`）。

当 Rust 侧契约类型发生经评审的变更后，使用以下命令重新生成：

```sh
pixi run cargo test -p bleng-core --features ts -- --ignored
```

常规 `cargo test -p bleng-core` 会对已检入的 `index.ts` 进行逐字节新鲜度比对。
