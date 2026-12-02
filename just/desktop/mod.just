# The desktop daemon sample: `bleng-desktop` (one-shot CLI + `serve`) and the dashboard
# the browser carrier serves. The Tauri lane (window, iOS, Android, plugin, consumer scenes)
# is `just/tauri`.
#
# The only wired backend today is the Rust CoreBluetooth one (`platforms/apple-rust`) or the
# development fake: the fake never touches a radio and is not RF evidence.
#
# Just runs a module's recipes from the module's own directory, and every path below
# (examples/…, integrations/…, .work/…) is repo-relative, so pin the working directory to
# the repository root, exactly as `just/apple/mod.just` does.
set working-directory := "../.."

# Type-check the desktop protocol, host, session and CLI for every target.
check:
    rtk cargo check -p bleng-protocol -p bleng-host -p bleng-server -p bleng-desktop-cli --all-targets

# Run the desktop protocol, host, session and CLI unit tests (fake backend, no radio).
# The protocol crate is listed explicitly: its round-trip tests are the wire contract,
# and resolving it only as a dependency would run none of them.
test:
    rtk cargo test -p bleng-protocol -p bleng-host -p bleng-server -p bleng-desktop-cli

# Lint the desktop protocol, host, session and CLI. `--no-deps`: bleng-supervisor has a
# pre-existing dead-code warning under the default feature set, so linting the
# dependency graph with `-D warnings` is not a desktop regression.
lint:
    rtk cargo clippy -p bleng-protocol -p bleng-host -p bleng-server -p bleng-desktop-cli --all-targets --no-deps -- -D warnings

# Type-check the Apple-linked host against the Rust CoreBluetooth backend.
check-apple:
    rtk cargo check -p bleng-host --features apple-rust-backend --all-targets

# `pixi run` exports CARGO_TARGET_DIR=.work/cargo-target, so the recipes resolve binaries
# through it: a gate must inspect the binary the build just wrote, not one left in a
# workspace-local `target/` by an out-of-pixi build.
target_dir := env_var_or_default("CARGO_TARGET_DIR", justfile_directory() + "/.work/cargo-target")


# Unit tests for the desktop tooling (window asset gate, bundle invariants)
# And the Tauri lane's tools (iOS/Android bootstrap + scene, the consumer scene plans against the
# dashboard's `data-testid` vocabulary, and the RN↔Tauri operation table). Shared by
# `desktop::check-apple` callers and `tauri::gate`.
tool-test:
    python -m unittest tools.test_desktop_window tools.test_desktop_bundle -q
    python -m unittest tools.test_desktop_assets -q
    python -m unittest tools.test_desktop_bundle_window -q
    python -m unittest tools.tests.tauri_mobile.test_ios_bootstrap -q
    python -m unittest tools.tests.tauri_mobile.test_ios_scene -q
    python -m unittest tools.tests.tauri_mobile.test_android_scene -q
    python -m unittest tools.tests.tauri_mobile.test_scene_plans -q
    python -m unittest tools.tests.tauri_mobile.test_api_docs -q
    python -m unittest tools.tests.test_tauri_workspaces -q
    python -m unittest tools.tests.test_plugin_jni -q
    python -m unittest tools.tests.test_plugin_minify -q
    python -m unittest tools.tests.test_clean_work -q
    python -m unittest tools.tests.test_scene_catalog -q
    python -m unittest tools.tests.test_handoff_vocabulary -q
    python -m unittest tools.tests.test_api_parity -q

# The RN↔Tauri operation table alone: adding an operation to one adapter fails here.
api-parity:
    python -m unittest tools.tests.test_api_parity -q

# Assemble the fake host and print capabilities plus the adapter snapshot.
cli-doctor:
    rtk cargo run -q -p bleng-desktop-cli --bin bleng-desktop -- doctor --backend fake

# Scan for a few seconds against the fake backend (development only, not RF).
cli-scan seconds="3":
    rtk cargo run -q -p bleng-desktop-cli --bin bleng-desktop -- scan --backend fake --timeout {{ seconds }}

# Serve the dashboard + WebSocket on loopback (fake backend, no radio).
# Prints the URL to open; the token file defaults to <socket>.token.
cli-serve-http addr="127.0.0.1:7654":
    rtk cargo run -q -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --http {{ addr }}

