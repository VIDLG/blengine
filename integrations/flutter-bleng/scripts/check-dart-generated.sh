#!/bin/sh
# Verify recorded bytes even if the generator is unavailable, then check a fresh generation.
set -eu
script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
(
  cd "$script_dir/../lib/src/generated"
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 -c --status SHA256SUMS
  else
    sha256sum -c --status SHA256SUMS
  fi
) || { echo "uniffi-dart: lib/src/generated failed SHA256SUMS verification" >&2; exit 1; }
python3 "$script_dir/generate-ios-ffi-anchor.py" --check
exec sh "$script_dir/regenerate-dart.sh" --check
