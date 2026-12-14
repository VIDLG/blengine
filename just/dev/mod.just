# Local developer workstation utilities (toolchain report, sccache, Mutagen sync).
set working-directory := "../.."

# Print resolved machine-local paths and endpoint settings (`blengine.local.toml`).
toolchain-paths:
    python -m tools.local_config report

# Display sccache hit/miss statistics.
sccache-stats:
    sccache --show-stats

# Start the local Mutagen project using .gitignore and blengine.local.toml.
mutagen-sync-create host="" mutagen_exe="" user="" remote_path="" session_name="":
    python -m tools.mutagen_sync start --host {{ quote(host) }} --executable {{ quote(mutagen_exe) }} --user {{ quote(user) }} --remote-path {{ quote(remote_path) }} --session-name {{ quote(session_name) }}

# Show the local Mutagen project's sessions and synchronization problems.
mutagen-sync-status mutagen_exe="" session_name="":
    python -m tools.mutagen_sync list --executable {{ quote(mutagen_exe) }} --session-name {{ quote(session_name) }}

# Force one synchronization cycle for the local Mutagen project.
mutagen-sync-flush mutagen_exe="" session_name="":
    python -m tools.mutagen_sync flush --executable {{ quote(mutagen_exe) }} --session-name {{ quote(session_name) }}

# Terminate the local Mutagen project without deleting synchronized files.
mutagen-sync-terminate mutagen_exe="" session_name="":
    python -m tools.mutagen_sync terminate --executable {{ quote(mutagen_exe) }} --session-name {{ quote(session_name) }}
