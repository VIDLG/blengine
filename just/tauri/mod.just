# The Tauri lane: two apps over one adapter.
#
# - `tests/consumers/tauri-bleng` — the automated workbench: pinned `data-testid` surface,
#   scene executor and the mobile shells.
# - `examples/tauri-quickstart` — the usage quickstart (`quickstart.just`).
# - `integrations/tauri-plugin-bleng` — the adapter both consume.
#
# Real-radio macOS workbench recipes live in `radio.just`.
set working-directory := "../.."

target_dir := env_var_or_default("CARGO_TARGET_DIR", justfile_directory() + "/.work/cargo-target")

workbench_root := "tests/consumers/tauri-bleng"
scene_root := "tests/scenes"
quickstart_root := "examples/tauri-quickstart"
apple_workbench_dir := target_dir + "/tauri-apple"

import "quickstart.just"
import "radio.just"

# ---------- the workbench (tests/consumers/tauri-bleng) ----------

# Type-check the workbench (`tauri::generate_context!` embeds `frontends/dashboard/dist`).
workbench-check:
    just desktop::web
    cargo check --locked --manifest-path {{ workbench_root }}/Cargo.toml

# Build the workbench window binary (not bundled). A GUI launch is a human step.
workbench-build:
    just desktop::web
    cargo build --locked --manifest-path {{ workbench_root }}/Cargo.toml

# Build and then run the workbench: it takes over your screen.
workbench-run backend="fake":
    #!/usr/bin/env sh
    set -eu
    case "{{ backend }}" in
        fake) dir={{ quote(target_dir) }} ;;
        *) dir={{ quote(apple_workbench_dir) }} ;;
    esac
    BLENG_DESKTOP_BACKEND={{ quote(backend) }} "$dir/debug/bleng-desktop-window"

# Fail-closed check that the built workbench carries the dashboard.
window-verify:
    python -m tools.desktop.window verify {{ quote(target_dir + "/debug/bleng-desktop-window") }}

# Offline Rust unit tests for the workbench.
workbench-test:
    @python -m tools.io.run_quiet --test .work/logs/tauri-workbench-test.log -- cargo test --locked --manifest-path {{ workbench_root }}/Cargo.toml

# Run one fake-backend scene in the real workbench window.
scene name="scan":
    just desktop::web
    cargo build --locked --manifest-path {{ workbench_root }}/Cargo.toml
    BLENG_DESKTOP_BACKEND=fake {{ quote(target_dir + "/debug/bleng-desktop-window") }} --scene {{ scene_root }}/{{ name }}.json --scene-out .work/desktop-scenes/{{ name }}.json

# Every fake-backend scene in sequence (no radio, no permission prompt).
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

# Build the workbench with the Rust Apple backend linked (own target dir, no bundle/launch).
apple-window-build:
    just desktop::web
    CARGO_TARGET_DIR={{ quote(apple_workbench_dir) }} cargo build --locked --manifest-path {{ workbench_root }}/Cargo.toml --features apple-backend

# Everything the Apple-linked workbench can prove without a radio, a window or a human.
apple-window-gate: apple-window-build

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

# Cross-compile the plugin for a Tauri mobile target using the matching pixi cross-std environment.
mobile-check target="aarch64-apple-ios":
    @just tauri::_mobile-check integrations/tauri-plugin-bleng/Cargo.toml {{ quote(target) }}

# Cross-compile the workbench library for a mobile target.
mobile-app-check target="aarch64-apple-ios":
    @just tauri::_mobile-check {{ quote(workbench_root + "/Cargo.toml") }} {{ quote(target) }}

# Cross-compile the quickstart library for a mobile target.
quickstart-mobile-check target="aarch64-apple-ios":
    @just tauri::_mobile-check {{ quote(quickstart_root + "/Cargo.toml") }} {{ quote(target) }}

# Build the signed/debug workbench Android APK for one ABI (`aarch64` default keeps debug APK < 512 MiB).
android-build target="aarch64" profile="debug":
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    cd {{ workbench_root }}
    flag=""
    if [ "{{ profile }}" = "debug" ]; then flag="--debug"; fi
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
    env -u RUSTC_WRAPPER PATH="$rustup_bin:$HOME/.cargo/bin:$PATH" cargo tauri android build $flag --apk --target {{ quote(target) }} --config '{"build":{"beforeBuildCommand":"true"}}'

# Build the workbench iOS `.ipa` with the real Rust CoreBluetooth backend (`--features apple-backend`).
ios-build profile="debug":
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    cd {{ workbench_root }}
    flag=""
    if [ "{{ profile }}" = "debug" ]; then flag="--debug"; fi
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
    env -u RUSTC_WRAPPER PATH="$rustup_bin:$HOME/.cargo/bin:$PATH" cargo tauri ios build $flag --features apple-backend --export-method debugging --config '{"build":{"beforeBuildCommand":"true"}}'

