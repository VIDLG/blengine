# `@blengine/bleng-core`

[English](README.md) · [简体中文](README.zh-CN.md)

`ts-rs` generates the Bleng model, filter and failure types from `crates/bleng-core`. This is
internal TypeScript source shared by `@blengine/bleng-wire` and `frontends/dashboard`. Starting
with the release after `v0.3.0`, `@blengine/tauri-bleng` bundles its generated types. Core has
no separate tarball and the guest has no transitive core dependency.

Regenerate `index.ts` after a reviewed contract change. Never edit it by hand.

```sh
pixi run cargo test -p bleng-core --features ts -- --ignored
pixi run just binding::shared-js-update
```

The second command refreshes `integrations/tauri-plugin-bleng/guest-js/core-types.ts` from
`index.ts`. Use `pixi run just binding::ts-check` and `pixi run just binding::shared-js-check`
to check the schema and package copies for drift.
