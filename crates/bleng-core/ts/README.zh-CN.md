# `@blengine/bleng-core`

[English](README.md) · [简体中文](README.zh-CN.md)

`ts-rs` 从 `crates/bleng-core` 生成规范 TypeScript 数据模型、扫描过滤条件与结构化错误类型。这份内部源码由 `@blengine/bleng-wire` 和 `frontends/dashboard` 共享。从 `v0.3.0` 之后的下一次发布起，`@blengine/tauri-bleng` 自带生成类型。core 不单独打包，guest 无 core 传递依赖。

Rust 契约的变更经评审后，运行以下命令重新生成 `index.ts`。切勿手工编辑。

```sh
pixi run cargo test -p bleng-core --features ts -- --ignored
pixi run just binding::shared-js-update
```

第二条命令从 `index.ts` 更新 `integrations/tauri-plugin-bleng/guest-js/core-types.ts`。运行 `pixi run just binding::ts-check` 和 `pixi run just binding::shared-js-check` 可分别检查类型定义及其随包副本是否与源文件一致。
