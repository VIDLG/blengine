# Flutter FFI plugin (`flutter_bleng`) for Android, iOS, and macOS.
# Managed mobile RF scenes live in `just/rf/mod.just` (`just rf::scene flutter ...`).
set working-directory := "../.."

flutter_integration := "integrations/flutter-bleng"
flutter_quickstart := "examples/flutter-bleng-quickstart"
flutter_host := "tests/consumers/flutter-bleng"

# Fetch and build the pinned `uniffi-dart` generator under `.work/uniffi-dart-port`.
uniffi-dart-build-port:
    sh tools/uniffi-dart/build-port.sh

# Rebuild host metadata and regenerate Dart bindings, SHA256SUMS, and both Apple anchors.
generate:
    sh {{ flutter_integration }}/scripts/regenerate-dart.sh

# Verify checked-in Dart bindings and both Apple anchors match a fresh generation.
generated-check:
    sh {{ flutter_integration }}/scripts/check-dart-generated.sh

# Resolve Dart/Flutter dependencies for `flutter_bleng`.
[working-directory("integrations/flutter-bleng")]
pub-get:
    flutter pub get --suppress-analytics

# Run static analysis (`dart analyze --fatal-infos`) on `flutter_bleng`.
[working-directory("integrations/flutter-bleng")]
analyze:
    dart analyze --fatal-infos

# Run offline Flutter unit tests for `flutter_bleng`.
test:
    @python -m tools.io.run_quiet --test --cwd {{ flutter_integration }} .work/logs/flutter.log -- flutter test --no-pub --suppress-analytics

# Build the standalone macOS debug `libbleng_ffi.dylib` for local FFI smoke tests.
[macos]
macos-bleng-build:
    cargo build --locked --lib -p bleng-ffi --features native-apple-owner --target-dir .work/cargo-target/apple

# Run the live macOS FFI smoke test against the Apple-linked `libbleng_ffi.dylib`.
[macos]
macos-smoke: macos-bleng-build
    cd {{ flutter_integration }} && BLENG_MACOS_SMOKE=1 BLENG_MACOS_DYLIB={{ quote(justfile_directory() + "/.work/cargo-target/apple/debug/libbleng_ffi.dylib") }} flutter test test/macos_ffi_smoke_test.dart --suppress-analytics

# Build an isolated macOS Debug + Release Flutter app offline from staged `dist/` archives.
[macos]
macos-archive-smoke:
    python -m tools.packaging.flutter_apple_smoke --dist {{ quote(env_var_or_default("BLENG_DIST", justfile_directory() + "/dist")) }}

# Analyze and run widget/unit tests on both the Flutter quickstart and RF consumer workbench.
apps-test:
    cd {{ flutter_quickstart }} && dart analyze --fatal-infos .
    @python -m tools.io.run_quiet --test --cwd {{ flutter_quickstart }} .work/logs/flutter-quickstart.log -- flutter test --no-pub --suppress-analytics
    cd {{ flutter_host }} && dart analyze --fatal-infos .
    @python -m tools.io.run_quiet --test --cwd {{ flutter_host }} .work/logs/flutter-host.log -- flutter test --no-pub --suppress-analytics

# Run the combined offline Flutter plugin, generated-binding, and consumer test gate.
gate: generated-check analyze test apps-test

# Build an R8-minified release APK for the Flutter consumer and verify the 30/30 JNI seam.
consumer-android-minify:
    cd {{ flutter_host }} && flutter build apk --release --target-platform android-arm64,android-x64 --suppress-analytics
    pixi run -e android python -m tools.platform.android.minified_seam --expect-minified --apk {{ flutter_host }}/build/app/outputs/flutter-apk/app-release.apk

# Build the Flutter consumer for macOS and verify linked static XCFramework symbol exports.
[macos]
consumer-macos-build:
    cd {{ flutter_host }} && env -u BLENG_MACOS_DYLIB -u BLENG_FFI_LIBRARY_PATH flutter build macos --debug --suppress-analytics
    python {{ flutter_integration }}/scripts/generate-ios-ffi-anchor.py --check --macos-app {{ flutter_host }}/build/macos/Build/Products/Debug/flutter_bleng_host.app

# Build the formal Flutter consumer for iOS Simulator (links staged `BlengFfiNative`).
[macos]
consumer-ios-sim-build:
    cd {{ flutter_host }} && flutter build ios --simulator --no-codesign --suppress-analytics

# Build and sign the Flutter consumer Release `.app` for a physical iPhone using local team config.
[macos]
consumer-ios-device-build:
    #!/usr/bin/env bash
    set -euo pipefail
    team="$(python -c 'from tools.local_config import resolve_local_value; print(resolve_local_value("apple", "development_team", "BLENG_APPLE_DEVELOPMENT_TEAM", None).value or "")')"
    if [ -z "$team" ]; then
        echo "missing [apple].development_team in blengine.local.toml or BLENG_APPLE_DEVELOPMENT_TEAM" >&2
        exit 2
    fi
    (
        cd {{ flutter_host }}
        flutter build ios --release --no-codesign --suppress-analytics
        xcodebuild -project ios/Runner.xcodeproj -scheme Runner -configuration Release -sdk iphoneos -allowProvisioningUpdates DEVELOPMENT_TEAM="$team" CODE_SIGN_STYLE=Automatic CONFIGURATION_BUILD_DIR="$PWD/build/ios/iphoneos" build
    )
    python -c 'from pathlib import Path; from tools.platform.ios.app_artifact import fingerprint; print("ios_tree_sha256=" + fingerprint(Path("{{ flutter_host }}/build/ios/iphoneos/Runner.app")))'
