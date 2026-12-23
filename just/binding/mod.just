# Reviewed ABI snapshots, TypeScript/JS projections, cross-framework parity, and freeze inventory.
set working-directory := "../.."

import "freeze.just"

# `crates/bleng-ffi` is the sole Stable UniFFI image (strictly `bleng_core` + `bleng_ffi`).
uniffi_manifest := "crates/bleng-ffi/Cargo.toml"
generated_root := ".work/api-snapshot-generated"
export CARGO_TARGET_DIR := env_var_or_default("CARGO_TARGET_DIR", justfile_directory() + "/.work/cargo-target")
target_dir := CARGO_TARGET_DIR
uniffi_library := if os() == "windows" { target_dir + "/debug/bleng_ffi.dll" } else if os() == "macos" { target_dir + "/debug/libbleng_ffi.dylib" } else { target_dir + "/debug/libbleng_ffi.so" }

[private]
build:
    cargo build --quiet --locked --manifest-path {{ uniffi_manifest }}

[private]
kotlin: build
    rm -rf {{ generated_root }}/kotlin
    cargo run --quiet --locked --manifest-path {{ uniffi_manifest }} --features bindgen --bin uniffi-bindgen -- generate {{ quote(uniffi_library) }} --language kotlin --config uniffi.toml --out-dir {{ generated_root }}/kotlin --no-format

[private]
swift: build
    rm -rf {{ generated_root }}/swift
    cargo run --quiet --locked --manifest-path {{ uniffi_manifest }} --features bindgen --bin uniffi-bindgen -- generate {{ quote(uniffi_library) }} --language swift --config uniffi.toml --out-dir {{ generated_root }}/swift --no-format

# Generate Kotlin and Swift UniFFI bindings into `.work/api-snapshot-generated/`.
generate: kotlin swift

# Regenerate checked-in TypeScript schemas (`@blengine/bleng-core` and `@blengine/bleng-wire`).
ts-generate:
    @python -m tools.io.run_quiet --test .work/logs/binding-ts-generate-core.log -- cargo test --locked -p bleng-core --features ts -- --ignored export_bindings
    @python -m tools.io.run_quiet --test .work/logs/binding-ts-generate-wire.log -- cargo test --locked -p bleng-wire -- --ignored export_bindings

# Fail if checked-in TypeScript schemas drift from `crates/bleng-core` or `crates/bleng-wire`.
ts-check:
    @python -m tools.io.run_quiet --test .work/logs/binding-ts-check-core.log -- cargo test --locked -p bleng-core --features ts the_checked_in_schema_is_current
    @python -m tools.io.run_quiet --test .work/logs/binding-ts-check-wire.log -- cargo test --locked -p bleng-wire the_checked_in_schema_is_current

# Synchronize shared RN/Tauri JS helpers and Tauri's package-local core types.
shared-js-update:
    python -m tools.abi.shared_js update

# Check shared RN/Tauri JS helpers and Tauri core types without modifying files.
shared-js-check:
    python -m tools.abi.shared_js check

# Update the 6 reviewed Rust/Kotlin/Swift API snapshots after an intentional public API change.
snapshot-update: generate
    python -m tools.abi.snapshots update

# Compare generated Rust/Kotlin/Swift bindings against the 6 reviewed snapshots.
snapshot-compare: generate
    python -m tools.abi.snapshots check

# Verify reviewed snapshots and run the snapshot checker unit tests.
snapshot-check: snapshot-compare
    @python -m tools.io.run_quiet --test .work/logs/snapshot-tests.log -- python -m unittest tools.tests.abi.test_api_snapshots -q

# Render the human-readable ABI freeze inventory from the reviewed snapshots.
freeze-inventory:
    python -m tools.abi.freeze_inventory

# Fail if the checked-in ABI freeze inventory drifts from the reviewed snapshots.
freeze-inventory-check:
    python -m tools.abi.freeze_inventory --check

# Verify RN, Tauri, and Flutter operation/error tables stay mechanically aligned.
api-parity:
    python -m unittest tools.tests.abi.test_api_parity -q
