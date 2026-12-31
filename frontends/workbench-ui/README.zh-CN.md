# BLE 工作台共享 UI

[English](README.md) · [简体中文](README.zh-CN.md)

[RN 快速示例](../../examples/react-native-bleng-quickstart/README.zh-CN.md)、
[RN 正式宿主](../../tests/consumers/react-native-bleng/README.zh-CN.md) 和
[Dashboard](../dashboard/README.zh-CN.md) 从 [`src/index.ts`](src/index.ts) 编译同一套
React Strict DOM（RSD）组件。这个私有源码包无需单独安装，不依赖 BLE SDK。
各应用提供自己的单一 React 运行时和 `react-strict-dom@0.0.55`。

- `ScanOverview` 分开显示扫描、连接、GATT 和通知阶段。结果行数是界面当前展示的记录数，
  不代表唯一设备数或射频结论。
- `DeviceList` 接受带宿主行键与回调的可连接观察记录，或只读的样本文本。正式宿主的内容区
  只展示有界观察记录；使用最新能力连接的操作仍在固定命令区。
- `GattDetails` 显示服务或特征行、拓扑统计和数值。`topology` 为 `null` 表示尚未发现拓扑，
  不传则省略正式宿主的统计。操作由宿主绑定到自己的连接和会话，不按 UUID 文本或行号反查。
- `SessionHeader`、`SessionSnapshot`、`CommandOutcome`、`ActionLedger` 和 `SessionEvidence` 共享正式宿主的展示。
  初始化快照不代表实时适配器状态。机器账本排在固定命令之后，较长的证据文本放进滚动内容区。
- `CommandStrip` 统一扫描、连接、GATT、通知、配对和设备库存六组命令的顺序与默认标题。宿主提供场景标识、
  每个动作的可用状态、回调和可选标题，RN 包装层仍在组件提交时注册命令。
- `NotificationHistory`、`ScanStatus`、`ActionRow` 和 `ActionButton` 展示观察与显式操作。
  准入、取消、错误、资源保留与清理由宿主负责。RSD 将 `data-testid` 映射到原生 `testID`，
  将 `onClick` 映射到原生按压事件。

## 渲染与检查

Metro 监听共享源码，从应用解析 React、RSD 和 Babel helper。RN 预设使用 `platform: 'native'`；
Jest 用真实原生入口执行[组件测试](tests/Scan.native.test.tsx)。TypeScript 和 Metro 均从 `src/index.ts` 进入，
不另维护一套声明。快速示例的两种检查和正式宿主都解析 RSD 原生声明，Dashboard 按 Web 声明检查同一份 TSX。
共享层只导入场景词表的类型，快速示例不加载场景运行时。不要在本目录另装 React。

Vite 8 通过 Dashboard 现有的 Astryx StyleX 编译流程处理 RSD Web 默认样式和 `css.create`。
浏览器和 Tauri 的安全策略禁止内联注入，样式必须静态输出。修改 `src/` 或 `package.json`
会使 Dashboard 构建指纹失效，不影响独立的 Tauri 快速示例。

准备好宿主依赖后，在仓库根目录运行：

```sh
pixi run just react-native::quickstart-typecheck react-native::quickstart-compile
pixi run just react-native::formal-host-check react-native::formal-host-test
pixi run just desktop::web-gate desktop::web-stale
```
