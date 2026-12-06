# The Tauri usage quickstart (`examples/tauri-quickstart`).
#
# A minimal sample app with its own React + Astryx front end (`ui/`), kept separate from the
# workbench's dashboard so integrators never inherit test-host scaffolding.

apple_quickstart_dir := target_dir + "/quickstart-apple"

# Install the quickstart UI's build-time dependencies.
quickstart-ui-deps:
    cd examples/tauri-quickstart/ui && pnpm install --frozen-lockfile

# Build the quickstart UI into `examples/tauri-quickstart/ui/dist` and stamp its inputs.
quickstart-ui:
    cd examples/tauri-quickstart/ui && pnpm run build
    python -m tools.desktop.assets stamp --ui quickstart

# Verify the built quickstart UI still matches its sources by content hash.
quickstart-ui-stale:
    python -m tools.desktop.assets check --ui quickstart

# Type-check the quickstart.
quickstart-check:
    just tauri::quickstart-ui
    rtk cargo check --locked --manifest-path {{ quickstart_root }}/Cargo.toml

# Build the quickstart window binary (not bundled).
quickstart-build:
    just tauri::quickstart-ui
    rtk cargo build --locked --manifest-path {{ quickstart_root }}/Cargo.toml

# Build and then run the quickstart: it takes over your screen. Same target-directory rule as the
# workbench: a backend that needs the Apple feature resolves the binary that has it.
quickstart-run backend="fake":
    #!/usr/bin/env sh
    set -eu
    case "{{ backend }}" in
        fake) dir={{ quote(target_dir) }} ;;
        *) dir={{ quote(apple_quickstart_dir) }} ;;
    esac
    BLENG_DESKTOP_BACKEND={{ quote(backend) }} "$dir/debug/bleng-tauri-quickstart"

# The quickstart with the production Apple backend linked (no bundle, no launch).
quickstart-apple-build:
    just tauri::quickstart-ui
    CARGO_TARGET_DIR={{ quote(apple_quickstart_dir) }} rtk cargo build --locked --manifest-path {{ quickstart_root }}/Cargo.toml --features apple-backend

# Fail-closed check that the built quickstart carries its own front end.
quickstart-window-verify:
    python -m tools.desktop.window verify {{ quote(target_dir + "/debug/bleng-tauri-quickstart") }}

# Build the macOS `.app` (unsigned). `tauri build` is a human-installed CLI and signing is a
# human step: this fails closed with the exact command instead of installing or signing.
quickstart-bundle:
    #!/usr/bin/env sh
    set -eu
    just tauri::quickstart-ui
    python -m tools.desktop.bundle check quickstart
    if command -v cargo-tauri >/dev/null 2>&1; then
        cd {{ quickstart_root }} && cargo-tauri build --features apple-backend --bundles app
        exit 0
    fi
    echo "tauri::quickstart-bundle needs the Tauri CLI (human step):" >&2
    echo "  cargo install tauri-cli --version '^2' --locked" >&2
    echo "or run it from the UI project: pnpm --dir examples/tauri-quickstart/ui dlx @tauri-apps/cli build" >&2
    exit 1

# Verify the quickstart's Android **release** APK still carries the keep rules R8 would otherwise
# strip. Offline otherwise: SDK build-tools only, no device, and the APK is never signed.
quickstart-android-minify apk="":
    #!/usr/bin/env sh
    set -eu
    target="{{ if apk == "" { quickstart_root + "/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk" } else { apk } }}"
    if [ ! -f "$target" ]; then
        echo "tauri::quickstart-android-minify: no APK at $target" >&2
        echo "  build it with the system toolchain, or pass --apk" >&2
        exit 1
    fi
    python -m tools.platform.android.minified_seam --expect-minified --apk "$target"
