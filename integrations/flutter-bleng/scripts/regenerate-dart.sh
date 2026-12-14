#!/bin/sh
# Regenerate `lib/src/generated/{bleng_core,bleng_ffi,uniffi_runtime}.dart` and `SHA256SUMS`
# from `crates/bleng-ffi` using the pinned VIDLG/uniffi-dart generator.
# With `--check`, generates into scratch space and fails if the checked-in tree drifted.
set -eu
export LC_ALL=C

fail() { echo "uniffi-dart: $*" >&2; exit 1; }
case "$#:${1:-}" in
  0:) mode=write ;;
  1:--check) mode=check ;;
  *) fail 'usage: regenerate-dart.sh [--check]' ;;
esac

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
package_dir=$(CDPATH= cd -- "$script_dir/.." && pwd)
repo_root=$(CDPATH= cd -- "$package_dir/../.." && pwd)
absolute() { case "$1" in /*) printf '%s\n' "$1" ;; *) printf '%s/%s\n' "$PWD" "$1" ;; esac; }

port_root=$(absolute "${UNIFFI_DART_PORT_ROOT:-$repo_root/.work/uniffi-dart-port}")
dart_bin=$(absolute "${UNIFFI_DART_BIN:-$port_root/target/debug/uniffi_bindgen_dart}")
uniffi_toml=$(absolute "${UNIFFI_DART_UNIFFI_TOML:-$package_dir/uniffi.toml}")
[ -x "$dart_bin" ] || fail "missing generator $dart_bin (run tools/uniffi-dart/build-port.sh or set UNIFFI_DART_BIN)"
[ -f "$uniffi_toml" ] || fail "missing config $uniffi_toml"

if [ -n "${UNIFFI_DART_IMAGE:-}" ]; then
  image=$(absolute "$UNIFFI_DART_IMAGE")
else
  target_dir=$(absolute "${CARGO_TARGET_DIR:-$repo_root/.work/cargo-target}")
  case "$(uname -s)" in
    Darwin) library=libbleng_ffi.dylib ;;
    Linux) library=libbleng_ffi.so ;;
    *) fail 'set UNIFFI_DART_IMAGE for this host' ;;
  esac
  (cd "$repo_root" && cargo build --locked --lib -p bleng-ffi --target-dir "$target_dir")
  image="$target_dir/debug/$library"
fi
[ -f "$image" ] || fail "missing image $image"

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
trap 'exit 1' HUP INT TERM

mkdir -p "$scratch/lib/src/generated"
# Invoke per-component in explicit order (`bleng_core`, then `bleng_ffi`) so `uniffi_runtime.dart`
# is 100% deterministic (always binding `ffi_bleng_ffi_rustbuffer_*` rather than depending on
# HashMap component iteration order inside `uniffi_bindgen_dart`).
(
  cd "$repo_root"
  "$dart_bin" --library "$image" --config "$uniffi_toml" --crate bleng_core --no-format \
    --out-dir "$scratch/lib/src/generated"
  "$dart_bin" --library "$image" --config "$uniffi_toml" --crate bleng_ffi --no-format \
    --out-dir "$scratch/lib/src/generated"
)

# Require both components and the shared runtime before accepting the generation.
for file in bleng_core.dart bleng_ffi.dart uniffi_runtime.dart; do
  [ -s "$scratch/lib/src/generated/$file" ] || fail "generator omitted $file"
done

(
  cd "$scratch/lib/src/generated"
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 bleng_core.dart bleng_ffi.dart uniffi_runtime.dart > SHA256SUMS
  else
    sha256sum bleng_core.dart bleng_ffi.dart uniffi_runtime.dart > SHA256SUMS
  fi
)

target_tree="$package_dir/lib/src/generated"
anchor_script="$script_dir/generate-ios-ffi-anchor.py"
if [ "$mode" = check ]; then
  diff -qr "$target_tree" "$scratch/lib/src/generated" || fail "lib/src/generated is stale"
  python3 "$anchor_script" --generated-dir "$scratch/lib/src/generated" --check || fail "Apple FFI anchors are stale"
else
  mkdir -p "$package_dir/lib/src"
  rm -rf "$target_tree"
  cp -R "$scratch/lib/src/generated" "$target_tree"
  python3 "$anchor_script" --generated-dir "$target_tree"
fi

printf 'generator=%s\nimage=%s\n' "$dart_bin" "$image"
if [ "$mode" = check ]; then echo 'uniffi_dart_generated=fresh'; else echo 'uniffi_dart_generated=written'; fi
