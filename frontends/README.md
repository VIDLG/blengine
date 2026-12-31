# Frontends (`frontends/`)

[English](README.md) · [简体中文](README.zh-CN.md)

Shared UI and scene-harness primitives consumed by BLEngine hosts. Frontends depend only on
`crates/` and `integrations/` (never on `apps/`, `examples/` or `tests/consumers/`); enforced by
`tools/tests/test_layering.py`.

| Directory | Role |
| --- | --- |
| [`workbench-ui/`](workbench-ui/README.md) | React Strict DOM controls and views shared by the RN quickstart, RN host and Dashboard. Owners, permissions and transports remain host-specific. |
| [`dashboard/`](dashboard/README.md) | React + TypeScript + Astryx BLE workbench UI. Built into `dashboard/dist/` and embedded by both the [desktop CLI](../apps/bleng-cli/README.md) and the Tauri workbench (`tests/consumers/tauri-bleng`). |
| [`scene-contract/`](scene-contract/README.md) | Framework-neutral TypeScript vocabulary shared across the Tauri WebView, React Native, and Flutter (via mechanical parity tests) in-process RF scene harnesses (`ids`, `scanFilter`, `runStatus`, `actionLedger`, `gattProjection`). |

Minimal samples (such as `examples/tauri-quickstart/ui/`) intentionally keep their own tiny UI
instead of embedding `frontends/dashboard` so sample integrators never inherit test-host
scaffolding.

```mermaid
flowchart TD
    subgraph Hosts["Downstream Hosts (apps/, examples/ & tests/consumers/)"]
        CLI["bleng-desktop serve"]
        TW["Tauri Workbench"]
        RNW["RN Formal Host"]
        FLW["Flutter Workbench"]
    end

    subgraph Shared["frontends/"]
        DASH["frontends/dashboard"]
        SC["frontends/scene-contract"]
        UI["frontends/workbench-ui"]
    end

    CLI -->|"embeds dist/ (WS)"| DASH
    TW -->|"embeds dist/ (Tauri IPC)"| DASH
    TW --> SC
    RNW --> SC
    RNW --> UI
    DASH --> UI
    QS["RN quickstart"] --> UI
    FLW -.->|"test_workbench_ids.py parity"| SC
    DASH -->|"types"| Wire["bleng-wire & tauri-bleng"]
```
