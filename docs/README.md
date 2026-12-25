# BLEngine documentation

[English](README.md) · [简体中文](README.zh-CN.md)

This directory is organized by document responsibility. The approved architecture and phase gates
remain in [`.plan/PLAN.md`](../.plan/PLAN.md); this directory does not create a second plan.

## Sections

- [`architecture/`](architecture/README.md): stable, durable architecture descriptions covering long-lived ownership, layering, lifecycle, and recovery boundaries.
- [`research/`](research/README.md): project-authored design research, ABI freeze artifacts, integration boundaries, and implementation decisions supporting `.plan/PLAN.md`.
- [`testing/`](testing/README.md): maintained execution guides for deterministic, desktop/Tauri, Apple, Android, React Native, and Flutter mobile scene validation.
- [`testing/reports/`](testing/reports/README.md): date-prefixed candidate evidence ledger grouped by month (`YYYY-MM/`). Reports record scoped observations and failures, not a second set of requirements.
- [`platform-api-reference/`](platform-api-reference/README.md): generated snapshots of official platform BLE API documentation (Apple, Android, Windows, BlueZ). Evidence sources, not BLEngine public API definitions.

## Current entry points

- Product and phase authority: [`.plan/PLAN.md`](../.plan/PLAN.md)
- Working rules and evidence navigation: [`AGENTS.md`](../AGENTS.md)
- [Maintainer handbook](architecture/README.md) · [Trace a read](architecture/read-path.md) · [Changes and debugging](architecture/maintenance.md)
- Historical `Bleng` runtime walkthrough: [`research/bleng/bleng-runtime-review-tutorial-2026-10-30.zh-CN.md`](research/bleng/bleng-runtime-review-tutorial-2026-10-30.zh-CN.md)
- ABI freeze readiness & runbook: [`research/abi-freeze/abi-freeze-readiness.md`](research/abi-freeze/abi-freeze-readiness.md), [`research/abi-freeze/abi-freeze-closed-loop-runbook.md`](research/abi-freeze/abi-freeze-closed-loop-runbook.md)
- Release runbook: [`research/integrations/packaging.md` §6](research/integrations/packaging.md#6-发版要求与流程)
- Flutter integration architecture: [`research/integrations/flutter-integration-assessment.md`](research/integrations/flutter-integration-assessment.md)
- Test execution guide: [`testing/README.md`](testing/README.md) · [`testing/README.zh-CN.md`](testing/README.zh-CN.md)
- Candidate evidence index: [`testing/reports/README.md`](testing/reports/README.md) · [`testing/reports/README.zh-CN.md`](testing/reports/README.zh-CN.md)
