# macOS real-radio workbench UI smoke scenes and desktop bundle RF gates (`backends/apple`).
#
# Full macOS CoreBluetooth BLE fault/subscription/recovery/dual-peer/watchdog RF runs directly
# in Rust via `just test::rf-rust-apple` (`tests/rf-rust`). Physical control: never an offline gate.

bundle_target_dir := target_dir + "/workbench-bundle"

# Real-radio lane that needs no DK: macOS CoreBluetooth adapter + passive advertising observation.
scenes-radio: apple-window-build
    #!/usr/bin/env sh
    set -eu
    status=0
    for scene in radio-ready radio-scan; do
        echo "=== scene $scene"
        BLENG_DESKTOP_BACKEND=apple {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
            --scene {{ scene_root }}/$scene.json \
            --scene-out .work/desktop-scenes/$scene.json || status=1
    done
    exit "$status"

# One radio scene in the workbench window (pair with an active Rust DK session when targeting a peer).
scene-radio name="radio-connect": apple-window-build
    BLENG_DESKTOP_BACKEND=apple {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
        --scene {{ scene_root }}/{{ name }}.json \
        --scene-out .work/desktop-scenes/{{ name }}.json

# Thin Tauri WebView RF smoke (`radio-connect`, `radio-gatt`, `radio-io`, `radio-write-commit`)
# against a pinned Rust `nrfix gatt` DK-A owner.
[macos]
apple-native-basic-scenes *args: apple-window-build
    python -m tools.desktop.native_basic --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} {{ args }}

# Build the workbench as an unsigned debug macOS `.app` bundle.
workbench-bundle:
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    if ! command -v cargo-tauri >/dev/null 2>&1; then
        echo "tauri::workbench-bundle needs the Tauri CLI (human step):" >&2
        echo "  cargo install tauri-cli --version '^2' --locked" >&2
        exit 1
    fi
    product=$(python -m tools.tauri_mobile.product {{ workbench_root }}/tauri.conf.json)
    cd {{ workbench_root }} && CARGO_TARGET_DIR={{ quote(bundle_target_dir) }} \
        cargo-tauri build --debug --features apple-backend --bundles app
    echo "{{ bundle_target_dir }}/debug/bundle/macos/${product}.app"

# Prove the bundled app's own macOS Bluetooth TCC grant automatically.
bundle-radio-gate: workbench-bundle
    #!/usr/bin/env sh
    set -eu
    product=$(python -m tools.tauri_mobile.product {{ workbench_root }}/tauri.conf.json)
    python -m tools.desktop.bundle_window \
        --app "{{ bundle_target_dir }}/debug/bundle/macos/${product}.app" \
        --scene {{ quote(scene_root + "/radio-ready.json") }} \
        --scene-out {{ quote(".work/desktop-scenes/bundle-radio-ready.json") }}

# Same bundle identity against an active Rust DK peer: scan, connect, read.
bundle-radio-peer-gate: workbench-bundle
    #!/usr/bin/env sh
    set -eu
    product=$(python -m tools.tauri_mobile.product {{ workbench_root }}/tauri.conf.json)
    python -m tools.desktop.bundle_window \
        --app "{{ bundle_target_dir }}/debug/bundle/macos/${product}.app" \
        --scene {{ quote(scene_root + "/radio-gatt.json") }} \
        --scene-out {{ quote(".work/desktop-scenes/bundle-radio-gatt.json") }}
