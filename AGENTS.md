# AGENTS.md

[English](AGENTS.md) · [简体中文](AGENTS.zh-CN.md)

BLEngine is a Rust multi-layer BLE engine (`bleng-core`/`bleng-backend-kit` →
`backends/*` → `bleng` → `bleng-ffi`/`bleng-wire`/`bleng-server`/`integrations/*`)
plus host integrations and RF tooling. Durable rules and navigation, not a run log.

## Source of truth

1. Current user conversation.
2. This file.
3. [`.plan/PLAN.md`](.plan/PLAN.md) — the single approved plan.
4. `docs/research/`, official evidence, local source, narrow official online material.

Verify code when docs drift and update the owning doc; never create a second plan.
Reports under `docs/testing/reports/` are candidate facts, never requirements. Before
changing an area read [README](README.md), [architecture](docs/architecture/README.md),
[read path](docs/architecture/read-path.md),
[maintenance](docs/architecture/maintenance.md) and
[testing guide](docs/testing/README.md).

## Durable rules

- **Layers/ownership:** L0 `crates/bleng-core` + `crates/bleng-backend-kit` own
  contract/backend infra (no runtime/workers/canonical BLE state); L1 `backends/*`
  implement `BleBackend` using only L0; L2 `crates/bleng` is the runtime; L3 are
  delivery boundaries ([architecture](docs/architecture/README.md)).
  - **Tier edges:** `tools/tests/test_layering.py` enforces them: frontends depend
    on `crates/` + `integrations/` only, dev-only testkits, independent `examples/`
    and `tests/consumers/`, and no package tier depends on `tests/`.
  - **Platforms:** Apple = CoreBluetooth via `objc2`; Android = Rust behind
    `BlengSeam.java`; in-memory is a test double, never RF evidence.
  - **Cross-surface parity:** `tools/abi/parity.py` (`just binding::api-parity`).
- **Contracts:**
  - **Shape:** commands are fire-and-forget; `begin_*` = bounded submission + async
    wait + independent cancel; streams are bounded fail-closed pull cursors.
  - **Invariants:** keep command outcome, resource lifetime and observation delivery
    distinct; failures project from [`failure.rs`](crates/bleng/src/failure.rs).
    Never weaken the
    identity/lease/deadline/permission/error/watchdog/rollback/cleanup/sealed-failure
    contracts to pass tests.
  - **Read path:** native FIFO, CCCD, late-value and GATT access/session rules live
    in the [read path](docs/architecture/read-path.md).
- **Generated/API:** never hand-maintain generated TS/`ubrn`/`uniffi-dart`/Apple
  anchors/shared JS. `api-snapshots/` changes are reviewed acts for deliberate
  public-API changes recorded under `docs/testing/reports/`; never run
  `snapshot-update` to turn a red gate green or hide drift. Apple delivery is
  SwiftPM-only (no CocoaPods; the RN podspec is an autolinking stub).
- **Logging/tests:** libraries/backends/adapters emit `tracing` and install no
  subscriber; `eprintln!` is only CLI output/receipts (`bleng: ` prefix). Test
  placement and helper rules live in [maintenance](docs/architecture/maintenance.md).
- **Naming:** `BLEngine` product, `Bleng` engine, `BackendGate`, `ObservationRouter`;
  host settings `BLENG_`; fixtures brand-neutral;
  `tools/tests/test_naming.py` runs in lint.
- **Fixtures/RF:**
  - **Provider:** `nrfix` is the pure-Rust single-track fixture provider: reviewed
    wheels only, never link or modify a sibling checkout, never a second transport on
    a leased DK ([peripherals](tests/peripherals/README.md)).
  - **Evidence/tiers:** fake/simulator passes are never RF evidence; `tools.rf`
    requires `--fixture-backend native`; `--tier full` is acceptance, `--tier quick`
    a dev loop only.
  - **Profile:** never hardcode UUIDs/names/handles — derive them from the frozen
    session profile; reviewed profile changes update static selectors/coverage without
    rewriting past evidence ([mobile scenes](docs/testing/mobile-scene-lanes.md)).
