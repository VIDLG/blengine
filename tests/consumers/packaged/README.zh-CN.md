# `tests/consumers/packaged` — 纯打包产物（Tarball）隔离消费者

[English](README.md) · [简体中文](README.zh-CN.md)

本测试宿主专门回答一个发布前必问的问题：**“一个完全没有仓库源码树的外部工程，仅凭 `dist/` 里打出的 `.tgz` 包，能否成功安装、通过严格 TypeScript 编译并正常加载运行？”**

```sh
pixi run just package::smoke   # 先重新执行 package::all 打包，再安装、tsc 类型检查并跑 Jest 加载测试
```

## 三步拦截的打包缺陷

| 步骤 | 执行命令 | 专门拦截的典型故障 |
|---|---|---|
| 1. 安装 | `pnpm install --ignore-scripts` | `package.json` 遗漏了运行时依赖，或残留了打包后失效的本地相对路径 |
| 2. 编译 | `tsc --noEmit`（零 `paths` 别名） | 公开导出符号被意外改名/删除，或 `@blengine/tauri-bleng` 与 `@blengine/bleng-core` 传递依赖解析断裂 |
| 3. 运行 | `jest --runInBand` | `files` 白名单漏打了某个内部模块导致入口 `import` 在运行时直接抛错 |

本目录的 `package.json` 与 `pnpm-workspace.yaml` 中锁定的 `dist/.../<version>/...` 版本号由 `tools/tests/packaging/test_versions.py` 与根目录 `VERSION` 强制对齐校验，防止版本升级时测试指向旧包。
