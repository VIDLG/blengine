# Freeze closed loop: a mechanical checklist + an offline runner (2026-11-27)

Candidate evidence for the ABI-freeze readiness gate. Offline only; the device half is printed, not
executed here (no phones/DKs in this run).

## What this adds

The freeze needs one complete run on one candidate, but that run is device-gated and was only
described in prose (`abi-freeze-readiness.md` §4 step 2). This slice makes the checklist mechanical
and gives the offline portion a single command.

- `tools/freeze_closed_loop.py` — one ordered `STEPS` table (offline → artifacts → device) plus:
  - `plan` — the ordered checklist, Markdown by default, `--json` for a machine.
  - `offline` — runs **only** the offline steps, stopping at the first failure.
  - `init` — writes a config template (each gated step's argv left `null`).
  - `run --config <file>` — **dry-run** by default (prints the exact command per step); only
    `--execute` runs, and it fails closed on any unresolved step, records skips as `incomplete`,
    stops at the first failure, and writes a summary JSON (plus a formal report when `--report`
    is given).
  - `report --summary <json> --out <md> [--artifacts <json>]` — re-render the formal closed-loop
    report from a summary, merging an optional label→value artifacts table.
  - Artifact **auto-collection**: after a run it sha256-hashes the Android APKs (when built here)
    and every `artifacts_from_files` entry (a missing one becomes `<missing: path>`), and merges
    `artifacts` literals (device serials, Peripheral identity) — so the report is not left with a
    hand-copied digest.
- `just/freeze/mod.just` — `freeze::closed-loop`, `-json`, `-offline`, `-init`, `-dry-run`,
  `-execute`, `-report`.
- `docs/research/cross-cutting/abi-freeze-closed-loop-runbook.md` — prerequisites, the ordered
  commands, the fingerprint table to record, and the verdict rules (same candidate, skip ≠ pass,
  `host_gate` separate).
- `tools/tests/test_freeze_closed_loop.py` — 8 tests: unique keys; offline→artifacts→device order;
  the offline set is exactly the CI-candidate gates; only device steps carry an argument hint; the
  JSON plan is an ordered well-formed list; the Markdown lists every step; `offline` never reaches a
  non-offline step and stops at the first failure.
- `abi-freeze-readiness.md` §4 step 2 now points at the runbook and the recipes.

## Why device steps are not silent

The device/artifact steps drive real phones, radio, permissions and the DK, and each lane owns its
own flags (contract/profile/peer). The repository forbids silent device, radio, permission or
firmware actions, so the runner **prints** the full plan by default and only executes from an
explicit `--config` + `--execute`. It fails closed on any unresolved step and records any `skip` as
`incomplete` — a skipped device step is documented as **not** a pass.

## Evidence

- `pixi run just freeze::closed-loop-offline` → `offline=passed` (snapshots `verified 3` /
  `verified 6` + 32 snapshot tests; `freeze_inventory=fresh`; api-docs 6 tests; quickstart passed).
- Controlled executor, real run with every device/artifact step skipped:
  `run --config <all-skipped> --execute` → offline steps `passed` (blehub 2.4 s, bleng 88.9 s,
  inventory 0.06 s, api-docs 0.07 s, quickstart 0.5 s), the 13 gated steps `skipped`,
  `verdict=incomplete`, summary written under `.work/freeze-closed-loop/<ts>/summary.json`.
- `pixi run python -m unittest tools.tests.test_freeze_closed_loop` → **21 passed** (plan order,
  offline set, hints, JSON, dry-run rendering, fail-closed execute, stop-on-failure,
  skip→incomplete, report rendering, malformed-summary refusal, artifact hashing/missing notes,
  report↔artifact merge).
- Full `tools/tests` → **1104 passed (1 skipped)** (was 1101; +3).
- `pixi run just freeze::closed-loop` renders the ordered checklist; `just --fmt --check` parses the
  new `freeze` module; ruff clean.

## Not proven

- No device/artifact gate was executed this run: there were no phones/DKs. The runbook is the
  checklist to run them when hardware is ready; the executor's real `--execute` path was exercised
  with every device step skipped (offline real, skips recorded, verdict `incomplete`), so the
  success path against real hardware is still unverified.
- The config's per-step argv is only checked for shape (a list of strings), not against each lane's
  `--help`; a wrong flag is still the lane's own error, surfaced at run time.
