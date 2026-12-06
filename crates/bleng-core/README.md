# `bleng-core` — the canonical BLE contract, gate, and shared facts

The bottom (L0) of the architecture. Everything above it (`bleng-backend-kit`, `backends/*`,
`bleng`, `bleng-ffi`, `bleng-wire`, and every adapter) speaks these types; nothing
here knows about Tokio, workers, timers, transports, or platform SDKs.

**It owns:**

- the command/DTO/event/error vocabulary (`src/contract/`), opaque `u64` id newtypes, GATT topology
  shape, and adapter/authorization states;
- the shared observation & failure vocabulary (`OperationKind`, `FailureDomain`, `OperationFailure`,
  `ConnectionEndReason`, `NotificationEndReason`, `CompanionPresence`);
- `BleBackend`, the synchronous `BackendGate` (`src/gate.rs`), and the event ingress boundary
  (`BackendEventIngressHandle`, `BleEventSink` in `src/ingress.rs`);
- behind optional `wire` / `ts` features: serde/ts-rs projections, `ScanFilters`, `ScanState`, ID
  parsers, base64 helpers (`src/wire.rs`), and the checked-in `@blengine/bleng-core` TypeScript
  package (`ts/index.ts`).

**It does not own:** an async runtime, workers, timers, mailboxes, canonical BLE state bookkeeping,
or any client/transport. `BackendGate` is a synchronous validation and dispatch gate, not a runtime.

## Contract status

**Freeze tier.** The public UniFFI DTO shape (`feature = "ffi"`) is snapshotted in
`api-snapshots/bleng-core-{rust,kotlin,swift}.txt` and verified by `just binding snapshot-check`.
The TypeScript model in `ts/index.ts` is gated byte-for-byte by `cargo test -p bleng-core --features ts`.
