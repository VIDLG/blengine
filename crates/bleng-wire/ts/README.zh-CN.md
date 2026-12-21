# `@blengine/bleng-wire`（`crates/bleng-wire/ts/`）

[English](README.md) · [简体中文](README.zh-CN.md)

`index.ts` 由 `ts-rs` 从 `../src/lib.rs` 自动生成并合并为单文件导出。**切勿手工修改该文件**：常规测试会自动重新渲染并逐字节比对，任何漂移都会令门禁直接失败。

```sh
# 修改 ClientRequest / ServerFrame 或线协议枚举后重新生成：
pixi run cargo test -p bleng-wire -- --ignored

# CI 与本地门禁校验（逐字节比对）：
pixi run cargo test -p bleng-wire
```

## 为什么将生成文件检入 Git

1. **前端开箱即用**。`frontends/dashboard` 直接使用这份内部线协议定义与共享的 `@blengine/bleng-core` 源码，执行 `pnpm build` / `pnpm test` 时无需先调用 Rust 编译器。Tauri guest 自带生成类型，不依赖这两个内部包。
2. **代码评审双端可见**：任何线协议改动都会在同一个提交中同时呈现 Rust diff 与 TypeScript diff，方便审查前端兼容性。
3. **禁止使用默认 `#[ts(export)]`**：默认属性会把 `u64` 导出成 `bigint` 并写入已加入 `.gitignore` 的 `bindings/` 目录；全仓统一由 `src/export_tests.rs` 将 `u64` 导出为字符串/安全数字并汇总写入 `ts/index.ts`。
