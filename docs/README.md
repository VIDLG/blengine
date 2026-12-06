# BLEngine documentation

This directory is organized by document responsibility. The approved architecture and phase gates remain in [`.plan/PLAN.md`](../.plan/PLAN.md); this directory does not create a second plan.

## Sections

- [`architecture/`](architecture/): stable, durable architecture descriptions covering long-lived ownership, layering, lifecycle, and recovery boundaries.
- [`research/`](research/): project-authored design research, ABI freeze artifacts, integration boundaries, and implementation decisions supporting `.plan/PLAN.md`.
- [`testing/`](testing/): maintained execution guides for deterministic, desktop/Tauri, Apple, Android, and mobile scene validation.
- [`testing/reports/`](testing/reports/): date-prefixed candidate evidence ledger grouped by month (`YYYY-MM/`). Reports record scoped observations and failures, not a second set of requirements.
- [`platform-api-reference/`](platform-api-reference/): generated snapshots of official platform BLE API documentation (Apple, Android, Windows, BlueZ). Evidence sources, not BLEngine public API definitions.

## Current entry points

- Product and phase authority: [`.plan/PLAN.md`](../.plan/PLAN.md)
- Working rules and evidence navigation: [`AGENTS.md`](../AGENTS.md)
- Stable recovery architecture: [`architecture/bleng-recovery.md`](architecture/bleng-recovery.md)
- BLeng runtime review tutorial: [`research/bleng/bleng-runtime-review-tutorial-2026-10-30.zh-CN.md`](research/bleng/bleng-runtime-review-tutorial-2026-10-30.zh-CN.md)
- ABI freeze readiness & runbook: [`research/abi-freeze/abi-freeze-readiness.md`](research/abi-freeze/abi-freeze-readiness.md), [`research/abi-freeze/abi-freeze-closed-loop-runbook.md`](research/abi-freeze/abi-freeze-closed-loop-runbook.md)
- Test execution: [`testing/README.md`](testing/README.md)
- Candidate evidence index: [`testing/reports/README.md`](testing/reports/README.md)
