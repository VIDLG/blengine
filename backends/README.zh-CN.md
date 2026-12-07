# `backends/` — L1 平台原生与模拟蓝牙后端

[English](README.md) · [简体中文](README.zh-CN.md)

本目录包含 BLEngine 架构中的 **L1 后端层**。每个后端实现 [`bleng_core::BleBackend`](../crates/bleng-core/README.zh-CN.md)，并复用 [`crates/bleng-backend-kit`](../crates/bleng-backend-kit/README.zh-CN.md) 提供的串行队列、看门狗、进程租约与广播过滤原语。

任何后端都**不持有** Tokio 运行时、客户端会话协议或上层前端框架胶水；`tools/tests/test_layering.py` 强制保证 `backends/*` 只依赖 L0（`bleng-core` 与 `bleng-backend-kit`）。

| 子目录 | Crate 名称 | 目标平台 | 定位与核心机制 |
|---|---|---|---|
| [`apple/`](apple/README.zh-CN.md) | `bleng-backend-apple` | macOS + iOS | 生产级 Apple 后端：通过纯 Rust `objc2` 直连 `CoreBluetooth`，供桌面 CLI/守护进程、Tauri、React Native iOS 与 Flutter iOS/macOS 共同复用 |
| [`android/`](android/README.zh-CN.md) | `bleng-backend-android` | Android (API 31+) | 生产级 Android 后端：所有状态机与 GATT 调度均在 Rust 内实现，仅通过极薄静态 Java 接缝 `BlengSeam.java` 与系统 `CompanionDeviceService.java` 调用 Framework API |
| [`in-memory/`](in-memory/README.zh-CN.md) | `bleng-backend-in-memory` | 任意宿主机 / 模拟器 | 确定性内存模拟电台（`FakeBackend`）：内置标准外设与连接阻塞/拒绝/被动断链等故障外设，专供离线门禁与无蓝牙硬件环境使用（不构成射频证据） |

```mermaid
flowchart TD
    subgraph L1["L1: 各平台 BleBackend 实现"]
        APL["backends/apple (objc2)"]
        AND["backends/android (JNI)"]
        MEM["backends/in-memory"]
    end

    subgraph L0Kit["L0: crates/bleng-backend-kit 公共原语"]
        LANE["OperationLane 串行队列"]
        DOG["WatchdogSlot 看门狗"]
        LEASE["ProcessLease 进程租约"]
        SH["Shared 锁外投递与扫描谓词"]
    end

    subgraph L0Core["L0: crates/bleng-core 规范契约"]
        TRAIT["BleBackend 与事件回流"]
    end

    APL --> LANE
    APL --> DOG
    APL --> LEASE
    APL --> SH
    AND --> LANE
    AND --> DOG
    AND --> LEASE
    AND --> SH

    APL --> TRAIT
    AND --> TRAIT
    MEM --> TRAIT
```