# Install the dashboard's build-time toolchain (Node and pnpm are provided by
# pixi; Node is not needed at runtime). `pnpm install` is the one command that
# may reach the network; `--frozen-lockfile` makes a dependency drift a failure.
web-deps:
    cd frontends/dashboard && pnpm install --frozen-lockfile

# Type-check the dashboard.
web-check:
    cd frontends/dashboard && pnpm run typecheck

# Build the dashboard into frontends/dashboard/dist; both Rust hosts that embed it (the
# daemon and the Tauri window) read it at compile time. The stamp records which inputs produced
# this build, so an embed cannot silently be older than the sources (`web-stale`).
web:
    cd frontends/dashboard && pnpm run build
    python -m tools.desktop_assets stamp --ui dashboard

# Is the built dashboard still the one these sources produce? Content, not timestamps.
web-stale:
    python -m tools.desktop_assets check --ui dashboard

# The quickstart's own front end (`examples/tauri-quickstart/ui`). It is a separate build from the
# dashboard on purpose: a sample that embedded the test host's machine surface would be neither
# minimal nor honest. Its only workspace imports are the plugin's guest source and the generated
# protocol schema, both aliased in `vite.config.ts`.
quickstart-ui-deps:
    cd examples/tauri-quickstart/ui && pnpm install --frozen-lockfile

quickstart-ui:
    cd examples/tauri-quickstart/ui && pnpm run build
    python -m tools.desktop_assets stamp --ui quickstart

quickstart-ui-stale:
    python -m tools.desktop_assets check --ui quickstart

# Run the dashboard's unit tests (pure reducers and the transport contract).
web-test:
    cd frontends/dashboard && pnpm test

# Type-check and test the dashboard, then build it.
web-gate: web-check web-test web

# Install the desktop consumer's own dependencies (Playwright; the system Chrome is used, so no
# browser download). One reviewed decision, like the UI package's install.
consumer-deps:
    cd tests/consumers/desktop && pnpm install --frozen-lockfile

# The desktop lane's complete test: build the real `bleng-desktop` and drive the shared dashboard
# in a real browser over its browser carrier (system Chrome, headless): hello -> host/adapter,
# scan -> advertisement, connect -> GATT, cancel, CSP intact, and the no-token refusal. The suite
# lives in `tests/consumers/desktop` because it spawns the binary, and the UI package may not.
# The Tauri window cannot be driven this way (WKWebView has no WebDriver/CDP endpoint); that lane
# is `tauri::scenes`.
desktop-e2e: web
    rtk cargo build -q -p bleng-desktop-cli --bin bleng-desktop
    cd tests/consumers/desktop && pnpm run test

# The Apple-linked build gets its **own** target directory: every other recipe compiles the same
# binary name from the same sources, so a shared artifact path means whichever build ran last
# silently wins and the failure only shows up later as "the Apple backend is not linked into
# this build" (`docs/testing/reports/2026-11-28-desktop-agent-load.md`).
apple_rust_target_dir := target_dir + "/apple-rust"

# Build the CLI with the Rust Apple backend. No Swift toolchain, no UniFFI staging and no
# backend handoff; the host constructs `blehub_apple::AppleBackend` directly.
apple-rust-build:
    CARGO_TARGET_DIR={{quote(apple_rust_target_dir)}} rtk cargo build -p bleng-desktop-cli --bin bleng-desktop --features apple-rust-backend

# Scan for a few seconds through the Rust Apple backend. Real radio: the binary needs the Mac's
# Bluetooth permission, and this is never part of a gate.
apple-rust-scan seconds="5":
    CARGO_TARGET_DIR={{quote(apple_rust_target_dir)}} rtk cargo run -q -p bleng-desktop-cli --bin bleng-desktop --features apple-rust-backend -- scan --backend apple-rust --timeout {{ seconds }}

