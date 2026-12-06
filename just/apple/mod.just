set working-directory := "../.."

# Public invocation stays `pixi run just apple <command>`; Apple recipes
# re-enter the dedicated local Pixi environment for their implementation steps.
apple_run := "pixi run -e apple-ci"

# The Apple production backend is Rust (`backends/apple`); this module holds host signing
# preflight, toolchain verification, and Apple tooling tests. Standalone native Swift SDK
# consumers (`tests/consumers/apple/bleng`) were retired on 2026-12-06 under cross-platform scope.

# Explicitly install the shared, version-checked XcodeGen development tool.
[macos]
install-tools:
    {{ apple_run }} python -m tools.platform.ios.xcodegen_toolchain install

# Grant a host authentication exemption for XCTest (human-only, requires root).
# XCTest requests automation mode on demand. The operator can observe UI Automation on the iPhone.
[macos]
enable-automation-mode:
    sudo automationmodetool enable-automationmode-without-authentication

# Interactively unlock the login keychain and authorize Apple signing tools without accepting a password argument.
[macos]
unlock-login-keychain:
    {{ apple_run }} python -m tools.platform.ios.signing_identity unlock-keychain

# Read-only, scenario-specific observations; no package build or project generation.
# prebuilt skips signing-key/XcodeGen requirements; a device is queried only if explicit.
[macos]
ios-device-doctor mode="build-signing" app="" device="" xctestrun="":
    {{ apple_run }} python -m tools.platform.ios.preflight --mode {{ quote(mode) }} --app {{ quote(app) }} --device {{ quote(device) }} --xctestrun {{ quote(xctestrun) }}

# Verify the selected macOS Xcode/Swift toolchain.
[macos]
swift-doctor:
    python -m tools.platform.ios.swift_toolchain verify

# Print resolved macOS Xcode/Swift toolchain paths and versions.
[macos]
swift-report:
    python -m tools.platform.ios.swift_toolchain report
