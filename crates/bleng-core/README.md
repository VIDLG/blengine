# `bleng-core` — the canonical BLE contract, gate, and shared facts

[English](README.md) · [简体中文](README.zh-CN.md)

The bottom (L0) of the architecture. Everything above it (`bleng-backend-kit`, `backends/*`,
`bleng`, `bleng-ffi`, `bleng-wire`, and every adapter) speaks these types; nothing
here knows about Tokio, workers, timers, transports, or platform SDKs.

```mermaid
flowchart LR
    subgraph Engine["Upper Layers (L2 / L3)"]
        L2["bleng engine"]
        FFI["bleng-ffi (ffi)"]
        WIRE["bleng-wire (wire)"]
        TS["@blengine/bleng-core"]
    end

    subgraph Core["L0: crates/bleng-core"]
        DTO["contract/ DTOs"]
        GATE["BackendGate"]
        ING["BackendEventIngressHandle"]
    end

    subgraph L1["L1: backends/*"]
        BE["impl BleBackend"]
    end

    L2 -->|"dispatch"| GATE
    GATE --> BE
    BE -->|"push BleEvent"| ING
    ING --> L2
    DTO --> FFI
    DTO --> WIRE
    DTO --> TS
```

| Module | Responsibility |
|---|---|
| `src/contract/` | Commands, DTOs, events, `BackendError`, opaque `u64` IDs, GATT topology, `OperationFailure`, end reasons |
| `src/backend.rs` | `BleBackend` trait implemented by `backends/{apple,android,in-memory}` |
| `src/gate.rs` | Synchronous `BackendGate` enforcing input bounds before backend dispatch |
| `src/ingress.rs` | `BackendEventIngressHandle` & `BleEventSink` returning events upward |
| `src/wire.rs` + `ts/` | Optional `wire` / `ts` serde & `ts-rs` projections (`ScanFilters`, Base64, `ts/index.ts`) |

**It owns:**

- the command/DTO/event/error vocabulary (`src/contract/`), opaque `u64` id newtypes, GATT topology
  shape, and adapter/authorization states;
- the shared observation & failure vocabulary (`OperationKind`, `FailureDomain`, `OperationFailure`,
  `ConnectionEndReason`, `NotificationEndReason`, `CompanionPresence`);
- `BleBackend`, the synchronous `BackendGate` (`src/gate.rs`), and the event ingress boundary
  (`BackendEventIngressHandle`, `BleEventSink` in `src/ingress.rs`);
- behind optional `wire` / `ts` features: serde/ts-rs projections, `ScanFilters`, `ScanState`, ID
  parsers, base64 helpers (`src/wire.rs`), and the internal [`@blengine/bleng-core`](ts/README.md)
  TypeScript source (`ts/index.ts`) shared by wire and dashboard. The Tauri guest bundles its
  generated types without a separate core package.

**It does not own:** an async runtime, workers, timers, mailboxes, canonical BLE state bookkeeping,
or any client/transport. `BackendGate` is a synchronous validation and dispatch gate, not a runtime.

## Contract status

**Freeze tier.** The public UniFFI DTO shape (`feature = "ffi"`) is snapshotted in
`api-snapshots/bleng-core-{rust,kotlin,swift}.txt` and verified by `just binding snapshot-check`.
The TypeScript model in `ts/index.ts` is gated byte-for-byte by `cargo test -p bleng-core --features ts`.