# Arm one DK slot for the Rust Apple backend's radio scenes: persistent advertising plus the
# fixture's notification handshake. Physical control, so it is its own explicit command;
# `peripheral::nrf52840-stop` releases it. Not part of any gate.
[macos]
apple-rust-fixture slot="a" mode="notification":
    #!/usr/bin/env sh
    set -eu
    request=$(python -m tests.peripherals.nrf52840.desktop_session --slot {{ slot }} | tail -1)
    coordination="$PWD/.work/apple-rust-coordination-{{ slot }}"
    rm -rf "$coordination"
    mkdir -p "$coordination"
    case "{{ mode }}" in
        desktop-write-reject)
            python -m tests.peripherals.nrf52840.desktop_fault control \
                --directory "$coordination" --payload x --decision reject
            ;;
        desktop-ccc-enable-reject|desktop-ccc-disable-reject)
            python -m tests.peripherals.nrf52840.desktop_ccc_fault control \
                --directory "$coordination" --mode {{ quote(mode) }}
            ;;
    esac
    python -m tests.peripherals.nrf52840.provider stop >/dev/null 2>&1 || true
    python -m tests.peripherals.nrf52840.provider direct-start \
        --fixture-request "$request" \
        --coordination-path "$coordination" \
        --coordination-mode {{ quote(mode) }}
    echo "apple_rust_fixture_coordination=$coordination"

# The shared `radio-*` scene plans in a real browser against the Rust Apple backend.
# Real radio: needs the Mac's Bluetooth permission, and the plans that touch a peer need the DK
# armed (`apple-rust-fixture`). Plans that need a different fixture mode (recovery, indication,
# the fault plans, two peers) only pass with that mode. Optional `filter` is a Playwright `-g`
# regex, e.g. `"scene radio-(ready|scan)"`. Never part of a gate.
[macos]
apple-rust-scenes filter="":
    #!/usr/bin/env sh
    set -eu
    root=$(pwd)
    cd tests/consumers/desktop
    BLENG_DESKTOP_BIN="$root/.work/cargo-target/apple-rust/debug/bleng-desktop" \
    BLENG_DESKTOP_BACKEND=apple-rust \
    BLENG_DESKTOP_SCENES=radio \
    BLENG_RADIO_COORDINATION="$root/.work/apple-rust-coordination-a" \
    pnpm run test {{ if filter != "" { "-g " + quote(filter) } else { "" } }}

# The three peer-side fault plans against the Rust Apple backend, each with its own fixture mode
# and its own peer receipt. Physical control and real radio; never part of a gate.
[macos]
apple-rust-faults:
    #!/usr/bin/env sh
    set -eu
    root=$(pwd)
    directory="$root/.work/apple-rust-coordination-a"
    status=0
    for pair in \
        "desktop-write-reject:radio-write-reject" \
        "desktop-ccc-enable-reject:radio-ccc-enable-reject" \
        "desktop-ccc-disable-reject:radio-ccc-disable-reject"
    do
        mode=${pair%%:*}
        scene=${pair##*:}
        just desktop::apple-rust-fixture a "$mode" >/dev/null
        just desktop::apple-rust-scenes "scene $scene" || status=1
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

# The two-peer radio scenes against the Rust Apple backend: both DKs advertising at once.
# The pair is managed by `multi_fixture` (it records exactly the processes it started) and is
# released on exit. Physical control; never part of a gate.
[macos]
apple-rust-two-peers:
    #!/usr/bin/env sh
    set -eu
    root=$(pwd)
    python -m tests.peripherals.nrf52840.provider stop >/dev/null 2>&1 || true
    a=$(python -m tests.peripherals.nrf52840.desktop_session --slot a | tail -1)
    b=$(python -m tests.peripherals.nrf52840.desktop_session --slot b | tail -1)
    echo "pair sessions: $a $b"
    python -m tests.peripherals.nrf52840.multi_fixture start \
        --work-root "$root/.work/apple-rust-pair" \
        --fixture-request "dk_a=$a" \
        --fixture-request "dk_b=$b"
    trap 'cd "$root" && python -m tests.peripherals.nrf52840.multi_fixture stop --work-root "$root/.work/apple-rust-pair" || true' EXIT
    cd tests/consumers/desktop
    BLENG_DESKTOP_BIN="$root/.work/cargo-target/apple-rust/debug/bleng-desktop" \
    BLENG_DESKTOP_BACKEND=apple-rust \
    BLENG_DESKTOP_SCENES=radio \
    pnpm run test -g "scene radio-(two-links|two-peers)"
