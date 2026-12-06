# Frontends (`frontends/`)

Shared UI and scene-harness primitives consumed by BLEngine hosts. Frontends depend only on
`crates/` and `integrations/` (never on `examples/` or `tests/consumers/`); enforced by
`tools/tests/test_layering.py`.

| Directory | Role |
| --- | --- |
| [`dashboard/`](dashboard/README.md) | React + TypeScript + Astryx BLE workbench UI. Built into `dashboard/dist/` and embedded by both the desktop daemon (`examples/desktop/cli`) and the Tauri workbench (`tests/consumers/tauri-bleng`). |
| [`scene-contract/`](scene-contract/) | Framework-neutral TypeScript vocabulary shared across the Tauri WebView and React Native in-process RF scene harnesses (`ids`, `scanFilter`, `runStatus`, `actionLedger`, `gattProjection`). |

Minimal samples (such as `examples/tauri-quickstart/ui/`) intentionally keep their own tiny UI
instead of embedding `frontends/dashboard` so sample integrators never inherit test-host
scaffolding.
