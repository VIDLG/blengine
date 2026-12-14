# `bleng-backend-kit` — shared backend primitives

[English](README.md) · [简体中文](README.zh-CN.md)

Reusable mechanical primitives shared by [`backends/apple`](../../backends/apple/README.md) and
[`backends/android`](../../backends/android/README.md), with zero platform SDK dependencies.

| Module | Responsibility |
|---|---|
| `lane` | Per-link serialized `OperationLane` and queued-cancellation accounting |
| `notifications` | Check characteristic reads and subscription changes against active routes and pending I/O, select modes and identify the CCCD |
| `lease` | `ProcessLease`: one controller owner per process |
| `scan` | Canonical advertisement filter predicates (`ScanOptions` matching) |
| `shared` | `Shared<State>` mutex wrapper collecting `BleEvent`s under lock and delivering outside lock |
| `timer` | Immediate-disarm `WatchdogSlot` and deadline thread |
