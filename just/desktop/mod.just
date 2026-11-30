# The desktop daemon sample: `bleng-desktop` (one-shot CLI + `serve`) and the dashboard
# the browser carrier serves. The Tauri lane (window, iOS, Android, plugin, consumer scenes)
# is `just/tauri`.
#
# The only wired backend today is the development fake: it never touches a radio
# and is not RF evidence. macOS reuses the Swift `AppleBleBackend` through the
# same host core.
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

# Type-check the macOS Apple-linked host. build.rs no-ops without the Apple staging env,
# so this verifies the Rust side only; `apple-gate` does the real link.
check-apple:
    rtk cargo check -p bleng-host --features apple-backend --all-targets

# The Apple staging the desktop lane links: the **bindings-only** package (`…-bindings`),
# i.e. Swift bindings + C header with no Rust archive. The static package embeds its own
# copy of `blehub`, so linking it into a Rust process duplicates every uniffi symbol and
# gives the handoff two ticket registries; `crates/bleng-host/build.rs` refuses it.
#
# Absolute on purpose: `swift build` runs from `platforms/apple`, so a relative path would
# resolve there instead of at the repository root. An override must be absolute too.
apple_bindings := env_var_or_default("BLEHUB_APPLE_UNIFFI_PACKAGE_PATH", justfile_directory() + "/.work/staged/apple-production-bindings")

# `pixi run` exports CARGO_TARGET_DIR=.work/cargo-target, so the recipes resolve binaries
# through it: a verify step must inspect the binary the build just wrote, not one left in
# a workspace-local `target/` by an out-of-pixi build.
target_dir := env_var_or_default("CARGO_TARGET_DIR", justfile_directory() + "/.work/cargo-target")

# The Apple-linked build gets its **own** target directory.
#
# `desktop::test`, `test::all` and every other recipe compile the same binary name from the same
# sources, so a shared artifact path means whichever build ran last silently wins: `cargo test`
# replaces the Apple-linked product with a feature-less one, and the failure only shows up later
# as `the Apple backend is not linked into this build`. That already produced a launchd job whose
# `last exit code = 1` for exactly this reason
# (`docs/testing/reports/2026-11-28-desktop-agent-load.md`). Separate directories make the two
# products unable to overwrite each other, at the cost of one extra compile cache.
apple_target_dir := target_dir + "/apple"

[private]
require-apple-bindings:
    #!/usr/bin/env sh
    set -eu
    if [ ! -f {{quote(apple_bindings)}}/Package.swift ]; then
        echo "desktop: no bindings-only Apple package at {{apple_bindings}}; run \`pixi run just apple prepare\`" >&2
        exit 1
    fi

# Build the Apple-linked CLI with a Swift toolchain and the staged bindings; never part
# of the default build. The product lands in `apple_target_dir`, so no other recipe can
# replace it (`just desktop::apple-gate` prints the path `agent install` should be run from).
apple-build: require-apple-bindings
    BLEHUB_APPLE_UNIFFI_PACKAGE_PATH={{quote(apple_bindings)}} CARGO_TARGET_DIR={{quote(apple_target_dir)}} rtk cargo build -p bleng-desktop-cli --bin bleng-desktop --features apple-backend

# Verify the linked CLI has one Apple/BleHub symbol owner and no second uniffi runtime.
# `python -m tools.desktop_apple_link verify <path>` inspects any other binary.
apple-verify:
    python -m tools.desktop_apple_link verify {{quote(apple_target_dir + "/debug/bleng-desktop")}}

# Build and then verify the Apple-linked CLI.
apple-gate: apple-build apple-verify

# Unit tests for the desktop tooling (Apple linkage checker, window asset gate, bundle invariants)
# and the Tauri lane's tools (iOS Apple link + bootstrap, Android owner patch + scene, and the
# consumer scene plans against the dashboard's `data-testid` vocabulary). Shared by
# `desktop::apple-gate` callers and `tauri::gate`.
tool-test:
    python -m unittest tools.test_desktop_apple_link tools.test_desktop_window tools.test_desktop_bundle -q
    python -m unittest tools.test_desktop_bundle_window -q
    python -m unittest tools.tests.tauri_mobile.test_ios_apple_link tools.tests.tauri_mobile.test_ios_bootstrap -q
    python -m unittest tools.tests.tauri_mobile.test_ios_scene -q
    python -m unittest tools.tests.tauri_mobile.test_android_owner_bootstrap tools.tests.tauri_mobile.test_android_scene -q
    python -m unittest tools.tests.tauri_mobile.test_scene_plans -q
    python -m unittest tools.tests.tauri_mobile.test_api_docs -q
    python -m unittest tools.tests.test_scene_catalog -q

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
# daemon and the Tauri window) read it at compile time.
web:
    cd frontends/dashboard && pnpm run build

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
