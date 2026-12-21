# macOS real-radio workbench scenes and desktop bundle RF gates (`backends/apple`).
#
# Physical control: never part of an offline gate.

bundle_target_dir := target_dir + "/workbench-bundle"

# Freeze a fresh persistent session for one DK slot and start the provider-owned fixture.
# Physical control, so it is its own explicit command; `peripheral::nrf52840-stop` releases it.
radio-fixture slot="a" coordination="" mode="notification":
    #!/usr/bin/env sh
    set -eu
    request=$(python -m tests.peripherals.nrf52840.desktop_session --slot {{ slot }} | tail -1)
    echo "fixture session: $request"
    if [ -n "{{ coordination }}" ]; then
        mkdir -p "{{ coordination }}"
        python -m tests.peripherals.nrf52840.provider direct-start \
            --fixture-request "$request" \
            --coordination-path "{{ coordination }}" \
            --coordination-mode {{ mode }}
    else
        python -m tests.peripherals.nrf52840.provider direct-start --fixture-request "$request"
    fi

# Start both DKs as one pair, each from a freshly frozen `persistent` session.
radio-fixtures:
    #!/usr/bin/env sh
    set -eu
    a=$(python -m tests.peripherals.nrf52840.desktop_session --slot a | tail -1)
    b=$(python -m tests.peripherals.nrf52840.desktop_session --slot b | tail -1)
    echo "pair sessions: $a $b"
    python -m tests.peripherals.nrf52840.multi_fixture start \
        --work-root .work/desktop-radio/pair \
        --fixture-request "dk_a=$a" \
        --fixture-request "dk_b=$b"

# Report the recorded pair without signalling it (non-zero if a peer is gone).
radio-fixtures-status:
    python -m tests.peripherals.nrf52840.multi_fixture status --work-root .work/desktop-radio/pair

# Stop exactly the pair `radio-fixtures` started and forget it.
radio-fixtures-stop:
    python -m tests.peripherals.nrf52840.multi_fixture stop --work-root .work/desktop-radio/pair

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

# One connecting radio scene against an already-started peer (`tauri::radio-fixture a`).
scene-radio name="radio-connect": apple-window-build
    BLENG_DESKTOP_BACKEND=apple {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
        --scene {{ scene_root }}/{{ name }}.json \
        --scene-out .work/desktop-scenes/{{ name }}.json

# Connecting radio scenes in the workbench window against the legacy manual fixture.
# This remains a reference lane; use `apple-native-basic-scenes` for the Rust owner.
apple-radio-scenes: apple-window-build
    #!/usr/bin/env sh
    set -eu
    status=0
    for scene in radio-connect radio-gatt radio-io radio-write-commit radio-reconnect; do
        echo "=== scene $scene"
        BLENG_DESKTOP_BACKEND=apple {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
            --scene {{ scene_root }}/$scene.json \
            --scene-out .work/desktop-scenes/$scene.json || status=1
    done
    exit "$status"

# One radio scene with the fixture coordination directory wired for `handoff` steps.
# Precondition: `desktop::apple-fixture a <mode>`.
[macos]
apple-scene-coordinated name="radio-indication": apple-window-build
    #!/usr/bin/env sh
    set -eu
    root=$(pwd)
    BLENG_DESKTOP_BACKEND=apple \
    BLENG_SCENE_COORDINATION="$root/.work/apple-coordination-a" \
    {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
        --scene {{ scene_root }}/{{ name }}.json \
        --scene-out .work/desktop-scenes/{{ name }}.json

# Native single-peer basic scenes. Reuses one pinned owner per scene and chains snapshots.
[macos]
apple-native-basic-scenes *args: apple-window-build
    python -m tools.desktop.native_basic --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} {{ args }}

# Verify indication delivery and the disable handshake with a pinned Rust DK-A owner.
radio-indication *args: apple-window-build
    python -m tools.desktop.native_subscription --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} {{ args }}

# Verify generic notification delivery and the disable handshake with a pinned Rust DK-A owner.
radio-notification *args: apple-window-build
    python -m tools.desktop.native_subscription --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} --mode notification {{ args }}

# Verify a peer-initiated end and a fresh GATT read on a new link to DK-A with the Rust owner.
# Native pins are required and missing inputs fail before opening a transport.
radio-recovery *args: apple-window-build
    python -m tools.desktop.native_recovery --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} {{ args }}

# Two-peer radio plans in the workbench window against both DKs. Native pins are required.
[macos]
apple-two-peers *args: apple-window-build
    python -m tools.desktop.native_two_peers --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} --scene radio-two-links {{ args }}
    python -m tools.desktop.native_two_peers --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} --scene radio-two-peers {{ args }}

# Drop DK-A through the legacy Python provider and prove a fresh read on DK-B. Reference lane.
[macos]
apple-peer-loss soak_seconds="0": apple-window-build
    python -m tools.desktop.peer_loss --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} --soak-seconds {{ quote(soak_seconds) }}

# Native Rust-fixture peer-loss: GAP_DISCONNECT on DK-A, surviving DK-B and unrequested end.
# Native pins are required; the legacy peer-loss recipe above remains available for reference.
[macos]
apple-native-peer-loss *args: apple-window-build
    python -m tools.desktop.native_peer_loss --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} {{ args }}

# All three peer-side fault plans in the workbench window, using the Rust fixture owner.
[macos]
apple-radio-faults *args: apple-window-build
    python -m tools.desktop.native_faults --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} {{ args }}

# Verify a caller-selected response-write refusal with the Rust fixture owner.
[macos]
apple-radio-write-reject *args: apple-window-build
    python -m tools.desktop.native_faults --window {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} --mode desktop-write-reject {{ args }}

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

# Same bundle identity against a started fixture (`tauri::radio-fixtures`): scan, connect, read.
bundle-radio-peer-gate: workbench-bundle
    #!/usr/bin/env sh
    set -eu
    product=$(python -m tools.tauri_mobile.product {{ workbench_root }}/tauri.conf.json)
    python -m tools.desktop.bundle_window \
        --app "{{ bundle_target_dir }}/debug/bundle/macos/${product}.app" \
        --scene {{ quote(scene_root + "/radio-gatt.json") }} \
        --scene-out {{ quote(".work/desktop-scenes/bundle-radio-gatt.json") }}