# Patch the generated iOS project for the Rust CoreBluetooth backend and regenerate it.
ios-project:
    python -m tools.tauri_mobile.ios_rust_backend

# Read the workbench iOS bootstrap back from the booted simulator (not RF).
ios-bootstrap:
    python -m tools.tauri_mobile.ios_bootstrap

# Run one scene plan inside the workbench iOS app on the booted simulator (software gate, not RF).
ios-scene plan="scan" backend="fake":
    python -m tools.tauri_mobile.ios_scene --plan {{ scene_root }}/{{ plan }}.json --backend {{ backend }}

# Every fake-backend scene on the booted iOS simulator (software gate, not RF).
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

# Every fake-backend scene on the attached Android device (software gate, not RF).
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
            --backend {{ backend }} --plan "$scene" || status=1
    done
    exit "$status"

# Drive the built workbench Android app over adb for bootstrap or one fake-backend smoke plan.
android-scene plan="" backend="real":
    #!/usr/bin/env sh
    set -eu
    if [ -n "{{ plan }}" ]; then
        python -m tools.platform.android.app_ipc --backend {{ backend }} --plan "{{ plan }}"
    else
        python -m tools.platform.android.app_ipc --backend {{ backend }}
    fi

# ---------- shared gates ----------

# Verify both apps' window icons match `tools/desktop/icon.py` (stdlib only).
icon-check:
    python -m tools.desktop.icon --check
    python -m tools.desktop.icon --check --out {{ workbench_root }}/icons/icon.png

# Regenerate both apps' icons and macOS `.icns` after editing `tools/desktop/icon.py`.
icon:
    python -m tools.desktop.icon --icns
    python -m tools.desktop.icon --icns --out {{ workbench_root }}/icons/icon.png

# Offline invariants of both apps' release bundles (quickstart and workbench).
bundle-check:
    python -m tools.desktop.bundle check

# Type-check `integrations/tauri-plugin-bleng` (production and `dev-fake-backend`).
plugin-check:
    cargo check --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --lib
    cargo check --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets --features dev-fake-backend

# Run `tauri-plugin-bleng` tests through `tauri::test::MockRuntime` (fake backend, no window).
plugin-test:
    @python -m tools.io.run_quiet --test .work/logs/tauri-plugin-test.log -- cargo test --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --features dev-fake-backend

plugin-lint:
    cargo clippy --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --lib -- -D warnings
    cargo clippy --locked --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets --features dev-fake-backend -- -D warnings

# Refuse to build from a front end older than its sources (dashboard + quickstart).
assets-stale:
    just desktop::web-stale
    just tauri::quickstart-ui-stale

# Everything the Tauri slices can prove without a radio or a human.
gate: assets-stale icon-check bundle-check plugin-check plugin-test plugin-lint workbench-test workbench-build window-verify quickstart-build quickstart-window-verify
    just desktop::tool-test

# ---------- 2x2 aligned managed mobile RF lanes (18 shared scenes) ----------

# Run one of the 18 managed RF scenes on a physical Android phone through the Tauri WebView.
[positional-arguments]
android-managed-scene *args:
    python -m tools.rf scene --surface tauri --platform android "$@"

# Run managed RF scenes (`--tier gate|full`, `--only a,b`) on a physical Android phone.
[positional-arguments]
android-managed-sequence *args:
    python -m tools.rf sequence --surface tauri --platform android "$@"

# Run one of the 18 managed RF scenes on a physical iPhone through the Tauri WebView.
[macos]
[positional-arguments]
ios-managed-scene *args:
    python -m tools.rf scene --surface tauri --platform ios "$@"

# Run managed RF scenes (`--tier gate|full`, `--only a,b`) on a physical iPhone.
[macos]
[positional-arguments]
ios-managed-sequence *args:
    python -m tools.rf sequence --surface tauri --platform ios "$@"

# Interactive OS-popup bonding check (`CreateBond` / `RemoveBond`) on physical Android.
# Excluded from unattended tiers; requires a human to approve the system pairing dialog.
[positional-arguments]
android-manual-bonding *args:
    python -m tools.rf manual-bonding --surface tauri --platform android "$@"

# Interactive bonding check on physical iPhone (verifies Apple `not_supported` refusal).
[macos]
[positional-arguments]
ios-manual-bonding *args:
    python -m tools.rf manual-bonding --surface tauri --platform ios "$@"
