# Desktop CLI and daemon (`bleng-desktop` CLI + `serve`) and shared Dashboard UI.
# The Tauri window/mobile lane lives in `just/tauri`.
set working-directory := "../.."

export CARGO_TARGET_DIR := env_var_or_default("CARGO_TARGET_DIR", justfile_directory() + "/.work/cargo-target")
target_dir := CARGO_TARGET_DIR
apple_target_dir := target_dir + "/apple"

# Type-check the desktop wire, engine, server, and CLI crates for every target.
check:
    cargo check -p bleng-wire -p bleng -p bleng-server -p bleng-client -p bleng-mcp -p bleng-desktop-cli --all-targets

# Run desktop wire, engine, server, and CLI unit tests (fake backend, no radio).
test:
    @python -m tools.io.run_quiet --test .work/logs/desktop-test.log -- cargo test -p bleng-wire -p bleng -p bleng-server -p bleng-client -p bleng-mcp -p bleng-desktop-cli

# Lint the desktop wire, engine, server, and CLI crates with `-D warnings`.
lint:
    cargo clippy -p bleng-wire -p bleng -p bleng-server -p bleng-client -p bleng-mcp -p bleng-desktop-cli --all-targets --no-deps -- -D warnings

# Type-check `bleng` with the Rust CoreBluetooth Apple backend enabled.
check-apple:
    cargo check -p bleng --features apple-backend --all-targets

# Run desktop, Tauri, scene, ABI, work-hygiene, and layout Python unit tests.
tool-test:
    @python -m tools.io.run_quiet --test .work/logs/desktop-tools.log -- python -m pytest -q tools/tests/desktop tools/tests/tauri tools/tests/scenes tools/tests/abi tools/tests/test_clean_work.py tools/tests/test_layout.py

# Build one distribution-ready CLI with the dashboard embedded and MCP built in.
cli-release: web
    cargo build --locked --release -p bleng-desktop-cli --bin bleng-desktop {{ if os() == "macos" { "--features apple-backend" } else { "" } }}

# Print desktop CLI capabilities and adapter snapshot against the fake backend.
cli-doctor:
    cargo run -q -p bleng-desktop-cli --bin bleng-desktop -- doctor --backend fake

# Run a short fake-backend CLI scan (development only, not RF).
cli-scan seconds="3":
    cargo run -q -p bleng-desktop-cli --bin bleng-desktop -- scan --backend fake --timeout {{ quote(seconds) }}

# Serve the shared Dashboard + WebSocket over loopback using the fake backend.
cli-serve-http addr="127.0.0.1:7654":
    cargo run -q -p bleng-desktop-cli --bin bleng-desktop -- serve --backend fake --http {{ quote(addr) }}

# Install locked pnpm dependencies for `frontends/dashboard`.
web-deps:
    cd frontends/dashboard && pnpm install --frozen-lockfile

# Type-check `frontends/dashboard`.
web-check:
    cd frontends/dashboard && pnpm run typecheck

# Build `frontends/dashboard/dist` and stamp its source content fingerprint.
web:
    cd frontends/dashboard && pnpm run build
    python -m tools.desktop.assets stamp --ui dashboard

# Verify `frontends/dashboard/dist` matches its sources by content hash.
web-stale:
    python -m tools.desktop.assets check --ui dashboard

# Run `frontends/dashboard` Vitest unit tests.
web-test:
    @python -m tools.io.run_quiet --test --cwd frontends/dashboard .work/logs/dashboard.log -- pnpm test

# Type-check, unit-test, and build `frontends/dashboard`.
web-gate: web-check web-test web

# Install locked pnpm dependencies for the Playwright desktop consumer suite.
consumer-deps:
    cd tests/consumers/desktop && pnpm install --frozen-lockfile

# Build `bleng-desktop` and run end-to-end Playwright browser tests against the fake backend.
desktop-e2e: web
    cargo build -q -p bleng-desktop-cli --bin bleng-desktop
    @python -m tools.io.run_quiet --test --cwd tests/consumers/desktop .work/logs/desktop-e2e.log -- pnpm run test

# Build `bleng-desktop` with the Rust Apple backend into its isolated target directory.
apple-build:
    CARGO_TARGET_DIR={{ quote(apple_target_dir) }} cargo build -p bleng-desktop-cli --bin bleng-desktop --features apple-backend

# Run a real macOS CoreBluetooth CLI scan (requires macOS Bluetooth permission).
apple-scan seconds="5":
    CARGO_TARGET_DIR={{ quote(apple_target_dir) }} cargo run -q -p bleng-desktop-cli --bin bleng-desktop --features apple-backend -- scan --backend apple --timeout {{ quote(seconds) }}

# Run passive browser radio scenes (`radio-ready`, `radio-scan`) against the Rust Apple backend.
[macos]
apple-scenes filter="":
    #!/usr/bin/env sh
    set -eu
    root=$(pwd)
    apple_dir={{ quote(apple_target_dir) }}
    case "$apple_dir" in
        /*) ;;
        *) apple_dir="$root/$apple_dir" ;;
    esac
    cd tests/consumers/desktop
    BLENG_DESKTOP_BIN="$apple_dir/debug/bleng-desktop" \
    BLENG_DESKTOP_BACKEND=apple \
    BLENG_DESKTOP_SCENES=radio \
    BLENG_RADIO_COORDINATION="$root/.work/apple-coordination-a" \
    pnpm run test {{ if filter != "" { "-g " + quote(filter) } else { "" } }}

# Run thin desktop daemon/browser RF smoke against a pinned Rust `nrfix gatt` DK-A (full 21-scene RF: `just rf::rust-apple`).
[macos]
[positional-arguments]
apple-native-basic-scenes *args: web apple-build
    python -m tools.desktop.native_basic --daemon {{ quote(apple_target_dir + "/debug/bleng-desktop") }} "$@"
