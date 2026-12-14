set working-directory := "../.."

# Stable UniFFI cross-language runtime gates for the unified `bleng-ffi` image.

android_run := "pixi run -e android"
apple_run := "pixi run -e apple-ci"


# Formal BLEngine package: the shipped two-component (`bleng_core` + `bleng_ffi`) Apple image.
[macos]
apple-bleng-package:
    {{ apple_run }} python -m tools.platform.ios.swift_toolchain verify
    {{ apple_run }} python -m tools.packaging.apple_uniffi
    python -m tools.packaging.fingerprint write apple-bleng

# Explicit clean candidate reconstruction; ordinary checks keep Cargo/Gradle incremental state.
# Only generated bindings/JNI and the owning Gradle build output are cleaned.
android-candidate-build:
    {{ android_run }} python -m tools.platform.android.run_android -- gradle -p crates/bleng-ffi/android :bindings:clean --no-daemon
    rm -rf .work/android-bleng/generated
    just ffi::android-bleng-build

# Formal `bleng_core+bleng_ffi` Android AAR build & ELF audit for React Native.
# Static only: never selects, installs on, or starts an Android device.
android-bleng-build:
    {{ android_run }} python -m tools.packaging.android_aar

# Re-audit the staged BLEngine AAR ELFs with NDK llvm-nm, without rebuilding.
android-bleng-audit:
    {{ android_run }} python -m tools.packaging.android_aar --audit-only
