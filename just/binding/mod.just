set working-directory := "../.."

import "freeze.just"

# `crates/bleng-ffi` is the sole Stable UniFFI image (strictly `bleng_core` + `bleng_ffi`).
uniffi_manifest := "crates/bleng-ffi/Cargo.toml"
generated_root := ".work/api-snapshot-generated"
target_dir := env_var_or_default("CARGO_TARGET_DIR", ".work/cargo-target")
uniffi_library := if os() == "windows" {
    target_dir + "/debug/bleng_ffi.dll"
} else if os() == "macos" {
    target_dir + "/debug/libbleng_ffi.dylib"
} else {
    target_dir + "/debug/libbleng_ffi.so"
}

[private]
build:
    cargo build --quiet --locked --manifest-path {{uniffi_manifest}}

# Generate Kotlin bindings from the current BLEngine UniFFI library.
kotlin: build
    rm -rf {{generated_root}}/kotlin
    cargo run --quiet --locked --manifest-path {{uniffi_manifest}} --features bindgen --bin uniffi-bindgen -- generate {{uniffi_library}} --language kotlin --config uniffi.toml --out-dir {{generated_root}}/kotlin --no-format

# Generate Swift bindings from the current BLEngine UniFFI library.
swift: build
    rm -rf {{generated_root}}/swift
    cargo run --quiet --locked --manifest-path {{uniffi_manifest}} --features bindgen --bin uniffi-bindgen -- generate {{uniffi_library}} --language swift --config uniffi.toml --out-dir {{generated_root}}/swift --no-format

# Generate all supported language bindings.
generate: kotlin swift

# Regenerate checked-in TypeScript schemas (`@blengine/bleng-core` and `@blengine/bleng-wire`) via ts-rs.
ts-generate:
    @python -m tools.io.run_quiet --test .work/logs/binding-ts-generate-core.log -- cargo test --locked -p bleng-core --features ts -- --ignored export_bindings
    @python -m tools.io.run_quiet --test .work/logs/binding-ts-generate-wire.log -- cargo test --locked -p bleng-wire -- --ignored export_bindings

# Fail if checked-in TypeScript schemas drift from `crates/bleng-core` or `crates/bleng-wire`.
ts-check:
    @python -m tools.io.run_quiet --test .work/logs/binding-ts-check-core.log -- cargo test --locked -p bleng-core --features ts the_checked_in_schema_is_current
    @python -m tools.io.run_quiet --test .work/logs/binding-ts-check-wire.log -- cargo test --locked -p bleng-wire the_checked_in_schema_is_current

# Synchronize the RN and Tauri private helpers and Tauri's package-local core types.
shared-js-update:
    python -m tools.abi.shared_js update

# Check the package-local helpers and core types without writing or staging packages.
shared-js-check:
    python -m tools.abi.shared_js check

# Accept intentional Rust/Kotlin/Swift public API shape changes.
snapshot-update: generate
    python -m tools.abi.snapshots update

# Compare all generated surfaces. The combined gate already runs the checker tests via desktop::tool-test.
snapshot-compare: generate
    python -m tools.abi.snapshots check

# Verify reviewed snapshots and exercise the checker when invoked on its own.
snapshot-check: snapshot-compare
    @python -m tools.io.run_quiet --test .work/logs/snapshot-tests.log -- python -m unittest tools.tests.abi.test_api_snapshots -q

# Render the human-readable freeze inventory from the reviewed snapshots.
# It is a summary for a human signature, never a freeze itself; the machine
# form above is what gates drift.
freeze-inventory:
    python -m tools.abi.freeze_inventory

# Fail if the committed freeze inventory no longer matches a fresh render, so the
# document a human signs cannot drift from the reviewed snapshots (or, for the D7
# JS layer, from `pending.ts`/`index.ts`).
freeze-inventory-check:
    python -m tools.abi.freeze_inventory --check

# Verify the RN↔Tauri operation table stays aligned.
api-parity:
    python -m unittest tools.tests.abi.test_api_parity -q
