#!/bin/sh
# Build the pinned VIDLG fork of `uniffi-bindgen-react-native` used to produce this package's
# JSI bindings (`src/generated`, `cpp/generated`, and `cpp/includes`).
#
# The fork (`VIDLG/uniffi-bindgen-react-native`) is based on upstream `0.31.0-8` (matching the
# published `@ubjs/core@0.31.0-8` runtime) with UniFFI 0.32.2 support and C++ callback
# thread-safety/lifetime fixes. Both a human-readable tag (`UBRN_REF`) and an exact commit SHA
# (`UBRN_COMMIT`) are pinned here so regeneration is deterministic.
#
# This is maintainer tooling, never a package dependency. Consumers use the checked-in output.
#
#   UBRN_REPO_URL         git remote URL                   (default: https://github.com/VIDLG/uniffi-bindgen-react-native.git)
#   UBRN_REF              git tag/branch to fetch          (default: 0.32.2-vidlg.1)
#   UBRN_COMMIT           expected 40-char commit SHA      (default: bb50ec65c028c7165c684fa7bb7b38b2af516348)
#   UBRN_REPO_PATH        optional local git checkout path (avoids network fetch when set)
#   UBRN_PORT_ROOT        destination                      (default: <repo>/.work/ubrn-port)
#
# The package scripts consume this layout directly and build their own host metadata image.
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH= cd -- "$script_dir/../.." && pwd)

repo_url=${UBRN_REPO_URL:-https://github.com/VIDLG/uniffi-bindgen-react-native.git}
ref=${UBRN_REF:-0.32.2-vidlg.1}
commit=${UBRN_COMMIT-bb50ec65c028c7165c684fa7bb7b38b2af516348}
dest=${UBRN_PORT_ROOT:-"$repo_root/.work/ubrn-port"}

fail() {
  echo "build-port: $*" >&2
  exit 1
}

command -v git >/dev/null 2>&1 || fail "git is required"
command -v cargo >/dev/null 2>&1 || fail "cargo is required"
[ -f "$repo_root/Cargo.toml" ] || fail "run this from the repository checkout"

mkdir -p "$dest"
dest=$(CDPATH= cd -- "$dest" && pwd)
[ -z "$(ls -A "$dest")" ] || fail "destination is not empty: $dest (choose an empty UBRN_PORT_ROOT)"

if [ -n "${UBRN_REPO_PATH:-}" ]; then
  [ -d "$UBRN_REPO_PATH/.git" ] || fail "UBRN_REPO_PATH is not a git repository: $UBRN_REPO_PATH"
  target_rev=${commit:-$ref}
  actual_commit=$(git -C "$UBRN_REPO_PATH" rev-parse --verify "${target_rev}^{commit}") \
    || fail "cannot resolve $target_rev in $UBRN_REPO_PATH"
  if [ -n "$commit" ] && [ "$actual_commit" != "$commit" ]; then
    fail "local repo commit mismatch: got $actual_commit, expected $commit"
  fi
  echo "ubrn_port_source=local:$UBRN_REPO_PATH@$actual_commit"
  git -C "$UBRN_REPO_PATH" archive "$actual_commit" | tar -xf - -C "$dest"
else
  echo "ubrn_port_source=$repo_url@$ref"
  git -C "$dest" init -q
  git -C "$dest" remote add origin "$repo_url"
  if ! git -C "$dest" fetch -q --depth 1 origin "$ref"; then
    [ -n "$commit" ] || fail "failed to fetch $ref from $repo_url"
    git -C "$dest" fetch -q --depth 1 origin "$commit" \
      || fail "failed to fetch $ref / $commit from $repo_url"
  fi
  actual_commit=$(git -C "$dest" rev-parse FETCH_HEAD)
  if [ -n "$commit" ] && [ "$actual_commit" != "$commit" ]; then
    git -C "$dest" fetch -q --depth 1 origin "$commit" \
      || fail "ref $ref resolved to $actual_commit, expected $commit"
    actual_commit=$(git -C "$dest" rev-parse FETCH_HEAD)
    [ "$actual_commit" = "$commit" ] || fail "commit mismatch: got $actual_commit, expected $commit"
  fi
  git -C "$dest" checkout -q --detach "$actual_commit"
  rm -rf "$dest/.git"
fi

echo "ubrn_port_ref=$ref"
echo "ubrn_port_commit=$actual_commit"

# Upstream pins a fixed rustc via `rust-toolchain.toml`; building the generator with the
# workspace's installed toolchain matches how the checked-in output is produced and avoids
# downloading a second toolchain onto the machine.
rm -f "$dest/rust-toolchain.toml"
(cd "$dest" && cargo build --locked --package uniffi-bindgen-react-native \
  --bin uniffi-bindgen-react-native --no-default-features --target-dir "$dest/target")

echo "ubrn_port=$dest"
echo "generator=$dest/target/debug/uniffi-bindgen-react-native"
echo "runtime_includes=$dest/cpp/includes"
