# BLEngine 共享工作台面板（`frontends/dashboard/`）

[English](README.md) · [简体中文](README.zh-CN.md)

基于 **React 19 + TypeScript + Astryx/StyleX**（默认启用 **React Compiler**）构建的共享 BLE 工作台前端界面。本包自身只生产静态资源 `dist/`，由两个宿主在编译期嵌入复用：

- **桌面守护进程（[`examples/desktop/cli`](../../examples/desktop/README.zh-CN.md)）**：`bleng-desktop serve --http` 在同源 `/` 提供页面静态资源，并通过 `/ws` WebSocket 承载线协议；
- **Tauri 自动化工作台（[`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.zh-CN.md)）**：将其作为 `frontendDist`，直接通过 `transport.ts` 切换为 `@blengine/tauri-bleng` 进程内调用，复用同一套 DOM 控件与 `data-testid` 场景机器表面。

> 注：最小快速开始示例 [`examples/tauri-quickstart`](../../examples/tauri-quickstart/README.zh-CN.md) 刻意使用自带的精简 `ui/`，不嵌入本工作台。

## 组件与样式

Astryx 保留 Dashboard 主题、卡片和表单控件。浏览器与 Tauri 使用[共享 React Strict DOM 组件](../workbench-ui/README.zh-CN.md)
展示扫描阶段、设备结果、GATT 行与操作。场景页与 RN 正式宿主共享导航、会话快照、命令行、状态和证据展示，
输入框保留 DOM 控件。常规 Dashboard 的实时适配器数据不当作初始化快照。
过滤器、当前连接、GATT 会话及属性 ID 的绑定仍由 Dashboard 负责。

Vite 8 用 `@vitejs/plugin-react` v6 和 Oxc 启用 React Compiler。Astryx 现有的 StyleX 编译流程
识别 `react-strict-dom` 的 `css` 导出，把 Web 入口的默认样式和共享 `css.create` 一起抽取到外链 CSS。
开发预打包与 Vitest SSR 外部化均排除 RSD，避免跳过编译。`holdUntilCrawlEnd: false` 让 RSD 在开发冷启动
扫描依赖时就能加载优化后的 React JSX 运行时。pnpm 工作区复用 Astryx 的 StyleX 版本，
并将本次 Web 构建不用的原生渲染器 peer 标为可选。`src/styles.css` 负责页面布局和 Web 多行读数换行。
构建指纹覆盖 `frontends/workbench-ui/` 的 `package.json` 与 `src/`。

## 开发与构建

```sh
# 从仓库根目录一键构建并写入输入内容指纹印章（dist/ui-build.json）：
pixi run just desktop::web
pixi run just desktop::web-stale   # 校验已构建的 dist/ 是否与当前源码一致
pixi run just desktop::web-test    # 运行 Vitest 单元与协议帧还原测试

# 本地热更新联调（需先启动 bleng-desktop serve --http 127.0.0.1:7654）：
cd frontends/dashboard
pnpm install
pnpm run dev
```

## 核心工程约束

- **严格零内联脚本与零内联样式（CSP 安全）**：守护进程启用严格的 `default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'`。StyleX 以构建期静态 CSS 输出（`runtimeInjection: false`），禁止手写 `style={{...}}` 或引入任何运行时注入 `<style>` 的 CSS-in-JS 库。
- **`data-testid` 是自动化场景契约**：所有场景计划（`tests/scenes/*.json`）均通过固定的 `data-testid` 定位控件，重命名但未同步更新计划会在 `test_scene_plans.py` 门禁直接报错。
- **单一传输接缝（`src/transport.ts`）**：全工程只有 `transport.ts` 感知底层走的是浏览器 WebSocket 还是 Tauri `invoke`，所有 React 组件与状态归约器（reducer）完全与传输层解耦。

```mermaid
flowchart LR
    Src["Dashboard React + Astryx"] -->|"vite build + 内容指纹"| Dist["dist/ + ui-build.json"]
    Dist -->|"build.rs 静态嵌入"| CLI["bleng-desktop serve --http"]
    Dist -->|"frontendDist"| TW["Tauri 自动化工作台"]
    Src --> Seam["src/transport.ts 唯一传输接缝"]
    Seam -->|"浏览器 (#token)"| WS["WebSocket (/ws)"]
    Seam -->|"__TAURI_INTERNALS__"| IPC["@blengine/tauri-bleng invoke"]
```
