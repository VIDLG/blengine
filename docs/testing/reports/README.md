# Testing reports

This directory is a date-prefixed evidence ledger organized by month (`YYYY-MM/`). Each report records the exact candidate, host/device/fixture context, observed result, failures, cleanup state, and remaining limits for one validation attempt or review checkpoint.

## Layout

- `2026-08/` through `2026-12/`: chronological monthly buckets containing `YYYY-MM-DD-<topic>.md` reports.
- Reports stay chronological within each month and are never rewritten to make an earlier candidate appear to have passed. A later report may supersede a conclusion for a new candidate, while original facts and failures remain historical evidence.

## How to use reports

- Use [`.plan/PLAN.md`](../../../.plan/PLAN.md) for normative requirements, phase gates, and acceptance conditions.
- Use [`AGENTS.md`](../../../AGENTS.md) for the maintained evidence navigation and current working boundaries.
- Use [`../README.md`](../README.md) for execution commands and test-layer ownership.
- Treat `passed`, `failed`, `blocked`, `pending`, and `unverified` as scoped to the recorded artifact, host, platform, fixture, and session.
- Do not infer a release, ABI, platform, RF, or cleanup gate from a report outside its recorded scope.

New reports should be placed under `docs/testing/reports/YYYY-MM/YYYY-MM-DD-<slug>.md`, link to the relevant implementation/research entry points, and preserve primary failures separately from cleanup or infrastructure failures. Do not copy an entire report into a second summary document; update the appropriate navigation pointer when a current entry changes.
