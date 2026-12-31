# BLEngine quickstart（React Native）

[English](README.md) · [简体中文](README.zh-CN.md)

`@blengine/react-native-bleng` 的最小可用示例：扫描 → 连接 → 发现 GATT → 读取 → 订阅 → 断开 → 关闭，
每一步都是 API 文档里的标准形状，不含重试、缓存或自动重连之类的业务策略。

- API 参考：[`../../integrations/react-native-bleng/API.zh.md`](../../integrations/react-native-bleng/API.zh.md)
- 设计边界（哪些事这层不做）：[`../../docs/research/react-native/pending-operation-layer.md`](../../docs/research/react-native/pending-operation-layer.md)

## 这个示例刻意展示的五件事

1. **能力不是渲染状态**：`central` / scan lane / `connection` / subscription 都活在 `screen.ts` 的
   闭包里，React 渲染状态只放“引擎报了什么”；组件重渲染不会丢掉或复制任何一个原生句柄。
2. **两种标准异步形状**：持续流用 `nextEvent(ms)` / `awaitEnd(ms)`（同时只有一个挂起 pull），
   一次性操作直接返回 `BlengOperation<T>`（`await op.wait(ms)`，或用
   `await run(op, { timeoutMs, signal })` 绑定 `AbortSignal`）。
3. **失败按 `error.code` 决策**：`isBlengTimeout(error)`（`bleng.timeout`）在拉取流上仅表示
   “这段时间没有新事件”（安静期不是故障），其它 `code` 才是需处理的失败；`message` 仅用于界面展示。
4. **取消与关闭保持显式**：取消回执只代表控制器是否受理了取消请求，不等于状态回滚；`central.close()`
   负责结束观察并回收 Owner，不能代替显式的 `beginDisconnect()`。
5. **组件保持 React Compiler 干净**：命令编排放在 `src/screen.ts` 普通函数中，`src/App.tsx` 只负责
   渲染与事件接线，确保 `babel-plugin-react-compiler` 真正生效而不静默跳过优化。

## 这是一个“参考屏”，不是带壳完整工程

本目录**只保留 TypeScript/JavaScript 源码与编译配置**，没有 `ios/` 或 `android/` 原生壳模板。
`src/App.tsx` 使用[共享 React Strict DOM 组件](../../frontends/workbench-ui/README.zh-CN.md)展示
扫描和连接状态、最近的广播记录、操作、GATT 服务与收到的值。每个连接回调捕获对应的广播记录。
`src/screen.ts` 继续负责 JSI central、句柄、拉取循环与清理，不引入 WebView 或套接字。

移至 RN 宿主时要一并带上共享 UI 源码，调整相对导入和 Metro 监听路径。React、`react-strict-dom@0.0.55`、
`@babel/runtime` 和 `@ubjs/core` 均从宿主解析。保留 `babel.config.js` 的 RSD 原生预设和 React Compiler
插件。在本仓库还可以从此目录按 `package-lock.json` 运行 `npm ci --ignore-scripts`、`npm run typecheck`
和 `npm run compile`。

## 自动化门禁验证

在仓库内无需安装第二份 `node_modules`，直接复用正式消费者的工具链执行双重校验：

```sh
pixi run just react-native::quickstart-typecheck   # TypeScript 类型契约校验
pixi run just react-native::quickstart-compile     # 原生 RSD 与 React Compiler 检查，覆盖共享源码
```
