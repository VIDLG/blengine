# Testing reports

[English](README.md) · [简体中文](README.zh-CN.md)

This directory is a date-prefixed evidence ledger organized by month (`YYYY-MM/`). Each report
records the exact candidate, host/device/fixture context, observed result, failures, cleanup state,
and remaining limits for one validation attempt or review checkpoint.

## Layout

- `2026-08/` through `2027-01/`: chronological monthly buckets containing `YYYY-MM-DD-<topic>.md` reports.
- Reports stay chronological within each month and are never rewritten to make an earlier candidate
  appear to have passed. A later report may supersede a conclusion for a new candidate, while
  original facts and failures remain historical evidence.

## How to use reports

- [0.6.0 native MCP candidate](2027-01/2027-01-01-mcp-native.md): `ble_*`, wire v13, DSH on DK-A, and separate write/subscription verification.

- [0.6.0 desktop product archive](2027-01/2027-01-01-desktop-cli.md): extracted CLI, DSH plugin, Rust client and scoped Apple BLE smoke.

- [0.6.0 local candidate](2026-12/2026-12-31-0.6.0-candidate.md) · [six full session pins](2026-12/2026-12-31-0.6.0-candidate.json). New runs with the nrfix 0.4.0 host and Rust MCP replay.

- [2026-12-31 workbench and DK RF candidate](2026-12/2026-12-31-workbench-rf.md) · [six full session pins](2026-12/2026-12-31-workbench-rf.json). Includes the original failures, the iOS continuity limit and MCP replay.

- Use [`.plan/PLAN.md`](../../../.plan/PLAN.md) for normative requirements, phase gates, and acceptance conditions.
- Use [`AGENTS.md`](../../../AGENTS.md) for the maintained evidence navigation and current working boundaries.
- Use [`../README.md`](../README.md) for execution commands and test-layer ownership.
- The [2026-12-20 desktop native fixture report](2026-12/2026-12-20-managed-desktop-native.md) covers Apple workbench write/CCC rejection, passive-disconnect/END_LINK and two-peer scenes; remaining desktop-specific soak is still separate.
- The [2026-12-21 native peer-loss report](2026-12/2026-12-21-native-desktop-peer-loss.md) records fresh Rust DK A/B GAP_DISCONNECT evidence with unrequested Central end, survivor readback and zero-resource cleanup.
- The [2026-12-21 Zephyr retirement handoff](2026-12/2026-12-21-zephyr-retirement-handoff.md) is the current BLEngine continuation point, including native/reference routing and remaining gates.
- Start with the [2026-12-20 managed speed report](2026-12/2026-12-20-managed-speed.md) for the current six-host quick/full timings; its [quick index](2026-12/2026-12-20-managed-quick.json) and [full index](2026-12/2026-12-20-managed-speed.json) are independently replayable.
- Treat `passed`, `failed`, `blocked`, `pending`, and `unverified` as scoped to the recorded artifact, host, platform, fixture, and session.
- Do not infer a release, ABI, platform, RF, or cleanup gate from a report outside its recorded scope.
