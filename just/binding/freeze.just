# ABI-freeze closed-loop checklist (imported into `just/binding/mod.just`).

# Print the ordered ABI-freeze closed-loop checklist (offline, artifact, and device steps).
closed-loop:
    python -m tools.abi.freeze_closed_loop plan

# Print the ABI-freeze closed-loop checklist as machine-readable JSON.
closed-loop-json:
    python -m tools.abi.freeze_closed_loop plan --json

# Run only the device-free offline gates from the ABI-freeze closed-loop checklist.
closed-loop-offline:
    python -m tools.abi.freeze_closed_loop offline

# Write a closed-loop config template with artifact and device steps left empty.
closed-loop-init out=".work/freeze-closed-loop.json":
    python -m tools.abi.freeze_closed_loop init --out {{ quote(out) }}

# Preview the full ordered closed-loop run from a filled config (no device actions).
closed-loop-dry-run config:
    python -m tools.abi.freeze_closed_loop run --config {{ quote(config) }}

# Execute the full closed loop from a filled config (drives real phones and DKs).
closed-loop-execute config:
    python -m tools.abi.freeze_closed_loop run --config {{ quote(config) }} --execute

# Render a formal closed-loop report from a run summary and optional artifacts JSON.
closed-loop-report summary out artifacts="":
    python -m tools.abi.freeze_closed_loop report --summary {{ quote(summary) }} --out {{ quote(out) }}{{ if artifacts != "" { " --artifacts " + quote(artifacts) } else { "" } }}
