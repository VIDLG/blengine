# macOS real-radio workbench UI smoke scenes and desktop bundle RF gates (`backends/apple`).
# Full 21-scene macOS CoreBluetooth BLE RF runs directly in Rust via `just rf::rust-apple`.
bundle_target_dir := target_dir + "/workbench-bundle"

# Run passive macOS CoreBluetooth radio scenes (`radio-ready`, `radio-scan`) in the workbench.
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

# Run one real-radio scene in the Tauri workbench window (pair with a live Rust DK when needed).
scene-radio name="radio-connect": apple-window-build
    BLENG_DESKTOP_BACKEND=apple {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
        --scene {{ quote(scene_root + "/" + name + ".json") }} \
        --scene-out {{ quote(".work/desktop-scenes/" + name + ".json") }}

# Run thin Tauri WebView RF smoke against a pinned Rust `nrfix gatt` DK-A (full 21-scene RF: `just rf::rust-apple`).
[macos]
[positional-arguments]
apple-native-basic-scenes *args: apple-window-build
    python -m tools.desktop.native_basic --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} "$@"

# Build the Tauri workbench as an unsigned debug macOS `.app` bundle.
workbench-bundle:
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    if ! command -v cargo-tauri >/dev/null 2>&1; then
        echo "tauri::workbench-bundle needs the Tauri CLI (human step):" >&2
        echo "  cargo install tauri-cli --version '^2' --locked" >&2
        exit 1
    fi
    root=$(pwd)
    bundle_dir={{ quote(bundle_target_dir) }}
    case "$bundle_dir" in
        /*) ;;
        *) bundle_dir="$root/$bundle_dir" ;;
    esac
    product=$(python -m tools.tauri_mobile.product {{ workbench_root }}/tauri.conf.json)
    cd {{ workbench_root }} && CARGO_TARGET_DIR="$bundle_dir" \
        cargo-tauri build --debug --features apple-backend --bundles app
    echo "$bundle_dir/debug/bundle/macos/${product}.app"

# Prove the bundled `.app`'s macOS Bluetooth TCC grant automatically via LaunchServices.
bundle-radio-gate: workbench-bundle
    #!/usr/bin/env sh
    set -eu
    product=$(python -m tools.tauri_mobile.product {{ workbench_root }}/tauri.conf.json)
    python -m tools.desktop.bundle_window \
        --app "{{ bundle_target_dir }}/debug/bundle/macos/${product}.app" \
        --scene {{ quote(scene_root + "/radio-ready.json") }} \
        --scene-out {{ quote(".work/desktop-scenes/bundle-radio-ready.json") }}

# Run the LaunchServices `.app` bundle identity gate against an active Rust DK peer.
bundle-radio-peer-gate: workbench-bundle
    #!/usr/bin/env sh
    set -eu
    product=$(python -m tools.tauri_mobile.product {{ workbench_root }}/tauri.conf.json)
    python -m tools.desktop.bundle_window \
        --app "{{ bundle_target_dir }}/debug/bundle/macos/${product}.app" \
        --scene {{ quote(scene_root + "/radio-gatt.json") }} \
        --scene-out {{ quote(".work/desktop-scenes/bundle-radio-gatt.json") }}
