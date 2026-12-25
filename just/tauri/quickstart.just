# The Tauri usage quickstart (`examples/tauri-quickstart`).
apple_quickstart_dir := target_dir + "/quickstart-apple"

# Install locked pnpm dependencies for `examples/tauri-quickstart/ui`.
quickstart-ui-deps:
    cd examples/tauri-quickstart/ui && pnpm install --frozen-lockfile

# Build `examples/tauri-quickstart/ui/dist` and stamp its source content fingerprint.
quickstart-ui:
    cd examples/tauri-quickstart/ui && pnpm run build
    python -m tools.desktop.assets stamp --ui quickstart

# Verify `examples/tauri-quickstart/ui/dist` matches its sources by content hash.
quickstart-ui-stale:
    python -m tools.desktop.assets check --ui quickstart

# Type-check `examples/tauri-quickstart`.
quickstart-check:
    just tauri::quickstart-ui
    cargo check --locked --manifest-path {{ quickstart_root }}/Cargo.toml

# Build the Tauri quickstart window binary (unbundled).
quickstart-build:
    just tauri::quickstart-ui
    cargo build --locked --manifest-path {{ quickstart_root }}/Cargo.toml

# Run the built Tauri quickstart window (`backend`: fake | apple).
quickstart-run backend="fake":
    #!/usr/bin/env sh
    set -eu
    case {{ quote(backend) }} in
        fake) dir={{ quote(target_dir) }} ;;
        *) dir={{ quote(apple_quickstart_dir) }} ;;
    esac
    BLENG_DESKTOP_BACKEND={{ quote(backend) }} "$dir/debug/bleng-tauri-quickstart"

# Build the Tauri quickstart with the Rust Apple backend into its isolated target directory.
quickstart-apple-build:
    just tauri::quickstart-ui
    CARGO_TARGET_DIR={{ quote(apple_quickstart_dir) }} cargo build --locked --manifest-path {{ quickstart_root }}/Cargo.toml --features apple-backend

# Verify the built quickstart binary embeds its stamped UI assets.
quickstart-window-verify:
    python -m tools.desktop.window verify {{ quote(target_dir + "/debug/bleng-tauri-quickstart") }}

# Build the unsigned debug macOS `.app` bundle for `examples/tauri-quickstart` (requires `cargo-tauri`).
quickstart-bundle:
    #!/usr/bin/env sh
    set -eu
    just tauri::quickstart-ui
    python -m tools.desktop.bundle check quickstart
    root=$(pwd)
    bundle_dir={{ quote(apple_quickstart_dir) }}
    case "$bundle_dir" in
        /*) ;;
        *) bundle_dir="$root/$bundle_dir" ;;
    esac
    if command -v cargo-tauri >/dev/null 2>&1; then
        cd {{ quickstart_root }} && CARGO_TARGET_DIR="$bundle_dir" \
            cargo-tauri build --debug --features apple-backend --bundles app
        exit 0
    fi
    echo "tauri::quickstart-bundle needs the Tauri CLI (human step):" >&2
    echo "  cargo install tauri-cli --version '^2' --locked" >&2
    echo "or run it from the UI project: pnpm --dir examples/tauri-quickstart/ui dlx @tauri-apps/cli build" >&2
    exit 1

# Verify the quickstart's R8-minified Android release APK preserves the JNI seam.
quickstart-android-minify apk="":
    #!/usr/bin/env sh
    set -eu
    target={{ quote(if apk == "" { quickstart_root + "/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk" } else { apk }) }}
    if [ ! -f "$target" ]; then
        echo "tauri::quickstart-android-minify: no APK at $target" >&2
        echo "  build it with the system toolchain, or pass the APK path as an argument" >&2
        exit 1
    fi
    python -m tools.platform.android.minified_seam --expect-minified --apk "$target"
