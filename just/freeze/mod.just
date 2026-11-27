set working-directory := "../.."

# Print the ordered ABI-freeze closed-loop checklist (offline + artifact + device steps).
# Device/artifact steps are printed, never executed: each is one `just` recipe whose flags its
# own lane owns, and silent device/radio actions are forbidden. See
# docs/research/cross-cutting/abi-freeze-closed-loop-runbook.md
closed-loop:
    python -m tools.freeze_closed_loop plan

# Machine form of the checklist (JSON), one entry per ordered step.
closed-loop-json:
    python -m tools.freeze_closed_loop plan --json

# Run only the gates that need no device or toolchain today (snapshots, freeze inventory,
# package docs, quickstart typecheck). Stops at the first failure.
closed-loop-offline:
    python -m tools.freeze_closed_loop offline

# Write a config template with every device/artifact step left null (fill args, or skip).
closed-loop-init out=".work/freeze-closed-loop.json":
    python -m tools.freeze_closed_loop init --out {{quote(out)}}

# Preview the full ordered run from a filled config (no device actions).
closed-loop-dry-run config:
    python -m tools.freeze_closed_loop run --config {{quote(config)}}

# Execute the closed loop from a filled config. This drives real phones/DK, so it is a
# separate explicit recipe behind --execute; unresolved steps fail closed, skips are
# recorded as `incomplete` (never a pass).
closed-loop-execute config:
    python -m tools.freeze_closed_loop run --config {{quote(config)}} --execute

# Render a formal closed-loop report from a run summary, optionally merging an artifacts JSON
# (label -> value) so the report carries the candidate fingerprints a human recorded.
closed-loop-report summary out artifacts="":
    python -m tools.freeze_closed_loop report --summary {{quote(summary)}} --out {{quote(out)}}{{ if artifacts != "" { " --artifacts " + quote(artifacts) } else { "" } }}
