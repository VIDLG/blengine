# `frontends/scene-contract` — shared UI scene contract

[English](README.md) · [简体中文](README.zh-CN.md)

Framework-neutral TypeScript contract shared across BLEngine's in-process RF workbenches so one
declarative scene plan (`tools/rf/plans.py`) drives React Native, Tauri, and Flutter identically:

| File | Responsibility |
|---|---|
| `scanView.ts`, `scanControls.ts`, `scanResults.ts` | Pure state projections and control predicates shared by RN and Tauri. Handles, asynchronous submission, cancellation and owner retirement remain in each host. |
| `ids.ts` | Canonical pinned machine-surface control and status node identifiers (`formal-host-title`, `run-status`, `action-ledger`, `start-scan`, `connect-peripheral`, …), mechanically checked against Python and Flutter (`tools/tests/rf/test_workbench_ids.py`). |
| `runStatus.ts` | Single-node `key=value;...` scalar projection encoder matching `tools/rf/run_status.py`. |
| `actionLedger.ts` | Bounded `omitted=<n>` + `seq|action|result|detail` ledger encoder matching `tools/rf/action_ledger.py`. |
| `scanFilter.ts` | 128-bit UUID parsing, hex payload formatting, CCCD/CUD constants, and canonical failure summary formatting. |
| `gattProjection.ts` | Discovered GATT characteristic resolution (`none` / `invalid` / `ambiguous` / `one`) and capability-label projection. |
