#!/bin/sh
# Both maintainer commands generate the same three trees. --check only compares them.
set -eu
export LC_ALL=C

fail() { echo "ubrn: $*" >&2; exit 1; }
case "$#:${1:-}" in
  0:) mode=write ;;
  1:--check) mode=check ;;
  *) fail 'usage: regenerate-ubrn.sh [--check]' ;;
esac

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
package_dir=$(CDPATH= cd -- "$script_dir/.." && pwd)
repo_root=$(CDPATH= cd -- "$package_dir/../.." && pwd)
# Resolve overrides before entering the generator's metadata working directory.
absolute() { case "$1" in /*) printf '%s\n' "$1" ;; *) printf '%s/%s\n' "$PWD" "$1" ;; esac; }
port_root=$(absolute "${UBRN_PORT_ROOT:-$repo_root/.work/ubrn-port}")
ubrn_bin=$(absolute "${UBRN_BIN:-$port_root/target/debug/uniffi-bindgen-react-native}")
runtime_includes=$(absolute "${UBRN_RUNTIME_INCLUDES:-$port_root/cpp/includes}")
uniffi_toml=$(absolute "${UBRN_UNIFFI_TOML:-$package_dir/ubrn.uniffi.toml}")
[ -x "$ubrn_bin" ] || fail "missing generator $ubrn_bin (run tools/ubrn/build-port.sh or set UBRN_BIN)"
[ -d "$runtime_includes" ] || fail "missing runtime headers $runtime_includes"
[ -f "$uniffi_toml" ] || fail "missing config $uniffi_toml"

if [ -n "${UBRN_IMAGE:-}" ]; then
  image=$(absolute "$UBRN_IMAGE")
else
  target_dir=$(absolute "${CARGO_TARGET_DIR:-$repo_root/.work/cargo-target}")
  case "$(uname -s)" in
    Darwin) library=libbleng_ffi.dylib ;;
    Linux) library=libbleng_ffi.so ;;
    *) fail 'set UBRN_IMAGE for this host' ;;
  esac
  (cd "$repo_root" && cargo build --locked --lib -p bleng-ffi --target-dir "$target_dir")
  image="$target_dir/debug/$library"
fi
[ -f "$image" ] || fail "missing image $image"

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
trap 'exit 1' HUP INT TERM
if [ -n "${UBRN_GENERATION_CWD:-}" ]; then
  generation_cwd=$(absolute "$UBRN_GENERATION_CWD")
else
  # The CLI always runs cargo metadata, even when all metadata comes from --library.
  # A dependency-free crate supplies it without resolving the generator's full dependency graph.
  generation_cwd=$scratch
  printf '[workspace]\n[package]\nname = "ubrn-context"\nversion = "0.0.0"\n[lib]\npath = "lib.rs"\n' > "$scratch/Cargo.toml"
  touch "$scratch/lib.rs"
fi
(
  cd "$generation_cwd"
  "$ubrn_bin" generate jsi bindings --library --config "$uniffi_toml" --no-format \
    --ts-dir "$scratch/src/generated" --cpp-dir "$scratch/cpp/generated" "$image"
)
mkdir -p "$scratch/cpp/includes"
cp "$runtime_includes"/*.h "$scratch/cpp/includes/"

# A partial image can generate successfully. Require both components before publishing.
for component in bleng_core bleng_ffi; do
  for file in "src/generated/$component.ts" "src/generated/$component-ffi.ts" \
              "cpp/generated/$component.cpp" "cpp/generated/$component.hpp"; do
    [ -s "$scratch/$file" ] || fail "generator omitted $file"
  done
done
# The pinned templates leave spaces after arguments and on blank lines. Canonicalize
# generated code before both hashing and comparison, leaving the runtime headers intact.
for source in "$scratch"/src/generated/*.ts "$scratch"/cpp/generated/*.cpp; do
  sed 's/[[:blank:]]*$//' "$source" > "$source.trimmed"
  mv "$source.trimmed" "$source"
done
for tree in src/generated cpp/generated cpp/includes; do
  (
    cd "$scratch/$tree"
    set -- *
    if command -v shasum >/dev/null 2>&1; then
      shasum -a 256 "$@" > SHA256SUMS
    else
      sha256sum "$@" > SHA256SUMS
    fi
  )
done
for tree in src/generated cpp/generated cpp/includes; do
  if [ "$mode" = check ]; then
    diff -qr "$package_dir/$tree" "$scratch/$tree" || fail "$tree is stale"
  else
    mkdir -p "$package_dir/$(dirname "$tree")"
    rm -rf "$package_dir/$tree"
    cp -R "$scratch/$tree" "$package_dir/$tree"
  fi
done
printf 'generator=%s\nimage=%s\n' "$ubrn_bin" "$image"
if [ "$mode" = check ]; then echo 'ubrn_generated=fresh'; else echo 'ubrn_generated=written'; fi
