# BLEngine 共享工作台面板（`frontends/dashboard/`）

[English](README.md) · [简体中文](README.zh-CN.md)

基于 **React 19 + TypeScript + Astryx/StyleX**（默认启用 **React Compiler**）构建的共享 BLE 工作台前端界面。本包自身只生产静态资源 `dist/`，由两个宿主在编译期嵌入复用：

- **桌面守护进程（[`examples/desktop/cli`](../../examples/desktop/README.zh-CN.md)）**：`bleng-desktop serve --http` 在同源 `/` 提供页面静态资源，并通过 `/ws` WebSocket 承载线协议；
- **Tauri 自动化工作台（[`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.zh-CN.md)）**：将其作为 `frontendDist`，直接通过 `transport.ts` 切换为 `@blengine/tauri-bleng` 进程内调用，复用同一套 DOM 控件与 `data-testid` 场景机器表面。

> 注：最小快速开始示例 [`examples/tauri-quickstart`](../../examples/tauri-quickstart/README.zh-CN.md) 刻意使用自带的精简 `ui/`，不嵌入本工作台。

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
