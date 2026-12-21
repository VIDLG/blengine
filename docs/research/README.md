# Research

[English](README.md) · [简体中文](README.zh-CN.md)

This directory contains project-authored design research, ABI freeze inventories, integration
boundaries, and dated implementation decisions. It supports the approved
[`.plan/PLAN.md`](../../.plan/PLAN.md) and does not create an independent architecture or release gate.

Read the [maintainer guide](../architecture/README.md) first. Older studies retain the names used by their source revisions. Today `bleng-core` defines the contract, `BackendGate` handles synchronous admission, `Bleng` owns the runtime, and `ObservationRouter` routes events. The backend owns its native handles. Firmware IDs, advertisement names and readback bytes remain part of the fixture protocol.

## Topics

- [`abi-freeze/`](abi-freeze/): human-readable ABI freeze inventory (generated from `api-snapshots/`), review decisions and outstanding checks, readiness checklist, and closed-loop runbook.
- [`bleng/`](bleng/): `Bleng` runtime architecture — actor/reservation model, waiter completion, cleanup ownership, scan reservations, cancellation, native-queue reconciliation, and runtime review tutorial.
- [`cross-cutting/`](cross-cutting/): multi-layer topics spanning backend/FFI seams, testing responsibilities, concurrency cases, device identity, scene plans, and desktop cancellation.
- [`integrations/`](integrations/): packaging layout, package naming, native delivery channels, Tauri / React Native / Flutter adapter boundaries, and FFI lifecycle concurrency.
- [`peripheral/`](peripheral/): nRF52840 Multifunction Fault v2 firmware contract, provider independence, and peripheral ownership.
- [`platform/`](platform/): platform abstraction/compatibility notes, cross-platform command/event contract, CoreBluetooth recovery assessment, Rust Android backend options, and SimpleBLE reference analysis.
- [`react-native/`](react-native/): `ubrn` JSI bridge architecture, iOS scene batching, host tooling and test architecture, scan contract, async operation layer (`BlengOperation` / `run`), TypeDoc site, Workbench architecture, API comparisons, and the [side-by-side competitor cookbook](react-native/api-competitor-cookbook.md).

For dated candidate facts, failures, and unverified limits, use
[`../testing/reports/`](../testing/reports/README.md) rather than adding a chronological log here.
Current maintained entry points are also summarized in [`AGENTS.md`](../../AGENTS.md).
