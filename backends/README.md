# `backends/` — platform and simulated BLE backends

[English](README.md) · [简体中文](README.zh-CN.md)

Every backend implements [`bleng_core::BleBackend`](../crates/bleng-core/src/backend.rs) using the
shared primitives in [`crates/bleng-backend-kit`](../crates/bleng-backend-kit/README.md). No backend
owns a Tokio runtime, client protocol, or framework adapter; `tools/tests/test_layering.py` enforces
that `backends/*` depend strictly on `bleng-core` and `bleng-backend-kit`.

| Directory | Crate | Target | Role |
|---|---|---|---|
| [`apple/`](apple/README.md) | `bleng-backend-apple` | macOS + iOS | Production CoreBluetooth backend via `objc2` |
| [`android/`](android/README.md) | `bleng-backend-android` | Android (API 31+) | Production Android BLE backend behind `dev.blengine.bleng.rust.BlengSeam` |
| [`in-memory/`](in-memory/README.md) | `bleng-backend-in-memory` | Host / Any | Deterministic simulated radio (`FakeBackend`) for offline gates and simulator lanes |

```mermaid
flowchart TD
    subgraph L1["L1: BleBackend Implementations"]
        APL["backends/apple (objc2)"]
        AND["backends/android (JNI)"]
        MEM["backends/in-memory"]
    end

    subgraph L0Kit["L0: crates/bleng-backend-kit"]
        LANE["OperationLane"]
        DOG["WatchdogSlot"]
        LEASE["ProcessLease"]
        SH["Shared Mutex & Scan"]
    end

    subgraph L0Core["L0: crates/bleng-core"]
        TRAIT["BleBackend & Ingress"]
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
