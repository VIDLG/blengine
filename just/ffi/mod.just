# Stable UniFFI prebuilt binary builds (Android AAR & Apple XCFramework).
set working-directory := "../.."

android_run := "pixi run -e android"
apple_run := "pixi run -e apple-ci"

# Build, symbol-audit, and fingerprint the two-component Apple `BlengFfiNative.xcframework`.
[macos]
apple-bleng-package:
    {{ apple_run }} python -m tools.platform.ios.swift_toolchain verify
    {{ apple_run }} python -m tools.packaging.apple_uniffi
    python -m tools.packaging.fingerprint write apple-bleng

# Clean generated Android bindings/Gradle outputs and rebuild the Android AAR stage.
android-candidate-build:
    {{ android_run }} python -m tools.platform.android.run_android -- gradle -p crates/bleng-ffi/android :bindings:clean --no-daemon
    rm -rf .work/android-bleng/generated
    just ffi::android-bleng-build

# Build and ELF/Maven-audit the shared RN/Flutter `dev.blengine:bleng` Android AAR stage.
android-bleng-build:
    {{ android_run }} python -m tools.packaging.android_aar

# Re-audit staged Android Maven metadata, Java seams, manifest, keep rules, and ELFs without rebuilding.
android-bleng-audit:
    {{ android_run }} python -m tools.packaging.android_aar --audit-only
