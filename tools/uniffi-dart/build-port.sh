#!/bin/sh
# Build the pinned VIDLG fork of `uniffi-dart` (`uniffi_bindgen_dart`) used to produce the
# Flutter package's Dart FFI bindings (`lib/src/generated/*.dart`).
#
# The fork (`VIDLG/uniffi-dart`) tracks `Uniffi-Dart/uniffi-dart` `main` plus upstream PR #149
# (UniFFI 0.32.2 support) and PR #196 (Error-substring type naming fix). Both a human-readable
# tag (`UNIFFI_DART_REF`) and an exact commit SHA (`UNIFFI_DART_COMMIT`) are pinned here so
# regeneration is deterministic.
#
# This is maintainer tooling, never a package dependency. Consumers use the checked-in output.
#
#   UNIFFI_DART_REPO_URL   git remote URL                   (default: https://github.com/VIDLG/uniffi-dart.git)
#   UNIFFI_DART_REF        git tag/branch to fetch          (default: 0.32.2-vidlg.1)
#   UNIFFI_DART_COMMIT     expected 40-char commit SHA      (default: 8c389b53659ce48e74594fda545f2db03520ee04)
#   UNIFFI_DART_REPO_PATH  optional local git checkout path (avoids network fetch when set)
#   UNIFFI_DART_PORT_ROOT  destination                      (default: <repo>/.work/uniffi-dart-port)
#
# The package scripts consume this layout directly and build their own host metadata image.
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH= cd -- "$script_dir/../.." && pwd)

repo_url=${UNIFFI_DART_REPO_URL:-https://github.com/VIDLG/uniffi-dart.git}
ref=${UNIFFI_DART_REF:-0.32.2-vidlg.1}
commit=${UNIFFI_DART_COMMIT-8c389b53659ce48e74594fda545f2db03520ee04}
dest=${UNIFFI_DART_PORT_ROOT:-"$repo_root/.work/uniffi-dart-port"}

fail() {
  echo "build-port: $*" >&2
  exit 1
}

command -v git >/dev/null 2>&1 || fail "git is required"
command -v cargo >/dev/null 2>&1 || fail "cargo is required"
[ -f "$repo_root/Cargo.toml" ] || fail "run this from the repository checkout"

mkdir -p "$dest"
dest=$(CDPATH= cd -- "$dest" && pwd)
[ -z "$(ls -A "$dest")" ] || fail "destination is not empty: $dest (choose an empty UNIFFI_DART_PORT_ROOT)"

if [ -n "${UNIFFI_DART_REPO_PATH:-}" ]; then
  [ -d "$UNIFFI_DART_REPO_PATH/.git" ] || fail "UNIFFI_DART_REPO_PATH is not a git repository: $UNIFFI_DART_REPO_PATH"
  target_rev=${commit:-$ref}
  actual_commit=$(git -C "$UNIFFI_DART_REPO_PATH" rev-parse --verify "${target_rev}^{commit}") \
    || fail "cannot resolve $target_rev in $UNIFFI_DART_REPO_PATH"
  if [ -n "$commit" ] && [ "$actual_commit" != "$commit" ]; then
    fail "local repo commit mismatch: got $actual_commit, expected $commit"
  fi
  echo "uniffi_dart_port_source=local:$UNIFFI_DART_REPO_PATH@$actual_commit"
  git -C "$UNIFFI_DART_REPO_PATH" archive "$actual_commit" | tar -xf - -C "$dest"
else
  echo "uniffi_dart_port_source=$repo_url@$ref"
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

echo "uniffi_dart_port_ref=$ref"
echo "uniffi_dart_port_commit=$actual_commit"

rm -f "$dest/rust-toolchain.toml"
(cd "$dest" && cargo build --features binary --bin uniffi_bindgen_dart --target-dir "$dest/target")

echo "uniffi_dart_port=$dest"
echo "generator=$dest/target/debug/uniffi_bindgen_dart"
