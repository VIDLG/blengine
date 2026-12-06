#!/bin/sh
# Verify the recorded bytes even if the generator is unavailable, then check a fresh generation.
set -eu
script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
for tree in src/generated cpp/generated cpp/includes; do
  (
    cd "$script_dir/../$tree"
    if command -v shasum >/dev/null 2>&1; then
      shasum -a 256 -c --status SHA256SUMS
    else
      sha256sum -c --status SHA256SUMS
    fi
  ) || { echo "ubrn: $tree failed SHA256SUMS verification" >&2; exit 1; }
done
exec sh "$script_dir/regenerate-ubrn.sh" --check
