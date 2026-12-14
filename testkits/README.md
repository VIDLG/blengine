# `testkits/` — test doubles and test support

[English](README.md) · [简体中文](README.zh-CN.md)

A **testkit** is reusable support code for tests: the doubles, fixtures, and contract probes that
several crates and lanes share. This tier exists so that code has an honest home — it is neither a
product library (`crates/`), nor an adapter (`integrations/`), nor a test lane (`tests/`).

| Entry | What it is | Who may use it |
|---|---|---|
| [`bleng-testkit`](bleng-testkit/README.md) | Rust `BleBackend` scripted scenarios (`ScenarioBackend`), conformance prober (`BackendConformanceTracker`), and re-export of `backends/in-memory` | engine crates as **`[dev-dependencies]`** |
| [`facade-contract.json`](facade-contract.json) | Shared timeout, MTU, failure and cancellation vectors | RN, Flutter and Tauri facade tests only (`pixi run just test::facade-contract`) |

## Why a dedicated `testkits/` tier

Cargo has no built-in tier concept, so `tools/tests/test_layering.py` enforces three structural
guarantees directly on the declared Cargo dependency graph:

1. **No package tier reaches `tests/`.** `crates/`, `backends/`, `integrations/`, and `frontends/`
   never depend on `tests/`. Shared Rust test doubles live here instead.
2. **Dev-only by default.** Library crates may depend on `bleng-testkit` **only** under
   `[dev-dependencies]`, ensuring `cargo build` for any production artifact never compiles or links
   a test double. Samples (`examples/*`) and explicit opt-in dev features (`dev-fake-backend`) are
   the only non-dev consumers, and both are explicitly guarded.
3. **Downward-only dependencies.** A testkit depends only on `crates/`, `backends/in-memory`, and
   other testkits — never on carriers, apps, or consumers.

## Nothing here is RF evidence

A testkit runs without hardware. Passing a test suite that uses `bleng-testkit` proves contract
linearization, dispatch, cancellation accounting, and bounded lane delivery — never a real Bluetooth
controller, OS stack, or physical peer.
