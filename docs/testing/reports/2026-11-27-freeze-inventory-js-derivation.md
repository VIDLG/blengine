# Freeze inventory: the D7 JS surface is derived, not hand-typed (2026-11-27)

Candidate evidence for the ABI-freeze readiness gate. Offline only (Python tooling + JS sources);
no devices, no RF, no snapshot change.

## The gap

`docs/research/bleng/abi-freeze-inventory.md` is the human-readable companion to the nine reviewed
snapshots. Its Rust/Kotlin/Swift and Nitro sections are derived from source (`api-snapshots/*.txt`,
`specs/*.nitro.ts`). But the **D7 async/await layer** (`integrations/react-native-bleng/src/pending.ts`
and the entry hooks) was a **hand-typed literal** inside `tools/freeze_inventory.py`. The document
was gated to equal `render()`, but `render()` never read `pending.ts`, so a rename/add/remove in that
JS layer would leave the signed inventory silently stale with no gate failing.

The review packet is explicit: "冻结清单需要包含这些 JS 签名" and "冻结要包含这一层的新增签名". The
list was present, but not mechanical.

## What changed

- `tools/freeze_inventory.py`:
  - `pending_exports()` derives the D7 layer from the **actual exports in `pending.ts`**
    (`Operation`, `OperationSubmission`, `requireAccepted`, `requireOutcome`, `PendingOperation`,
    `AbortSignalLike`, `BlengOperationError`, `isBlengFailure`, `pendingOperation`, `run`),
    deduping overloads.
  - `index_convenience_exports()` parses `src/index.ts`'s non-Nitro re-exports (`from './<module>'`),
    grouped by module in file order. The `'../specs/*.nitro'` re-exports are deliberately excluded,
    so the Nitro surface is never conflated with the convenience layer.
  - `render()` now emits the JS convenience surface per module, with `./pending` labelled as the D7
    layer. The `./pending` line is rendered from `pending_exports()` (the implementation), not the
    re-export list, so a dropped re-export fails the test below instead of shrinking the document.
  - `main()` gains `--check` (compare the committed file to a fresh render, exit 1 with the
    regenerate command on drift).
- `tools/tests/test_freeze_inventory.py`: new `test_the_js_convenience_surface_is_derived_from_source`
  asserts `index.ts`'s `./pending` re-exports equal `pending.ts`'s exports, that `./share` is
  `shareLane`, that `./provider` carries `useBlengCentral` and `./central` carries
  `closeBlengCentral`, and that every derived name appears in the rendered document; plus
  `test_the_check_mode_agrees_with_the_document_on_disk`.
- `just/binding/mod.just`: new `freeze-inventory-check` recipe (`python -m tools.freeze_inventory
  --check`).
- `justfile`: `verify` now includes `binding::freeze-inventory-check`. `test::all` is only
  `cargo test --workspace`, so before this the inventory was not gated by `verify` at all.

## Evidence (offline)

- `pixi run just binding freeze-inventory-check` → `freeze_inventory=fresh`.
- `pixi run python -m unittest tools.tests.test_freeze_inventory` → **6 passed**.
- `pixi run python -m unittest discover -s tools/tests -t .` → **1083 passed (1 skipped)** (was
  1081; +2 new tests).
- `pixi run ruff check` / `ruff format --check` clean; `just --fmt --check` clean.
- The nine reviewed snapshots still verify: `binding snapshot-check` → `verified 3`, and
  `binding bleng-snapshot-check` → `verified 6` (run earlier this session; unchanged by this slice).

The regenerated inventory diff is exactly two things: the intended D7 block, and a pre-existing
uncommitted `blehub` rust count `77 → 78` (`BackendHandoff`) that was already in the working tree —
regenerating a stale document is the same "make the doc match source" exercise, now caught by the
check.

## Not proven / scope

- This does **not** add a JS **snapshot**: the machine-gated form remains the nine Rust/Kotlin/Swift
  snapshots. The D7 JS surface is gated through the rendered inventory + `--check`, which is what the
  review packet asked for; promoting it to its own snapshot file would be a larger change.
- The **D9 entry-identity line** (package name, `createBlengCentral()`, `getBlengCentral()`,
  `BlengProvider`, `BlengCentral`, `BleHubBlengEngineLifecycle`) is still hand-typed; it is an
  identity list, not a module-export surface, and was out of scope here.
- Nothing about the device-gated freeze gates (both-platform scene sequences, native lanes, artifact
  consumers) changes; those still need the phones/DKs on the freeze candidate.
