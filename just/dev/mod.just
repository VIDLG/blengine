# Local developer workstation utilities (local config, sccache, `.work/` hygiene).
set working-directory := "../.."

# Print resolved machine-local paths and endpoint settings (`blengine.local.toml`).
toolchain-paths:
    python -m tools.local_config report

# Display sccache hit/miss statistics.
sccache-stats:
    sccache --show-stats

# Audit `.work/` top-level hygiene (active allowlisted roots vs unreferenced orphans).
work-audit:
    python -m tools.clean_work audit

# Report reclaimable `.work/` artifacts without deleting anything.
work-report:
    python -m tools.clean_work report

# Clean stale `.work/` runs (pass `--include-orphans`, `--include-cargo-target`, `--keep-runs N`).
[positional-arguments]
work-clean *args:
    python -m tools.clean_work apply "$@"
