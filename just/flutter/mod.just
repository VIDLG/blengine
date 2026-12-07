set working-directory := "../.."

flutter_integration := "integrations/flutter-bleng"
flutter_quickstart := "examples/flutter-bleng-quickstart"
flutter_host := "tests/consumers/flutter-bleng"

# Explicit maintainer setup: fetch and build the pinned Dart UniFFI generator under .work/uniffi-dart-port.
uniffi-dart-build-port:
    sh tools/uniffi-dart/build-port.sh

# Rebuild the host metadata image and regenerate checked-in Dart bindings + SHA256SUMS.
generate:
    sh {{ flutter_integration }}/scripts/regenerate-dart.sh

# Fail when the checked-in `lib/src/generated/` tree drifts from a fresh generation.
generated-check:
    sh {{ flutter_integration }}/scripts/check-dart-generated.sh

# Resolve Dart/Flutter dependencies for `flutter_bleng`.
[working-directory("integrations/flutter-bleng")]
pub-get:
    flutter pub get --suppress-analytics

# Run static analysis on `flutter_bleng` (handwritten facade, hook, and tests).
[working-directory("integrations/flutter-bleng")]
analyze:
    dart analyze --fatal-infos

# Run Flutter unit tests (offline, pure-Dart fakes + MethodChannel contract).
[working-directory("integrations/flutter-bleng")]
test:
    flutter test --suppress-analytics

# Build the macOS Apple-linked `libbleng_ffi.dylib` in its dedicated target directory.
[macos]
macos-bleng-build:
    cargo build --locked --lib -p bleng-ffi --features native-apple-owner --target-dir .work/cargo-target/apple

# Run the live macOS FFI smoke test against the real Apple-linked `libbleng_ffi.dylib`.
[macos]
macos-smoke: macos-bleng-build
    cd {{ flutter_integration }} && BLENG_MACOS_SMOKE=1 BLENG_MACOS_DYLIB={{ quote(justfile_directory() + "/.work/cargo-target/apple/debug/libbleng_ffi.dylib") }} flutter test test/macos_ffi_smoke_test.dart --suppress-analytics

# Analyze and run widget tests on both the quickstart sample and the RF consumer workbench.
apps-test:
    cd {{ flutter_quickstart }} && dart analyze --fatal-infos . && flutter test --suppress-analytics
    cd {{ flutter_host }} && dart analyze --fatal-infos . && flutter test --suppress-analytics

# Combined offline Flutter package + consumer verification gate.
gate: generated-check analyze test apps-test

# Build an R8-minified release APK for the formal Flutter consumer and verify the 28/28 JNI seam.
consumer-android-minify:
    cd {{ flutter_host }} && flutter build apk --release --target-platform android-arm64,android-x64 --suppress-analytics
    pixi run -e android python -m tools.platform.android.minified_seam --expect-minified --apk {{ flutter_host }}/build/app/outputs/flutter-apk/app-release.apk

# Build the formal Flutter consumer for macOS (bundles `bleng_ffi.framework` via `hook/build.dart`).
[macos]
consumer-macos-build: macos-bleng-build
    cd {{ flutter_host }} && flutter build macos --debug --suppress-analytics

# Build the formal Flutter consumer for iOS Simulator (links staged `BlengFfi`).
[macos]
consumer-ios-sim-build:
    cd {{ flutter_host }} && flutter build ios --simulator --no-codesign --suppress-analytics

# Build and sign the formal Flutter consumer for a physical iPhone using the local Apple Team ID
# from `blehub.local.toml` (`[apple].development_team`) or `BLEHUB_APPLE_DEVELOPMENT_TEAM`.
[macos]
consumer-ios-device-build:
    #!/usr/bin/env bash
    set -euo pipefail
    team="$(python -c 'from tools.local_config import resolve_local_value; print(resolve_local_value("apple", "development_team", "BLEHUB_APPLE_DEVELOPMENT_TEAM", None).value or "")')"
    if [ -z "$team" ]; then
        echo "missing [apple].development_team in blehub.local.toml or BLEHUB_APPLE_DEVELOPMENT_TEAM" >&2
        exit 2
    fi
    (
        cd {{ flutter_host }}
        flutter build ios --release --no-codesign --suppress-analytics
        xcodebuild -workspace ios/Runner.xcworkspace -scheme Runner -configuration Release -sdk iphoneos -allowProvisioningUpdates DEVELOPMENT_TEAM="$team" CODE_SIGN_STYLE=Automatic CONFIGURATION_BUILD_DIR="$PWD/build/ios/iphoneos" build
    )
    python -c 'from pathlib import Path; from tools.platform.ios.app_artifact import fingerprint; print("ios_tree_sha256=" + fingerprint(Path("{{ flutter_host }}/build/ios/iphoneos/Runner.app")))'

# Run one managed Android RF scene on the formal Flutter consumer.
[positional-arguments]
consumer-android-managed-scene scene +args:
    python -m tools.rf scene --surface flutter --platform android --scene {{ quote(scene) }} "$@"

# Run managed Android RF scenes in dependency order on the formal Flutter consumer.
[positional-arguments]
consumer-android-managed-sequence *args:
    python -m tools.rf sequence --surface flutter --platform android "$@"

# Run one managed iOS RF scene on the formal Flutter consumer.
[positional-arguments]
consumer-ios-managed-scene scene +args:
    python -m tools.rf scene --surface flutter --platform ios --scene {{ quote(scene) }} "$@"

# Run managed iOS RF scenes in dependency order on the formal Flutter consumer.
[positional-arguments]
consumer-ios-managed-sequence *args:
    python -m tools.rf sequence --surface flutter --platform ios "$@"

# Interactive OS-popup bonding check (`CreateBond` / `RemoveBond`) on physical Android.
[positional-arguments]
consumer-android-manual-bonding *args:
    python -m tools.rf manual-bonding --surface flutter --platform android "$@"

# Interactive bonding check on physical iPhone (verifies Apple `not_supported` refusal).
[macos]
[positional-arguments]
consumer-ios-manual-bonding *args:
    python -m tools.rf manual-bonding --surface flutter --platform ios "$@"
