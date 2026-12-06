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

# Connecting radio scenes in the workbench window against the Rust Apple backend.
# Precondition: the peer is already advertising (`tauri::radio-fixture a`).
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

# One self-contained real-radio indication run (starts & stops its own coordinated fixture).
radio-indication: apple-window-build
    #!/usr/bin/env sh
    set -eu
    directory=.work/desktop-radio/indication
    rm -rf "$directory"
    request=$(python -m tests.peripherals.nrf52840.desktop_session --slot a | tail -1)
    echo "fixture session: $request"
    python -m tests.peripherals.nrf52840.provider direct-start \
        --fixture-request "$request" \
        --coordination-mode indication \
        --coordination-path "$directory"
    trap 'python -m tests.peripherals.nrf52840.provider stop || true' EXIT
    status=0
    BLENG_SCENE_COORDINATION="$directory" BLENG_DESKTOP_BACKEND=apple \
        {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
        --scene {{ scene_root }}/radio-indication.json \
        --scene-out .work/desktop-scenes/radio-indication.json || status=1
    test -f "$directory/value-applied" || status=1
    exit "$status"

# A peer-initiated end on real RF, then a re-link (starts & stops its own coordinated fixture).
radio-recovery: apple-window-build
    #!/usr/bin/env sh
    set -eu
    directory=.work/desktop-radio/recovery
    rm -rf "$directory"
    request=$(python -m tests.peripherals.nrf52840.desktop_session --slot a | tail -1)
    echo "fixture session: $request"
    python -m tests.peripherals.nrf52840.provider direct-start \
        --fixture-request "$request" \
        --coordination-mode passive-disconnect \
        --coordination-path "$directory"
    trap 'python -m tests.peripherals.nrf52840.provider stop || true' EXIT
    status=0
    BLENG_SCENE_COORDINATION="$directory" BLENG_DESKTOP_BACKEND=apple \
        {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
        --scene {{ scene_root }}/radio-recovery.json \
        --scene-out .work/desktop-scenes/radio-recovery.json || status=1
    test -f "$directory/fault-triggered" || status=1
    test -f "$directory/recovery-ready" || status=1
    exit "$status"

# Two-peer radio plans in the workbench window against both DKs (managed & released on exit).
[macos]
apple-two-peers: apple-window-build
    #!/usr/bin/env sh
    set -eu
    root=$(pwd)
    python -m tests.peripherals.nrf52840.provider stop >/dev/null 2>&1 || true
    a=$(python -m tests.peripherals.nrf52840.desktop_session --slot a | tail -1)
    b=$(python -m tests.peripherals.nrf52840.desktop_session --slot b | tail -1)
    echo "pair sessions: $a $b"
    python -m tests.peripherals.nrf52840.multi_fixture start \
        --work-root "$root/.work/tauri-apple-pair" \
        --fixture-request "dk_a=$a" \
        --fixture-request "dk_b=$b"
    trap 'cd "$root" && python -m tests.peripherals.nrf52840.multi_fixture stop --work-root "$root/.work/tauri-apple-pair" || true' EXIT
    status=0
    for scene in radio-two-links radio-two-peers; do
        echo "=== scene $scene"
        BLENG_DESKTOP_BACKEND=apple \
            {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
            --scene {{ scene_root }}/$scene.json \
            --scene-out .work/desktop-scenes/$scene.json || status=1
    done
    exit "$status"

# All three peer-side fault plans in the workbench window (write-reject, ccc-enable/disable-reject).
[macos]
apple-radio-faults: apple-window-build
    #!/usr/bin/env sh
    set -eu
    root=$(pwd)
    directory="$root/.work/apple-coordination-a"
    status=0
    for pair in \
        "desktop-write-reject:radio-write-reject" \
        "desktop-ccc-enable-reject:radio-ccc-enable-reject" \
        "desktop-ccc-disable-reject:radio-ccc-disable-reject"
    do
        mode=${pair%%:*}
        scene=${pair##*:}
        just desktop::apple-fixture a "$mode" >/dev/null
        BLENG_DESKTOP_BACKEND=apple BLENG_SCENE_COORDINATION="$directory" \
            {{ quote(apple_workbench_dir + "/debug/bleng-desktop-window") }} \
            --scene {{ scene_root }}/$scene.json \
            --scene-out .work/desktop-scenes/$scene.json || status=1
        case "$mode" in
            desktop-write-reject)
                python -m tests.peripherals.nrf52840.desktop_fault verify --directory "$directory" || status=1
                ;;
            *)
                python -m tests.peripherals.nrf52840.desktop_ccc_fault verify --directory "$directory" || status=1
                ;;
        esac
        python -m tests.peripherals.nrf52840.provider stop >/dev/null 2>&1 || true
    done
    exit "$status"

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
