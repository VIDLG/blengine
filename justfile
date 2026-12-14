# Android host toolchain, emulator, device selection, and lease recovery.
mod android "just/android/mod.just"

# Apple host toolchain, signing, and iOS device preflight.
mod apple "just/apple/mod.just"

# Reviewed ABI snapshots, parity, freeze inventory, and closed-loop checklist.
mod binding "just/binding/mod.just"

# Desktop daemon/CLI sample and the shared dashboard (macOS-first).
mod desktop "just/desktop/mod.just"

# Local workstation utilities (toolchain report, sccache, Mutagen sync).
mod dev "just/dev/mod.just"

# Stable UniFFI prebuilt binary builds (Android AAR & Apple XCFramework).
mod ffi "just/ffi/mod.just"

# Flutter FFI plugin (`flutter_bleng`) for Android, iOS, and macOS.
mod flutter "just/flutter/mod.just"

# Distributable packages under `dist/` (the deliverable an integrator consumes).
mod package "just/package/mod.just"

# Test Peripheral providers (nRF52840) and host BLE sniffer/scan utilities.
mod peripheral "just/peripheral/mod.just"

# React Native BLEngine integration and formal consumer gates.
mod react-native "just/react-native/mod.just"

# Tauri plugin, workbench, quickstart, macOS radio, and 2x2 mobile RF lanes.
mod tauri "just/tauri/mod.just"

# Rust workspace and Python tooling unit/conformance test suites.
mod test "just/test/mod.just"

default:
    @just --list --list-submodules

fmt:
    cargo fmt --all
    # The plugin, the quickstart and the workbench are separate workspaces, so `--all` above does
    # not reach them.
    cargo fmt --manifest-path integrations/tauri-plugin-bleng/Cargo.toml
    cargo fmt --manifest-path examples/tauri-quickstart/Cargo.toml
    cargo fmt --manifest-path tests/consumers/tauri-bleng/Cargo.toml

    ruff check --fix tools tests/peripherals/nrf52840
    ruff format tools tests/peripherals/nrf52840
    just --fmt

check:
    cargo check --workspace

[private]
lint-common:
    just --fmt --check
    cargo fmt --all -- --check
    cargo fmt --manifest-path integrations/tauri-plugin-bleng/Cargo.toml -- --check
    cargo fmt --manifest-path examples/tauri-quickstart/Cargo.toml -- --check
    cargo fmt --manifest-path tests/consumers/tauri-bleng/Cargo.toml -- --check

    cargo clippy --workspace --all-targets -- -D warnings
    ruff check tools tests/peripherals/nrf52840
    just peripheral::profiles-check
    # The tier rules (`crates/`, `backends/`, `integrations/`, `frontends/`, `examples/`,
    # `tests/consumers/`, `testkits/`) are declared Cargo edges, not prose.
    python -m unittest tools.tests.test_layering tools.tests.test_naming -q

lint: lint-common

# desktop::tool-test includes all of tools/tests/abi, including parity and the snapshot checker.
verify: check lint test::all tauri::plugin-test tauri::plugin-lint desktop::web-test desktop::tool-test test::facade-contract binding::shared-js-check binding::ts-check binding::snapshot-compare binding::freeze-inventory-check package::gate

docs-update:
    python -m tools.abi.platform_docs

# Install locked Node dependencies used by documentation checks.
docs-install:
    npm ci --ignore-scripts --no-audit --no-fund

# Install local Git pre-commit and pre-push hooks via lefthook.
hooks-install:
    lefthook install

# Run a lefthook hook manually (default: pre-commit; e.g. `just hooks-run pre-push`).
hooks-run hook="pre-commit":
    lefthook run {{ quote(hook) }}

# Validate Mermaid syntax in project-authored Markdown.
docs-check-mermaid:
    npm run check:mermaid

# Build the static bilingual GitHub Pages homepage + TypeDoc bundle into `.work/pages-site`.
pages-build:
    npm run docs:api
    python -m tools.pages_site --out .work/pages-site

# Report shipped source size per package and per file, excluding tests.
loc *args:
    python -m tools.loc {{ args }}

# Audit `.work/` top-level hygiene (active allowlisted roots vs unreferenced orphans).
work-audit:
    python -m tools.clean_work audit

# Report reclaimable generated artifacts without deleting anything.
work-report:
    python -m tools.clean_work report

# Remove stale RN artifact runs, retired staging/cargo subdirs, and generated scratch, retaining one run.
work-clean keep_runs="1":
    python -m tools.clean_work apply --keep-runs {{ quote(keep_runs) }}

# Also remove unreferenced top-level `.work/` orphan directories and loose files.
work-clean-orphans keep_runs="1":
    python -m tools.clean_work apply --keep-runs {{ quote(keep_runs) }} --include-orphans

# Explicitly remove the local archived copies and rebuildable Cargo target cache too.
work-clean-all keep_runs="1":
    python -m tools.clean_work apply --keep-runs {{ quote(keep_runs) }} --include-archive-local --include-cargo-target
