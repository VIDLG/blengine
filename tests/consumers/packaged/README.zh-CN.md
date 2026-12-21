# `packaged/` — 仅使用打包产物的消费者

[English](README.md) · [简体中文](README.zh-CN.md)

此消费者只安装两个 BLEngine npm 包，即 `@blengine/react-native-bleng` 和 `@blengine/tauri-bleng`。
Tauri 前端包已内置自动生成的契约类型。应用窗口可以直接从包入口导入 `AdapterSnapshot`、
`ScanFilters` 和 `GattService` 等类型，无需额外安装类型包，也无需工作区别名或依赖覆盖。

## 运行检查

```sh
pixi run just package::smoke                 # 重新打包并测试开发产物
pixi run just package::release-smoke         # 离线测试已有的发布产物
```

`package::smoke` 先运行 `package::all`，默认允许从注册表获取外部依赖。若 pnpm 缓存齐全，可传入
`--offline`。`package::release-smoke` 直接使用已导出的发布产物，不会重新打包。若缺少外部依赖缓存，
可传入 `--allow-registry`。

两条命令都会在仓库外新建临时项目。测试脚本复制消费者和共享测试数据，验证复制后的压缩包，并按开发清单
或 `release.json` 中的文件名设置两个 `file:` 依赖。

| 包名 | 开发压缩包 | 发布文件 |
|---|---|---|
| `@blengine/react-native-bleng` | `blengine-react-native-bleng-<version>.tgz` | `react-native-bleng-<version>.tgz` |
| `@blengine/tauri-bleng` | `blengine-tauri-bleng-<version>.tgz` | `tauri-bleng-<version>.tgz` |

仓库中的 `package.json` 指向 `dist/@blengine/<name>/<version>/` 下的开发压缩包。打包测试会对照
`VERSION` 和源码包清单校验这两个路径。每次测试都从没有锁文件和 `node_modules` 的新目录开始，
防止旧安装掩盖缺失的文件。

## 检查范围

| 步骤 | 验证内容 |
|---|---|
| `pnpm install --ignore-scripts` | 对照已验证的压缩包，检查安装后的包元数据和入口文件字节。 |
| `tsc --noEmit` | `src/react-native.ts` 和 `src/tauri.ts` 仅通过公开入口使用包，在严格模式下编译，不配置 `paths` 或 `baseUrl`。检查 Tauri 扫描过滤条件和操作结果的类型。 |
| `jest --runInBand` | 加载安装后的入口并测试接口行为。仅替换 React Native 和 Tauri API。 |

两个包都发布 TypeScript 源码。`jest.config.js` 允许 `@swc/jest` 在常规 `node_modules` 布局和 pnpm
的 `.pnpm` 布局中转换 `@blengine` 模块。这些检查在 Node 中运行。原生集成和设备行为由各平台宿主验证。
