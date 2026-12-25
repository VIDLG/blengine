# The Tauri lane: workbench (`tests/consumers/tauri-bleng`), quickstart (`examples/tauri-quickstart`),
# and plugin (`integrations/tauri-plugin-bleng`). Managed mobile RF lives in `just/rf/mod.just`.
set working-directory := "../.."

export CARGO_TARGET_DIR := env_var_or_default("CARGO_TARGET_DIR", justfile_directory() + "/.work/cargo-target")
target_dir := CARGO_TARGET_DIR

workbench_root := "tests/consumers/tauri-bleng"
scene_root := "tests/scenes"
quickstart_root := "examples/tauri-quickstart"
apple_workbench_dir := target_dir + "/tauri-apple"

import "quickstart.just"
import "radio.just"

# ---------- the workbench (tests/consumers/tauri-bleng) ----------

# Type-check the Tauri workbench (`tauri::generate_context!` embeds `frontends/dashboard/dist`).
workbench-check:
    just desktop::web
    cargo check --locked --manifest-path {{ workbench_root }}/Cargo.toml

# Build the Tauri workbench window binary (unbundled).
workbench-build:
    just desktop::web
    cargo build --locked --manifest-path {{ workbench_root }}/Cargo.toml

# Run the built Tauri workbench window (`backend`: fake | apple).
workbench-run backend="fake":
    #!/usr/bin/env sh
    set -eu
    case {{ quote(backend) }} in
        fake) dir={{ quote(target_dir) }} ;;
        *) dir={{ quote(apple_workbench_dir) }} ;;
    esac
    BLENG_DESKTOP_BACKEND={{ quote(backend) }} "$dir/debug/bleng-desktop-window"

# Verify the built workbench binary embeds the stamped Dashboard assets.
window-verify:
    python -m tools.desktop.window verify {{ quote(target_dir + "/debug/bleng-desktop-window") }}

# Run offline Rust unit tests for `tests/consumers/tauri-bleng`.
workbench-test:
    @python -m tools.io.run_quiet --test .work/logs/tauri-workbench-test.log -- cargo test --locked --manifest-path {{ workbench_root }}/Cargo.toml

# Run one fake-backend declarative scene inside the real workbench window.
scene name="scan":
    just desktop::web
    cargo build --locked --manifest-path {{ workbench_root }}/Cargo.toml
    BLENG_DESKTOP_BACKEND=fake {{ quote(target_dir + "/debug/bleng-desktop-window") }} --scene {{ quote(scene_root + "/" + name + ".json") }} --scene-out {{ quote(".work/desktop-scenes/" + name + ".json") }}

# Run every fake-backend declarative scene in sequence (no radio, no consent prompt).
scenes:
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    cargo build --locked --manifest-path {{ workbench_root }}/Cargo.toml
    status=0
    for scene in {{ scene_root }}/*.json; do
        name=$(basename "$scene" .json)
        case "$name" in
            radio-*) continue ;;
        esac
        echo "=== scene $name"
        BLENG_DESKTOP_BACKEND=fake {{ quote(target_dir + "/debug/bleng-desktop-window") }} \
            --scene "$scene" \
            --scene-out ".work/desktop-scenes/$name.json" || status=1
    done
    exit "$status"

# Build the Tauri workbench with the Rust Apple backend into its isolated target directory.
apple-window-build:
    just desktop::web
    CARGO_TARGET_DIR={{ quote(apple_workbench_dir) }} cargo build --locked --manifest-path {{ workbench_root }}/Cargo.toml --features apple-backend

# Build the Apple-linked workbench and verify it embeds the stamped Dashboard assets.
apple-window-gate: apple-window-build
    python -m tools.desktop.window verify {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }}

# ---------- mobile cross-compilation & offline scene runners ----------

[private]
_mobile-check manifest target:
    #!/usr/bin/env sh
    set -eu
    case {{ quote(target) }} in
        *apple-ios*) env_name="apple-ci" ;;
        *android*)   env_name="android" ;;
        *)           env_name="default" ;;
    esac
    pixi run -e "$env_name" cargo check --locked --manifest-path {{ quote(manifest) }} --target {{ quote(target) }} --lib

[positional-arguments]
[private]
_cargo-tauri-workbench +args:
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    cd {{ workbench_root }}
    rustup_exe=""
    if rustup_exe="$(command -v rustup 2>/dev/null)"; then
        :
    elif [ -x "$HOME/.cargo/bin/rustup" ]; then
        rustup_exe="$HOME/.cargo/bin/rustup"
    elif [ -x "/opt/homebrew/opt/rustup/bin/rustup" ]; then
        rustup_exe="/opt/homebrew/opt/rustup/bin/rustup"
    else
        echo "error: rustup not found on PATH, $HOME/.cargo/bin/rustup, or /opt/homebrew/opt/rustup/bin/rustup" >&2
        exit 1
    fi
    rustup_bin="$(dirname "$rustup_exe")"
    case "$rustup_bin" in
        */.cargo/bin|*/rustup/bin) ;;
        *)
            if [ -x "/opt/homebrew/opt/rustup/bin/rustup" ]; then
                rustup_bin="/opt/homebrew/opt/rustup/bin"
            elif rustc_exe="$("$rustup_exe" which rustc 2>/dev/null)"; then
                rustup_bin="$(dirname "$rustc_exe")"
            fi
            ;;
    esac
    env -u RUSTC_WRAPPER PATH="$rustup_bin:$HOME/.cargo/bin:$PATH" cargo tauri "$@" --config '{"build":{"beforeBuildCommand":"true"}}'

# Cross-compile `tauri-plugin-bleng` for a mobile target using the matching Pixi environment.
mobile-check target="aarch64-apple-ios":
    @just tauri::_mobile-check integrations/tauri-plugin-bleng/Cargo.toml {{ quote(target) }}