- **Release/version:** `VERSION` is the single source (MIT); never hand-edit versions
  across manifests. Delivery direction and ABI status: [PLAN](.plan/PLAN.md); release
  shape, package IDs, packaging, registry and the release runbook (bump → check →
  verify → tag): [README](README.md#release-downloads),
  [packaging §6](docs/research/integrations/packaging.md#6-发版要求与流程). Keep bilingual docs paired.

## Change, safety, validation

- **Git/worktree:** inspect `git status` first; preserve unrelated work; never
  stash/reset/clean/commit/push/branch unless asked. Respect `lefthook.yml`
  (`just hooks-install`), never `--no-verify`/`LEFTHOOK=0`; never commit
  `*.local.toml`, `.work/`, raw device IDs, credentials or private logs.
- **Search/ownership:** use `rg`, not `grep`; inspect local source/tests/docs first and
  label conclusions. Change code in its owning repo; reuse existing owners/recipes
  instead of new helpers or duplicate codecs/registries/runners; preserve
  device-observed regressions; keep scenario policy above generic helpers.
- **Tooling:** use `pixi run just <recipe>`; ordinary runs do not install tools, accept
  licenses, request passwords or replace SDK/Xcode. Keychain unlock, `sudo`, system
  consent prompts and distribution signing are human-only; if blocked, preserve
  evidence and continue independent work.
- **Hardware/RF safety:** a managed-device test request authorizes the complete
  requested workflow on designated devices without repeated confirmation (preflight,
  signing, install, launch, fixtures, scenes, evidence verification, cleanup, fresh
  leases). Keep authorized Android root use scoped to test-host permissions and scene
  IPC; never silently flash, adopt unknown sessions, kill foreign ADB daemons, toggle
  DUT radio or close unknown apps; destructive actions need explicit scope + fresh
  lease.
- **Validation:** start targeted, then combined gates (`pixi run just verify` plus
  affected area gates). For tooling use `test::tools` (optionally `-k`) or
  `test::tools-fixture`; inspect `.work/logs/` on failure or set `BLENG_VERBOSE=true`.
  Report exact commands and observed results; never infer passes from old reports or
  synthetic tests. Run `just fmt` + `just lint` after code/tooling changes and
  `just docs-check-mermaid` after Markdown edits; authored Markdown is UTF-8, fenced,
  conflict-free, no trailing whitespace.

## Entry points

- [Plan](.plan/PLAN.md) · [architecture](docs/architecture/README.md) ·
  [read path](docs/architecture/read-path.md) ·
  [maintenance](docs/architecture/maintenance.md) ·
  [testing guide](docs/testing/README.md)
- [Testing layers](docs/research/cross-cutting/testing-layer-responsibilities.md) ·
  [tests](tests/README.md) · [scenes](tests/scenes/README.md) ·
  [tooling tests](tools/tests/README.md) · [consumers](tests/consumers/README.md) ·
  [peripherals](tests/peripherals/README.md) ·
  [FFI/backend seams](docs/research/cross-cutting/backend-ffi-seams.md)
- [ABI readiness](docs/research/abi-freeze/abi-freeze-readiness.md) ·
  [ABI runbook](docs/research/abi-freeze/abi-freeze-closed-loop-runbook.md) ·
  [Apple](docs/testing/apple.md) · [desktop](docs/testing/desktop.md) ·
  [mobile scenes](docs/testing/mobile-scene-lanes.md)
- [Research](docs/research/README.md) · [reports](docs/testing/reports/README.md) ·
  [packaging](docs/research/integrations/packaging.md) ·
  [native channels](docs/research/integrations/native-package-channels.md) ·
  [package naming](docs/research/integrations/package-naming.md)
- [RN architecture](docs/research/react-native/react-native-host-tooling-architecture.md) ·
  [ubrn bridge](docs/research/react-native/ubrn-bridge.md) ·
  [iOS scene batching](docs/research/react-native/ios-scene-batching.md)
