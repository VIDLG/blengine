# Apple host toolchain, XcodeGen setup, keychain unlock, and iOS device preflight.
# The Apple production backend is pure Rust (`backends/apple`).
set working-directory := "../.."

apple_run := "pixi run -e apple-ci"

# Explicitly install the shared, version-checked XcodeGen development tool.
[macos]
install-tools:
    {{ apple_run }} python -m tools.platform.ios.xcodegen_toolchain install

# Interactively unlock the login keychain for local Apple development signing (human-only).
[macos]
unlock-login-keychain:
    {{ apple_run }} python -m tools.platform.ios.signing_identity unlock-keychain

# Run read-only iOS host/device preflight checks (`mode`: build-signing | prebuilt).
[macos]
ios-device-doctor mode="build-signing" app="" device="" xctestrun="":
    {{ apple_run }} python -m tools.platform.ios.preflight --mode {{ quote(mode) }} --app {{ quote(app) }} --device {{ quote(device) }} --xctestrun {{ quote(xctestrun) }}

# Verify the selected macOS Xcode and Swift toolchain.
[macos]
swift-doctor:
    python -m tools.platform.ios.swift_toolchain verify

# Print resolved macOS Xcode and Swift toolchain paths and versions.
[macos]
swift-report:
    python -m tools.platform.ios.swift_toolchain report