# Cross-compile the Tauri workbench library for a mobile target.
mobile-app-check target="aarch64-apple-ios":
    @just tauri::_mobile-check {{ quote(workbench_root + "/Cargo.toml") }} {{ quote(target) }}

# Cross-compile the Tauri quickstart library for a mobile target.
quickstart-mobile-check target="aarch64-apple-ios":
    @just tauri::_mobile-check {{ quote(quickstart_root + "/Cargo.toml") }} {{ quote(target) }}

# Build the Tauri workbench Android APK (`target`: aarch64 default, `profile`: debug | release).
android-build target="aarch64" profile="debug":
    @just tauri::_cargo-tauri-workbench android build {{ if profile == "debug" { "--debug" } else if profile == "release" { "" } else { error("android-build profile must be debug or release") } }} --apk --target {{ quote(target) }}

# Build the Tauri workbench iOS `.ipa` with the Rust CoreBluetooth backend (`profile`: debug | release).
ios-build profile="debug":
    #!/usr/bin/env bash
    set -euo pipefail
    team="${APPLE_DEVELOPMENT_TEAM:-}"
    if [ -z "$team" ]; then
        team="$(python -c 'from tools.local_config import resolve_local_value; print(resolve_local_value("apple", "development_team", "BLENG_APPLE_DEVELOPMENT_TEAM", None).value or "")')"
    fi
    if [ -z "$team" ]; then
        echo "missing APPLE_DEVELOPMENT_TEAM or [apple].development_team in blengine.local.toml / BLENG_APPLE_DEVELOPMENT_TEAM" >&2
        exit 2
    fi
    APPLE_DEVELOPMENT_TEAM="$team" just tauri::_cargo-tauri-workbench ios build {{ if profile == "debug" { "--debug" } else if profile == "release" { "" } else { error("ios-build profile must be debug or release") } }} --features apple-backend --export-method debugging

# Patch and regenerate the Tauri iOS Xcode project for the Rust CoreBluetooth backend.
ios-project:
    python -m tools.tauri_mobile.ios_rust_backend

# Read the workbench iOS bootstrap receipt from the booted simulator (not RF).
ios-bootstrap:
    python -m tools.tauri_mobile.ios_bootstrap

# Run one declarative scene in the workbench iOS app on the booted simulator (not RF).
ios-scene plan="scan" backend="fake":
    python -m tools.tauri_mobile.ios_scene --plan {{ quote(scene_root + "/" + plan + ".json") }} --backend {{ quote(backend) }}

# Run every fake-backend scene on the booted iOS simulator (not RF).
ios-scenes:
    #!/usr/bin/env sh
    set -eu
    status=0
    for scene in {{ scene_root }}/*.json; do
        name=$(basename "$scene" .json)
        case "$name" in
            radio-*) continue ;;
        esac
        echo "=== scene $name"
        python -m tools.tauri_mobile.ios_scene --plan "$scene" || status=1
    done
    exit "$status"

# Run every fake-backend scene on the attached Android device via ADB file IPC (not RF).
android-scenes backend="fake":
    #!/usr/bin/env sh
    set -eu
    status=0
    for scene in {{ scene_root }}/*.json; do
        name=$(basename "$scene" .json)
        case "$name" in
            radio-*) continue ;;
        esac
        echo "=== scene $name"
        python -m tools.platform.android.app_ipc \
            --backend {{ quote(backend) }} --plan "$scene" || status=1
    done
    exit "$status"

# Drive the built workbench Android app over ADB for bootstrap or one scene plan.
android-scene plan="" backend="real":
    #!/usr/bin/env sh
    set -eu
    plan_arg={{ quote(plan) }}
    if [ -n "$plan_arg" ]; then
        python -m tools.platform.android.app_ipc --backend {{ quote(backend) }} --plan "$plan_arg"
    else
        python -m tools.platform.android.app_ipc --backend {{ quote(backend) }}
    fi

# ---------- shared gates ----------

# Verify both Tauri apps' window icons match `tools/desktop/icon.py`.
icon-check:
    python -m tools.desktop.icon --check
    python -m tools.desktop.icon --check --out {{ workbench_root }}/icons/icon.png

# Regenerate both Tauri apps' icons and macOS `.icns` from `tools/desktop/icon.py`.
icon:
    python -m tools.desktop.icon --icns
    python -m tools.desktop.icon --icns --out {{ workbench_root }}/icons/icon.png

# Check offline release-bundle invariants for both quickstart and workbench.
bundle-check:
    python -m tools.desktop.bundle check

# Type-check `integrations/tauri-plugin-bleng` (production and `dev-fake-backend`).
plugin-check:
    cargo check --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --lib
    cargo check --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets --features dev-fake-backend

# Run `tauri-plugin-bleng` tests through `tauri::test::MockRuntime` (fake backend).
plugin-test:
    @python -m tools.io.run_quiet --test .work/logs/tauri-plugin-test.log -- cargo test --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --features dev-fake-backend

# Lint `integrations/tauri-plugin-bleng` (production and `dev-fake-backend`) with `-D warnings`.
plugin-lint:
    cargo clippy --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --lib -- -D warnings
    cargo clippy --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets --features dev-fake-backend -- -D warnings

# Verify both Dashboard and Tauri quickstart front-end builds match their sources.
assets-stale:
    just desktop::web-stale
    just tauri::quickstart-ui-stale

# Run the complete offline Tauri plugin, workbench, quickstart, and host-tooling gate.
gate: assets-stale icon-check bundle-check plugin-check plugin-test plugin-lint workbench-test workbench-build window-verify quickstart-build quickstart-window-verify
    just desktop::tool-test
