# `crates/` — the library tier

[English](README.md) · [简体中文](README.zh-CN.md)

Start with the [maintainer handbook](../docs/architecture/README.md) and the [read exercise](../docs/architecture/read-path.md) to connect the contract, engine and callbacks.

The engine and its delivery libraries share one BLE contract. `tools/tests/test_layering.py`
checks the Cargo dependency boundaries, including dependencies between L3 libraries.

| Layer | Crate | Owns | Does **not** own |
|---|---|---|---|
| **L0** | [`bleng-core`](bleng-core/README.md) | canonical BLE contract (commands, DTOs, events, errors, UUIDs, GATT topology), `BleBackend` trait, `BackendGate` + `BackendEventIngressHandle`, shared failure/observation vocabulary (`OperationKind`, `FailureDomain`, `OperationFailure`, `ConnectionEndReason`, `NotificationEndReason`, `CompanionPresence`), optional `wire`/`ts` helpers (`ScanFilters`, `ScanState`, internal [`@blengine/bleng-core`](bleng-core/ts/README.md) types for wire and dashboard) | a runtime, workers, timers, mailboxes, canonical BLE state |
| **L0** | [`bleng-backend-kit`](bleng-backend-kit/README.md) | shared backend primitives (`OperationLane`, `WatchdogSlot`, `ProcessLease`, scan predicates, locked-state delivery) reused by `backends/{apple,android}` | platform radio APIs (`CoreBluetooth`, Android BLE) |
| **L2** | [`bleng`](bleng/README.md) | the unified Tokio-native Bleng engine over a backend: `begin_*` submission, typed `Operation<T>` + `CancelHandle` handles (`wait`/`cancel`), bounded observation lanes, unified failure projection (`failure.rs`), optional `provider` (`BackendChoice`), resource-zero `shutdown()` | transport, clients, FFI retention |
| **L3a** | [`bleng-ffi`](bleng-ffi/README.md) | the sole foreign FFI image exporting strictly `bleng_core` (pure DTOs) + `bleng_ffi` (`Central` facade, `CentralFfiError`, `Central*` views, `Foreign*` records) plus native retention glue (`CentralLifetime` / `bleng_central_retain` / `bleng_central_retire`) | RN JS / Dart code, integrators, Apple/Android app shells |
| **L3b** | [`bleng-wire`](bleng-wire/README.md) | **the** daemon wire protocol (`ClientRequest`/`ServerFrame`), JSON codec, wire-only enums, and the internal `@blengine/bleng-wire` TypeScript schema | BLE logic, Tauri plugin IPC |
| **L3b** | [`bleng-server`](bleng-server/README.md) | the local daemon server: leases/grace/reattach, carriers (UDS, stdio, loopback HTTP+WS), per-client bounded queues, fan-out, and universal operation cancellation | BLE logic, a dashboard, a second dispatch |
| **L3b** | [`bleng-client`](bleng-client/src/lib.rs) | `Channel` for a Unix socket or private transport and the `hello` handshake; `Session` for typed one-shot flows such as status, discovery and GATT | server lease policy, CLI parsing, MCP tools |
| **L3b** | [`bleng-mcp`](bleng-mcp/src/lib.rs) | `rmcp` stdio tools, lease-scoped references, service and write permissions, operation tickets | a second transport implementation, a standalone binary or RF acceptance |

[`apps/bleng-cli`](../apps/bleng-cli/README.md) assembles these libraries into one `bleng-desktop` executable (Cargo package `bleng-desktop-cli`). `mcp` speaks MCP, while `serve --stdio` speaks framed `bleng-wire`. Standard builds omit lab flags.

Not in this tier: [`backends/`](../backends/README.md) (`apple`, `android`, `in-memory`),
[`integrations/`](../integrations/README.md) (React Native, Flutter & Tauri framework adapters),
[`frontends/`](../frontends/README.md) (shared dashboard & scene contract), [`examples/`](../examples/README.md) (runnable samples),
[`testkits/`](../testkits/README.md) (`bleng-testkit`), [`tests/`](../tests/README.md) (lanes and consumers).

## The dependency rule

```mermaid
flowchart TD
    subgraph L3["L3: Foreign FFI & Local Daemon"]
        FFI["bleng-ffi"]
        SRV["bleng-server"]
        WIRE["bleng-wire"]
        CLIENT["bleng-client"]
        MCP["bleng-mcp"]
    end

    subgraph L2["L2: Unified Async Engine"]
        ENG["bleng"]
    end

    subgraph L1["L1: Platform Backends (../backends/)"]
        APL["backends/apple"]
        AND["backends/android"]
        MEM["backends/in-memory"]
    end

    subgraph L0["L0: Contract & Shared Primitives"]
        CORE["bleng-core"]
        KIT["bleng-backend-kit"]
    end

    FFI --> ENG
    FFI --> CORE
    MCP --> CLIENT
    MCP --> WIRE
    CLIENT --> SRV
    CLIENT --> WIRE
    CLIENT --> CORE
    SRV --> ENG
    SRV --> WIRE
    WIRE --> CORE

    ENG -.->|"optional provider"| APL
    ENG -.->|"optional provider"| AND
    ENG -.->|"optional provider"| MEM
    ENG --> CORE

    APL --> CORE
    APL --> KIT
    AND --> CORE
    AND --> KIT
    MEM --> CORE
    KIT --> CORE
```

- `backends/*` depend **only** on `crates/bleng-core` and `crates/bleng-backend-kit`.
- `integrations/tauri-plugin-bleng` depends on `crates/bleng` and `crates/bleng-core` — **never** on `crates/bleng-wire` or `crates/bleng-server`.
- `testkits/bleng-testkit` is reachable from `crates/*` **only** via `[dev-dependencies]`.

## Proof, not prose

Each crate has its own tests next to the code, plus integration tests where a process boundary
exists. The freeze tier (`bleng_core` DTOs + `bleng_ffi`) has six reviewed snapshots under
`api-snapshots/` (`bleng-core-{rust,kotlin,swift}.txt` and `bleng-{rust,kotlin,swift}.txt`); nothing
else in this folder is a frozen foreign contract, and none of these crates is published to crates.io.
