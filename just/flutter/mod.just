set working-directory := "../.."

flutter_integration := "integrations/flutter-bleng"
flutter_quickstart := "examples/flutter-bleng-quickstart"
flutter_host := "tests/consumers/flutter-bleng"

# Explicit maintainer setup: fetch and build the pinned Dart UniFFI generator under .work/uniffi-dart-port.
uniffi-dart-build-port:
    sh tools/uniffi-dart/build-port.sh

# Rebuild host metadata and regenerate Dart bindings, SHA256SUMS and both Apple anchors.
generate:
    sh {{ flutter_integration }}/scripts/regenerate-dart.sh

# Verify the checked-in Dart bindings and both Apple anchors against fresh generation.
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
test:
    @python -m tools.io.run_quiet --test --cwd {{ flutter_integration }} .work/logs/flutter.log -- flutter test --no-pub --suppress-analytics

# Build the standalone test/dev dylib for processes without the SwiftPM plugin.
[macos]
macos-bleng-build:
    cargo build --locked --lib -p bleng-ffi --features native-apple-owner --target-dir .work/cargo-target/apple

# Run the live macOS FFI smoke test against the real Apple-linked `libbleng_ffi.dylib`.
[macos]
macos-smoke: macos-bleng-build
    cd {{ flutter_integration }} && BLENG_MACOS_SMOKE=1 BLENG_MACOS_DYLIB={{ quote(justfile_directory() + "/.work/cargo-target/apple/debug/libbleng_ffi.dylib") }} flutter test test/macos_ffi_smoke_test.dart --suppress-analytics

# Build an isolated macOS Debug + Release app offline from existing DEV pub and Apple packages.
[macos]
macos-archive-smoke:
    python -m tools.packaging.flutter_apple_smoke --dist {{quote(env_var_or_default("BLENG_DIST", justfile_directory() + "/dist"))}}

# Analyze and run widget tests on both the quickstart sample and the RF consumer workbench.
apps-test:
    cd {{ flutter_quickstart }} && dart analyze --fatal-infos .
    @python -m tools.io.run_quiet --test --cwd {{ flutter_quickstart }} .work/logs/flutter-quickstart.log -- flutter test --no-pub --suppress-analytics
    cd {{ flutter_host }} && dart analyze --fatal-infos .
    @python -m tools.io.run_quiet --test --cwd {{ flutter_host }} .work/logs/flutter-host.log -- flutter test --no-pub --suppress-analytics

# Combined offline Flutter package + consumer verification gate.
gate: generated-check analyze test apps-test

# Build an R8-minified release APK for the formal Flutter consumer and verify the 28/28 JNI seam.
consumer-android-minify:
    cd {{ flutter_host }} && flutter build apk --release --target-platform android-arm64,android-x64 --suppress-analytics
    pixi run -e android python -m tools.platform.android.minified_seam --expect-minified --apk {{ flutter_host }}/build/app/outputs/flutter-apk/app-release.apk

# Link the staged static SwiftPM XCFramework and verify process exports in the macOS host.
[macos]
consumer-macos-build:
    cd {{ flutter_host }} && env -u BLENG_MACOS_DYLIB -u BLENG_FFI_LIBRARY_PATH flutter build macos --debug --suppress-analytics
    python {{ flutter_integration }}/scripts/generate-ios-ffi-anchor.py --check --macos-app {{ flutter_host }}/build/macos/Build/Products/Debug/flutter_bleng_host.app

# Build the formal Flutter consumer for iOS Simulator (links staged `BlengFfiNative`).
[macos]
consumer-ios-sim-build:
    cd {{ flutter_host }} && flutter build ios --simulator --no-codesign --suppress-analytics

# Build and sign the formal Flutter consumer for a physical iPhone using the local Apple Team ID
# from `blengine.local.toml` (`[apple].development_team`) or `BLENG_APPLE_DEVELOPMENT_TEAM`.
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
