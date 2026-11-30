# The Tauri lane: two apps over one adapter.
#
# - `tests/consumers/tauri-bleng` — the automated workbench: pinned `data-testid` surface,
#   scene executor and the mobile shells.
# - `examples/tauri-quickstart` — the usage quickstart: one window, no scene apparatus.
# - `integrations/tauri-plugin-bleng` — the adapter both consume.
#
# The scene plans are lane-neutral data in `tests/scenes/`: every driver reads the same files
# (the webview executor here, the desktop consumer's Playwright runner, the mobile in-process
# lanes). No app embeds one.
set working-directory := "../.."

# Absolute on purpose: `swift build` runs from `platforms/apple`, so a relative path would
# resolve there instead of at the repository root. An override must be absolute too.
apple_bindings := env_var_or_default("BLEHUB_APPLE_UNIFFI_PACKAGE_PATH", justfile_directory() + "/.work/staged/apple-production-bindings")

# `pixi run` exports CARGO_TARGET_DIR=.work/cargo-target, so the recipes resolve binaries
# through it: a verify step must inspect the binary the build just wrote, not one left in
# a workspace-local `target/` by an out-of-pixi build.
target_dir := env_var_or_default("CARGO_TARGET_DIR", justfile_directory() + "/.work/cargo-target")

workbench_root := "tests/consumers/tauri-bleng"
# The neutral plan store: one JSON plan per capability, driven by every lane.
scene_root := "tests/scenes"
quickstart_root := "examples/tauri-quickstart"

[private]
require-apple-bindings:
    #!/usr/bin/env sh
    set -eu
    if [ ! -f {{quote(apple_bindings)}}/Package.swift ]; then
        echo "tauri: no bindings-only Apple package at {{apple_bindings}}; run \`pixi run just apple prepare\`" >&2
        exit 1
    fi

# ---------- the workbench (tests/consumers/tauri-bleng) ----------

# Type-check the workbench. `tauri::generate_context!` embeds `frontends/dashboard/dist`,
# so build the shared dashboard first.
workbench-check:
    just desktop::web
    rtk cargo check --manifest-path {{workbench_root}}/Cargo.toml

# Build the workbench window binary (not bundled). A GUI launch is a human step.
workbench-build:
    just desktop::web
    rtk cargo build --manifest-path {{workbench_root}}/Cargo.toml

# Build and then run the workbench: it takes over your screen.
workbench-run backend="fake":
    BLENG_DESKTOP_BACKEND={{quote(backend)}} {{quote(target_dir + "/debug/bleng-desktop-window")}}

# Fail-closed check that the built workbench carries the dashboard (a Tauri build without
# `custom-protocol` embeds nothing and opens a blank window; nothing else catches it).
window-verify:
    python -m tools.desktop_window verify {{quote(target_dir + "/debug/bleng-desktop-window")}}

# The deferred-owner path as a real app crate. Drives the function a platform bootstrap calls:
# one owner accepted, a second delivery refused, shutdown closes the state. Fake backend: no
# radio, no device, no Xcode/Gradle project.
workbench-test:
    rtk cargo test --manifest-path {{workbench_root}}/Cargo.toml

# Run one scene in the real workbench window: the plan drives the pinned surface, the receipt
# is the evidence, and the app exits by itself. Fake backend (no radio, no permission prompt).
scene name="scan":
    just desktop::web
    rtk cargo build --manifest-path {{workbench_root}}/Cargo.toml
    BLENG_DESKTOP_BACKEND=fake {{quote(target_dir + "/debug/bleng-desktop-window")}} --scene {{scene_root}}/{{name}}.json --scene-out .work/desktop-scenes/{{name}}.json

