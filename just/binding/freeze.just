# ABI-freeze closed-loop checklist (imported into `just/binding/mod.just`).

# Print the ordered ABI-freeze closed-loop checklist (offline + artifact + device steps).
closed-loop:
    python -m tools.abi.freeze_closed_loop plan

# Machine form of the checklist (JSON), one entry per ordered step.
closed-loop-json:
    python -m tools.abi.freeze_closed_loop plan --json

# Run only the gates that need no device or toolchain today (snapshots, freeze inventory,
# package docs, quickstart typecheck). Stops at the first failure.
closed-loop-offline:
    python -m tools.abi.freeze_closed_loop offline

# Write a config template with every device/artifact step left null (fill args, or skip).
closed-loop-init out=".work/freeze-closed-loop.json":
    python -m tools.abi.freeze_closed_loop init --out {{ quote(out) }}

# Preview the full ordered run from a filled config (no device actions).
closed-loop-dry-run config:
    python -m tools.abi.freeze_closed_loop run --config {{ quote(config) }}

# Execute the closed loop from a filled config (explicit `--execute`; drives real phones/DK).
closed-loop-execute config:
    python -m tools.abi.freeze_closed_loop run --config {{ quote(config) }} --execute

# Render a formal closed-loop report from a run summary, optionally merging an artifacts JSON.
closed-loop-report summary out artifacts="":
    python -m tools.abi.freeze_closed_loop report --summary {{ quote(summary) }} --out {{ quote(out) }}{{ if artifacts != "" { " --artifacts " + quote(artifacts) } else { "" } }}
