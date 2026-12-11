# `tools/react_native/` — React Native 专用宿主构建与准备工具

[English](README.md) · [简体中文](README.zh-CN.md)

本包**仅存放 React Native（及共用 Apple SwiftPM 二进制暂存）**的构建辅助模块：Apple `BlengFfiNative.xcframework` SwiftPM 暂存（`stage_apple.py`）、iOS 消费者 SwiftPM 同步与构建驱动（`ios_consumer.py`）、Android Autolinking 缓存清理（`autolinking_cache.py`）、Quickstart 类型与 React Compiler 编译校验（`quickstart_typecheck.py` / `quickstart_compile.py`）以及 Android 引擎热重载验证驱动（`engine_reload.py`）。

跨框架（React Native / Flutter / Tauri）共享的能力均已下沉至独立的无环底层包（由 `tools/tests/test_layout.py` 强制守卫）：

- `tools/io/`：原子 JSON、SHA-256 快照与子进程超时回收；
- `tools/scenes/`：18 场景目录、协调与回执词表及静态场景 Schema；
- `tools/platform/{android,ios}/`：ADB / CoreDevice 控制、手机射频独占租约、R8 混淆接缝审计与通用宿主↔App 文件 IPC；
- `tools/rf/`：统一移动端真机射频场景内核（`--surface {rn,tauri,flutter} --platform {ios,android}`）与离线证据封存回放。