# Every fake-backend scene, in sequence: the scene files that are not `radio-*` (macOS real
# radio) or `mobile-radio-*` (phone) are exactly the fake lane, so a new one is picked up by
# being written. One receipt each under .work/desktop-scenes/; exits non-zero if any scene
# fails. Fake backend: no radio, no permission prompt, no clicks.
scenes:
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    rtk cargo build --manifest-path {{workbench_root}}/Cargo.toml
    status=0
    for scene in {{scene_root}}/*.json; do
        name=$(basename "$scene" .json)
        case "$name" in
            radio-*|mobile-radio-*) continue ;;
        esac
        echo "=== scene $name"
        BLENG_DESKTOP_BACKEND=fake {{quote(target_dir + "/debug/bleng-desktop-window")}} \
            --scene "$scene" \
            --scene-out ".work/desktop-scenes/$name.json" || status=1
    done
    exit "$status"

# Build the workbench with the real Apple backend linked (no bundle, no launch).
apple-window-build: require-apple-bindings
    just desktop::web
    BLEHUB_APPLE_UNIFFI_PACKAGE_PATH={{quote(apple_bindings)}} rtk cargo build --manifest-path {{workbench_root}}/Cargo.toml --features apple-backend

# The same symbol-owner gate over the workbench binary.
apple-window-verify:
    python -m tools.desktop_apple_link verify {{quote(target_dir + "/debug/bleng-desktop-window")}}

# Everything the Apple-linked workbench can prove without a radio, a window or a human.
apple-window-gate: apple-window-build apple-window-verify

# Cross-compile the plugin for a Tauri mobile target. The pinned pixi toolchain ships std for
# `aarch64-apple-darwin` only, so this fails closed with the exact command instead of pretending
# a mobile build was verified.
mobile-check target="aarch64-apple-ios":
    #!/usr/bin/env sh
    set -eu
    libdir=$(rustc --print target-libdir --target {{quote(target)}} 2>/dev/null || true)
    if [ -z "$libdir" ] || [ ! -d "$libdir" ]; then
        echo "tauri::mobile-check: this toolchain has no std for {{target}}" >&2
        echo "  install the target first (a toolchain step, not a build):" >&2
        echo "    rustup target add {{target}}" >&2
        echo "  then re-run: pixi run just tauri::mobile-check {{target}}" >&2
        exit 1
    fi
    rtk cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --target {{quote(target)}} --lib

# The workbench for a mobile target. Same fail-closed rule as `mobile-check`: the pinned
# toolchain has no std for these targets, and a check that cannot run is not a pass.
mobile-app-check target="aarch64-apple-ios":
    #!/usr/bin/env sh
    set -eu
    libdir=$(rustc --print target-libdir --target {{quote(target)}} 2>/dev/null || true)
    if [ -z "$libdir" ] || [ ! -d "$libdir" ]; then
        echo "tauri::mobile-app-check: this toolchain has no std for {{target}}" >&2
        echo "  install the target first (a toolchain step, not a build):" >&2
        echo "    rustup target add {{target}}" >&2
        echo "  then re-run: pixi run just tauri::mobile-app-check {{target}}" >&2
        exit 1
    fi
    rtk cargo check --manifest-path {{workbench_root}}/Cargo.toml --target {{quote(target)}} --lib

# Read the workbench iOS bootstrap back from the booted simulator: install the built app, launch
# it with the receipt variable, print the verdict. Needs a built app (see
# tests/consumers/tauri-bleng/APP.md) and exactly one booted simulator. Proves the deferred-owner
# handoff and the Swift Apple backend assembly — not RF: a simulator has no Bluetooth.
ios-bootstrap:
    python -m tools.tauri_mobile.ios_bootstrap

# Drive the iOS workbench with one scene plan on the booted simulator, in-process. The plan is
# pushed into the app's container and the launch selects the in-memory backend, because a
# simulator has no Bluetooth. Needs the built app (see APP.md) and exactly one booted simulator;
# this is not RF evidence.
ios-scene plan="scan" backend="fake":
    python -m tools.tauri_mobile.ios_scene \
        --plan {{scene_root}}/{{plan}}.json --backend {{backend}}

# Every fake-backend scene on the booted simulator, one launch each (the executor retires the
# owner at the end of a plan). The list is the scene files themselves — the same rule the desktop
# fake lane uses: no `radio-*`/`mobile-radio-*` prefix means the in-memory backend — so a new fake
# plan is picked up by being written. Software gate: the in-memory backend, no radio.
ios-scenes:
    #!/usr/bin/env sh
    set -eu
    status=0
    for scene in {{scene_root}}/*.json; do
        name=$(basename "$scene" .json)
        case "$name" in
            radio-*|mobile-radio-*) continue ;;
        esac
        echo "=== scene $name"
        python -m tools.tauri_mobile.ios_scene --plan "$scene" || status=1
    done
    exit "$status"

# Every fake-backend scene on the attached Android device, one app launch each. The same file
# rule as `ios-scenes` and the desktop lane: no `radio-*`/`mobile-radio-*` prefix. `--backend
# fake` pushes the marker the Kotlin bootstrap reads, so the in-memory backend is installed
# instead of the phone's controller (no permission prompt, no fixture). Software gate.
android-scenes backend="fake":
    #!/usr/bin/env sh
    set -eu
    status=0
    for scene in {{scene_root}}/*.json; do
        name=$(basename "$scene" .json)
        case "$name" in
            radio-*|mobile-radio-*) continue ;;
        esac
        echo "=== scene $name"
        python -m tools.tauri_mobile.android_scene \
            --backend {{ backend }} --plan "$scene" || status=1
    done
    exit "$status"

# Drive the built workbench Android app over adb: clear the receipts, launch the activity, print
# bootstrap + adapter, and optionally run one scene plan through the real dashboard. Arguments are
# positional: `just tauri::android-scene <plan> <coordination> <real|fake>` — the second slot may be
# empty, as in `tauri::android-scene tests/scenes/mobile-radio-descriptor.json "" fake`. `backend`
# defaults to `real`, and a fake launch is only valid when the receipt says `backend=fake`.
# A coordination directory turns on the fixture's notification handshake for the notify scene.
# Needs an installed debug APK; the build is a host-cargo step (see tests/consumers/tauri-bleng/APP.md).
# Physical control is the caller's decision.
android-scene plan="" coordination="" backend="real":
    #!/usr/bin/env sh
    set -eu
    if [ -n "{{ coordination }}" ]; then
        python -m tools.tauri_mobile.android_scene --backend {{ backend }} --plan "{{ plan }}" --coordination "{{ coordination }}"
    elif [ -n "{{ plan }}" ]; then
        python -m tools.tauri_mobile.android_scene --backend {{ backend }} --plan "{{ plan }}"
    else
        python -m tools.tauri_mobile.android_scene --backend {{ backend }}
    fi

# Freeze a fresh persistent session for one DK slot and start the provider-owned fixture.
# Physical control, so it is its own explicit command; `peripheral::nrf52840-stop` releases it.
# Only one fixture process is managed at a time, so A and B are brought up in turn, not together.
# A coordination directory switches on the fixture's `subscription-enabled` → set-value →
# `value-applied` handshake, which is how a later scene can observe a real notification.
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

# One self-contained real-radio indication run. The fixture starts in `indication`
# coordination; the plan's own `handoff` steps write the markers the fixture waits on
# (`subscription-enabled` after the App logs the subscription, `subscription-disabled` after the
# unsubscribe), because a host-side timer would race the App's own progress. Two facts are
# checked: the scene's receipt (the App received the value) and `value-applied` (the peer wrote
# it). This is the only plan with a `handoff` step.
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
        {{quote(target_dir + "/debug/bleng-desktop-window")}} \
        --scene {{scene_root}}/radio-indication.json \
        --scene-out .work/desktop-scenes/radio-indication.json || status=1
    test -f "$directory/value-applied" || status=1
    exit "$status"

# A peer-initiated end on real RF, then a re-link. The fixture's `passive-disconnect`
# coordination sets a value once the App subscribes, drops the link, and re-advertises; the
# plan's `handoff` steps say when the App has subscribed and seen the link, so the drop is a
# host decision rather than a race. The scene proves the App announces the unrequested end by
# itself and links the same peer again; the fixture's `recovery-ready` proves it re-advertised.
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
        {{quote(target_dir + "/debug/bleng-desktop-window")}} \
        --scene {{scene_root}}/radio-recovery.json \
        --scene-out .work/desktop-scenes/radio-recovery.json || status=1
    test -f "$directory/fault-triggered" || status=1
    test -f "$directory/recovery-ready" || status=1
    exit "$status"

# One declared peer-side CCC refusal. ARM binds the exact u16 the App will write to the
# descriptor of `updates` (fff20000): `01 00` for an enable, `00 00` for a disable. The enable
# case arms as soon as the peer appears; the disable case waits for the plan's
# `subscription-enabled` handoff, because the CCC must already be `01 00` to hold a disable.
# Two receipts: the App's scene (it saw ATT 14) and the peer's (it captured that exact write and
# left the CCC unchanged).
[private]
radio-ccc-hold mode scene: apple-window-build
    #!/usr/bin/env sh
    set -eu
    directory=.work/desktop-radio/{{ scene }}
    rm -rf "$directory"
    python -m tests.peripherals.nrf52840.desktop_ccc_fault control \
        --directory "$directory" --mode {{ quote(mode) }}
    request=$(python -m tests.peripherals.nrf52840.desktop_session --slot a | tail -1)
    echo "fixture session: $request"
    python -m tests.peripherals.nrf52840.provider direct-start \
        --fixture-request "$request" \
        --coordination-mode {{ quote(mode) }} \
        --coordination-path "$directory"
    trap 'python -m tests.peripherals.nrf52840.provider stop || true' EXIT
    status=0
    BLENG_SCENE_COORDINATION="$directory" BLENG_DESKTOP_BACKEND=apple \
        {{quote(target_dir + "/debug/bleng-desktop-window")}} \
        --scene {{scene_root}}/{{ scene }}.json \
        --scene-out .work/desktop-scenes/{{ scene }}.json || status=1
    python -m tests.peripherals.nrf52840.desktop_ccc_fault verify \
        --directory "$directory" || status=1
    exit "$status"

# The peer refuses the App's CCC enable: the App must report ATT 14 and no subscription.
radio-ccc-enable-reject:
    @just tauri::radio-ccc-hold desktop-ccc-enable-reject radio-ccc-enable-reject

# The peer refuses the App's CCC disable: the App must report ATT 14 and stay subscribed.
radio-ccc-disable-reject:
    @just tauri::radio-ccc-hold desktop-ccc-disable-reject radio-ccc-disable-reject

# Start both DKs as one pair, each from a freshly frozen `persistent` session, so a
# two-peer scene can see both advertisements at once. `radio-fixture` manages one peer; this
# manages the pair and records exactly the processes it started (state under
# `.work/desktop-radio/pair/fixture-pair.json`), so `radio-fixtures-stop` cannot reach
# anything else.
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

# The real-radio lane that needs no DK: the production Swift backend and the Mac's own
# controller. `radio-ready` proves the adapter and the authorizations, `radio-scan` proves
# advertising is observed.
scenes-radio: apple-window-build
    #!/usr/bin/env sh
    set -eu
    status=0
    for scene in radio-ready radio-scan; do
        echo "=== scene $scene"
        BLENG_DESKTOP_BACKEND=apple {{quote(target_dir + "/debug/bleng-desktop-window")}} \
            --scene {{scene_root}}/$scene.json \
            --scene-out .work/desktop-scenes/$scene.json || status=1
    done
    exit "$status"

# The peer lane against one already-started fixture (`tauri::radio-fixture a`): connect,
# repeated connect (the advertisement resumes after a disconnect), GATT discovery and a read.
scenes-radio-peer: apple-window-build
    #!/usr/bin/env sh
    set -eu
    status=0
    for scene in radio-connect radio-reconnect radio-gatt; do
        echo "=== scene $scene"
        BLENG_DESKTOP_BACKEND=apple {{quote(target_dir + "/debug/bleng-desktop-window")}} \
            --scene {{scene_root}}/$scene.json \
            --scene-out .work/desktop-scenes/$scene.json || status=1
    done
    exit "$status"

# The workbench as a real macOS `.app` (debug, unsigned; nothing is signed or published).
#
# Its **own** target directory on purpose: this app and `examples/tauri-quickstart` are both
# `BleHub.app` by productName, so a shared bundle path means whichever build ran last silently
# replaces the other — the same trap as `desktop::apple-gate` vs `desktop::test`.
bundle_target_dir := target_dir + "/workbench-bundle"
workbench_app := bundle_target_dir + "/debug/bundle/macos/BleHub.app"

workbench-bundle: require-apple-bindings
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    if ! command -v cargo-tauri >/dev/null 2>&1; then
        echo "tauri::workbench-bundle needs the Tauri CLI (human step):" >&2
        echo "  cargo install tauri-cli --version '^2' --locked" >&2
        exit 1
    fi
    cd {{workbench_root}} && BLEHUB_APPLE_UNIFFI_PACKAGE_PATH={{quote(apple_bindings)}} \
        CARGO_TARGET_DIR={{quote(bundle_target_dir)}} \
        cargo-tauri build --debug --features apple-backend --bundles app
    echo {{quote(workbench_app)}}

# Prove the **bundled** app's own Bluetooth grant, automatically.
#
# LaunchServices starts the bundle (so macOS keys the request to the *bundle* identity, not to the
# terminal that runs this recipe), the workbench's scene executor drives its own pinned surface,
# and `tools.desktop_bundle_window` judges the receipt — nobody has to read the window.
bundle-radio-gate: workbench-bundle
    pixi run python -m tools.desktop_bundle_window --app {{quote(workbench_app)}} \
        --scene {{quote(scene_root + "/radio-ready.json")}} \
        --scene-out {{quote(".work/desktop-scenes/bundle-radio-ready.json")}}

# The same bundle identity against a started fixture (`tauri::radio-fixtures`): scan, connect,
# read. This is the strongest form — a real link made by the bundled app itself.
bundle-radio-peer-gate: workbench-bundle
    pixi run python -m tools.desktop_bundle_window --app {{quote(workbench_app)}} \
        --scene {{quote(scene_root + "/radio-gatt.json")}} \
        --scene-out {{quote(".work/desktop-scenes/bundle-radio-gatt.json")}}

# One declared peer-side write fault. The fixture binds the exact write the window will send as
# soon as the link is up, waits for the firmware to report it captured that request, then applies
# the declared decision (`reject` or `commit`). Two receipts are checked: the scene says what the
# App saw, the fixture says what the peer did; neither side claims the other's fact.
#
# `payload` must match the scene's `type` text, and the engine caps a captured write at the
# current value's length (one byte for `fff10000`), so the default is `x`.
[private]
radio-write-hold slot payload decision scene: apple-window-build
    #!/usr/bin/env sh
    set -eu
    directory=.work/desktop-radio/write-{{ decision }}
    rm -rf "$directory"
    python -m tests.peripherals.nrf52840.desktop_fault control \
        --directory "$directory" --payload {{ quote(payload) }} --decision {{ quote(decision) }}
    request=$(python -m tests.peripherals.nrf52840.desktop_session --slot {{ slot }} | tail -1)
    echo "fixture session: $request"
    python -m tests.peripherals.nrf52840.provider direct-start \
        --fixture-request "$request" \
        --coordination-mode desktop-write-reject \
        --coordination-path "$directory"
    trap 'python -m tests.peripherals.nrf52840.provider stop || true' EXIT
    status=0
    BLENG_DESKTOP_BACKEND=apple {{quote(target_dir + "/debug/bleng-desktop-window")}} \
        --scene {{scene_root}}/{{ scene }}.json \
        --scene-out .work/desktop-scenes/{{ scene }}.json || status=1
    python -m tests.peripherals.nrf52840.desktop_fault verify --directory "$directory" || status=1
    exit "$status"

# The peer refuses the armed write: the App must report ATT status 14 and the peer must store
# nothing. Starts and stops its own fixture.
radio-write-reject slot="a" payload="x":
    @just tauri::radio-write-hold {{ slot }} {{ quote(payload) }} reject radio-write-reject

# The peer commits the armed write: the App must log a successful write and read the exact
# request back, and the peer receipt must show the commit.
radio-write-commit slot="a" payload="x":
    @just tauri::radio-write-hold {{ slot }} {{ quote(payload) }} commit radio-write-commit

# One declared peer-side write fault on the **Android** workbench. Same fixture contract as the
# desktop lane: the peer binds the exact write the app will send as soon as the link is up,
# waits for the firmware to report it captured that request, then applies the declared decision.
# Two receipts are checked: the scene says what the App saw, the fixture says what the peer did.
[private]
android-write-hold slot payload decision scene:
    #!/usr/bin/env sh
    set -eu
    directory=.work/desktop-radio/android-write-{{ decision }}
    rm -rf "$directory"
    python -m tests.peripherals.nrf52840.desktop_fault control \
        --directory "$directory" --payload {{ quote(payload) }} --decision {{ quote(decision) }}
    request=$(python -m tests.peripherals.nrf52840.desktop_session --slot {{ slot }} | tail -1)
    echo "fixture session: $request"
    python -m tests.peripherals.nrf52840.provider direct-start \
        --fixture-request "$request" \
        --coordination-mode desktop-write-reject \
        --coordination-path "$directory"
    trap 'python -m tests.peripherals.nrf52840.provider stop || true' EXIT
    status=0
    python -m tools.tauri_mobile.android_scene --plan {{scene_root}}/{{ scene }}.json || status=1
    python -m tests.peripherals.nrf52840.desktop_fault verify --directory "$directory" || status=1
    exit "$status"

# The peer refuses the armed write: the Android App must report the platform's ATT status 14 and
# the peer must store nothing. The Android backend words it "status 14"; the macOS plan
# (`radio-write-reject.json`) asserts CoreBluetooth's "att 14". Starts and stops its own fixture;
# the app must already be installed.
android-write-reject slot="a" payload="x":
    @just tauri::android-write-hold {{ slot }} {{ quote(payload) }} reject mobile-radio-write-reject

# The peer commits the armed write: the Android App must log a successful write and read the exact
# request back, and the peer receipt must show the commit.
android-write-commit slot="a" payload="x":
    @just tauri::android-write-hold {{ slot }} {{ quote(payload) }} commit radio-write-commit

# One connecting radio scene (`radio-connect`, `radio-reconnect`, `radio-gatt`,
# `radio-two-peers`). Precondition: the peer(s) are already advertising, e.g.
# `pixi run just tauri::radio-fixture a`.
scene-radio name="radio-connect": apple-window-build
    BLENG_DESKTOP_BACKEND=apple {{quote(target_dir + "/debug/bleng-desktop-window")}} \
        --scene {{scene_root}}/{{name}}.json \
        --scene-out .work/desktop-scenes/{{name}}.json

# ---------- the quickstart (examples/tauri-quickstart) ----------

# Type-check the quickstart. Same embedded-assets rule as the workbench.
quickstart-check:
    just desktop::web
    rtk cargo check --manifest-path {{quickstart_root}}/Cargo.toml

# Build the quickstart window binary (not bundled).
quickstart-build:
    just desktop::web
    rtk cargo build --manifest-path {{quickstart_root}}/Cargo.toml

# Build and then run the quickstart: it takes over your screen.
quickstart-run backend="fake":
    BLENG_DESKTOP_BACKEND={{quote(backend)}} {{quote(target_dir + "/debug/bleng-tauri-quickstart")}}

# The quickstart with the production Apple backend linked (no bundle, no launch).
quickstart-apple-build: require-apple-bindings
    just desktop::web
    BLEHUB_APPLE_UNIFFI_PACKAGE_PATH={{quote(apple_bindings)}} rtk cargo build --manifest-path {{quickstart_root}}/Cargo.toml --features apple-backend

# Fail-closed check that the built quickstart carries the dashboard.
quickstart-window-verify:
    python -m tools.desktop_window verify {{quote(target_dir + "/debug/bleng-tauri-quickstart")}}

# Build the macOS `.app` (unsigned). `tauri build` is a human-installed CLI and signing is a
# human step: this fails closed with the exact command instead of installing or signing.
quickstart-bundle: require-apple-bindings
    #!/usr/bin/env sh
    set -eu
    just desktop::web
    python -m tools.desktop_bundle check
    if command -v cargo-tauri >/dev/null 2>&1; then
        cd {{quickstart_root}} && BLEHUB_APPLE_UNIFFI_PACKAGE_PATH={{quote(apple_bindings)}} \
            cargo-tauri build --features apple-backend --bundles app
        exit 0
    fi
    echo "tauri::quickstart-bundle needs the Tauri CLI (human step):" >&2
    echo "  cargo install tauri-cli --version '^2' --locked" >&2
    echo "or run it from the UI project: pnpm --dir frontends/dashboard dlx @tauri-apps/cli build" >&2
    exit 1

# ---------- shared gates ----------

# Verify both apps' window icons match `tools/make_desktop_icon.py` (stdlib only).
icon-check:
    python -m tools.make_desktop_icon --check
    python -m tools.make_desktop_icon --check --out {{workbench_root}}/icons/icon.png

# Regenerate both apps' icons (and the macOS `.icns` the bundles need) after editing
# `tools/make_desktop_icon.py`.
icon:
    python -m tools.make_desktop_icon --icns
    python -m tools.make_desktop_icon --icns --out {{workbench_root}}/icons/icon.png

# Offline invariants of the quickstart's release bundle: bundling enabled and targeting an `.app`,
# identifier/product/version agreement, a fresh `.icns`, the Bluetooth usage strings plus
# entitlement, the embedded frontend and the window CSP.
bundle-check:
    python -m tools.desktop_bundle check

# Tauri plugin (`integrations/tauri-plugin-bleng`). It is a standalone workspace so the
# Tauri graph stays out of the root Cargo.lock: it is always built by manifest path.
plugin-check:
    # The production-shaped build first: no dev backend exists in it at all.
    rtk cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --lib
    rtk cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets --features dev-fake-backend

# The plugin's tests drive it through `tauri::test::MockRuntime`: the setup hook, the
# command body and the emit path are the production ones (fake backend, no window).
plugin-test:
    rtk cargo test --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --features dev-fake-backend

plugin-lint:
    rtk cargo clippy --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --lib -- -D warnings
    rtk cargo clippy --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets --features dev-fake-backend -- -D warnings

# Everything the Tauri slices can prove without a radio or a human.
gate: icon-check bundle-check plugin-check plugin-test plugin-lint workbench-test workbench-build window-verify quickstart-build quickstart-window-verify
    just desktop::tool-test
