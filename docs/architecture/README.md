# Architecture

[English](README.md) · [简体中文](README.zh-CN.md)

This directory contains stable architecture descriptions for maintained BLEngine components. A
document belongs here when it describes long-lived ownership, layering, lifecycle, or recovery
boundaries rather than one candidate run or an exploratory comparison.

The approved 4-layer architecture (`bleng-core` / `bleng-backend-kit` → `backends/*` → `bleng` →
`bleng-ffi` / `bleng-wire` / `bleng-server` / `integrations/*`), public contract, phase order, and
exit conditions remain in [`.plan/PLAN.md`](../../.plan/PLAN.md) and [`AGENTS.md`](../../AGENTS.md).
Architecture pages explain that plan; they must not duplicate or silently override it.

## Documents

- [`bleng-recovery.md`](bleng-recovery.md): historical recovery design rationale (written for the
  pre-4-layer `bleng-supervisor` / Nitro generation; superseded by the unified 4-layer
  `crates/bleng` + `ubrn` / `uniffi-dart` + pure-Rust backend architecture in [`.plan/PLAN.md`](../../.plan/PLAN.md)).

Candidate-specific observations belong in [`../testing/reports/`](../testing/reports/README.md).
Design research and dated technical decisions belong in [`../research/`](../research/README.md).
