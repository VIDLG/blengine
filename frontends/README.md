# Frontends (`frontends/`)

[English](README.md) · [简体中文](README.zh-CN.md)

Shared UI and scene-harness primitives consumed by BLEngine hosts. Frontends depend only on
`crates/` and `integrations/` (never on `examples/` or `tests/consumers/`); enforced by
`tools/tests/test_layering.py`.

| Directory | Role |
| --- | --- |
| [`dashboard/`](dashboard/README.md) | React + TypeScript + Astryx BLE workbench UI. Built into `dashboard/dist/` and embedded by both the desktop daemon (`examples/desktop/cli`) and the Tauri workbench (`tests/consumers/tauri-bleng`). |
| [`scene-contract/`](scene-contract/README.md) | Framework-neutral TypeScript vocabulary shared across the Tauri WebView, React Native, and Flutter (via mechanical parity tests) in-process RF scene harnesses (`ids`, `scanFilter`, `runStatus`, `actionLedger`, `gattProjection`). |

Minimal samples (such as `examples/tauri-quickstart/ui/`) intentionally keep their own tiny UI
instead of embedding `frontends/dashboard` so sample integrators never inherit test-host
scaffolding.

```mermaid
flowchart TD
    subgraph Hosts["Downstream Hosts (examples/ & tests/consumers/)"]
        CLI["bleng-desktop serve"]
        TW["Tauri Workbench"]
        RNW["RN Formal Host"]
        FLW["Flutter Workbench"]
    end

    subgraph Shared["frontends/"]
        DASH["frontends/dashboard"]
        SC["frontends/scene-contract"]
    end

    CLI -->|"embeds dist/ (WS)"| DASH
    TW -->|"embeds dist/ (Tauri IPC)"| DASH
    TW --> SC
    RNW --> SC
    FLW -.->|"test_workbench_ids.py parity"| SC
    DASH -->|"types"| Wire["bleng-wire & tauri-bleng"]
```
