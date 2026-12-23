# React Native BLEngine integration (`integrations/react-native-bleng`) and formal consumer gates.
# Managed mobile RF scenes live in `just/rf/mod.just` (`just rf::scene rn ...`).
set working-directory := "../.."

bleng_integration := "integrations/react-native-bleng"
formal_host := "tests/consumers/react-native-bleng"

# Install the formal React Native consumer's locked npm dependencies.
[working-directory("tests/consumers/react-native-bleng")]
formal-host-install:
    npm ci --ignore-scripts --no-audit --no-fund

# Type-check the formal React Native host and verify Android autolinking isolation.
[working-directory("tests/consumers/react-native-bleng")]
formal-host-check:
    npm run typecheck
    node -e 'const {execFileSync}=require("node:child_process"); const config=JSON.parse(execFileSync("./node_modules/.bin/react-native",["config","--platform","android"],{encoding:"utf8"})); const dependency=config.dependencies["@blengine/react-native-bleng"]; if (!dependency?.platforms?.android) throw new Error("RN Test Host Android dependency was not autolinked"); if (config.dependencies["@blehub/react-native-internal"]) throw new Error("transitional internal dependency leaked into formal host"); console.log("BLEngine RN Test Host autolinking passed")'

# Fetch and build the pinned `ubrn` JSI generator under `.work/ubrn-port`.
ubrn-build-port:
    sh tools/ubrn/build-port.sh

# Rebuild host metadata and regenerate `ubrn` JSI bindings and SHA256SUMS.
ubrn-generate:
    sh {{ bleng_integration }}/scripts/regenerate-ubrn.sh

# Verify checked-in `src/generated/` and `cpp/generated/` match a fresh `ubrn` run.
ubrn-generated-check:
    sh {{ bleng_integration }}/scripts/check-ubrn-generated.sh

# Build the formal React Native Android host (`variant`: debug | release).
formal-host-android-build variant="debug": formal-host-check
    python -m tools.react_native.autolinking_cache
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 {{ quote(".work/logs/formal-host-android-" + variant + "-build.log") }} -- pixi run -e android {{ formal_host }}/android/gradlew -p {{ formal_host }}/android {{ if variant == "debug" { ":app:assembleDebug :app:assembleDebugAndroidTest" } else if variant == "release" { ":app:assembleRelease" } else { error("formal-host-android-build variant must be debug or release") } }} --no-daemon

# Build an R8-minified release APK for the RN host and verify the JNI seam survives R8.
formal-host-android-minify:
    python -m tools.react_native.autolinking_cache
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 .work/logs/formal-host-android-minify-build.log -- pixi run -e android {{ formal_host }}/android/gradlew -p {{ formal_host }}/android :app:assembleRelease -PblengMinifyRelease=true --no-daemon
    pixi run -e android python -m tools.platform.android.minified_seam --expect-minified --apk {{ formal_host }}/android/app/build/outputs/apk/release/app-release.apk

# Run the formal React Native consumer Jest unit test suite.
formal-host-test:
    @python -m tools.io.run_quiet --test --cwd {{ formal_host }} .work/logs/rn-host.log -- npm test

# Build the formal React Native iOS simulator app via RN 0.89+ SwiftPM (`refresh_spm`: false | true).
formal-host-ios-build refresh_spm="false": stage-apple-bleng spm-manifest-check bleng-check formal-host-check
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 .work/logs/formal-host-ios-build.log -- pixi run -e apple-ci python -m tools.react_native.ios_consumer {{ if refresh_spm == "true" { "--refresh-spm" } else if refresh_spm == "false" { "" } else { error("refresh_spm must be true or false") } }}

# Build a signed React Native Release `.app` for one physical iPhone using local signing credentials.
[macos]
formal-host-ios-device-build device refresh_spm="false": stage-apple-bleng spm-manifest-check bleng-check formal-host-check
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 .work/logs/formal-host-ios-device-build.log -- pixi run -e apple-ci python -m tools.react_native.ios_consumer --device {{ quote(device) }} {{ if refresh_spm == "true" { "--refresh-spm" } else if refresh_spm == "false" { "" } else { error("refresh_spm must be true or false") } }}

# Run the Android CompanionDeviceManager presence instrumentation test on a physical device.
formal-host-android-companion-presence device: formal-host-android-build
    test -n {{ quote(device) }}
    pixi run -e android python -m tools.platform.android.run_instrumentation --device physical --serial {{ quote(device) }} --app-apk {{ formal_host }}/android/app/build/outputs/apk/debug/app-debug.apk --test-apk {{ formal_host }}/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk --test-component dev.blengine.reactnative.host.test/androidx.test.runner.AndroidJUnitRunner --test-class dev.blengine.reactnative.host.BlengCompanionPresenceInstrumentedTest --log {{ formal_host }}/android/build/companion-presence-test.log --timeout 180

# Run the real-device Android ReactHost reload owner-retirement gate.
formal-host-android-engine-reload device: formal-host-android-build
    test -n {{ quote(device) }}
    pixi run -e android python -m tools.react_native.engine_reload --device {{ quote(device) }} --app-apk {{ formal_host }}/android/app/build/outputs/apk/debug/app-debug.apk --test-apk {{ formal_host }}/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk --log {{ formal_host }}/android/build/engine-reload-test.log --authorize-bluetooth-permissions --use-root

# Run iOS simulator native JSI bridge tests (`BlengHostNativeTests`).
formal-host-ios-native-test simulator: formal-host-ios-build
    test -n {{ quote(simulator) }}
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 {{ formal_host }}/ios/build/native-test-run.log -- pixi run -e apple-ci xcodebuild -quiet -project {{ formal_host }}/ios/BlengHost.xcodeproj -scheme BlengHost -configuration Debug -destination {{ quote("platform=iOS Simulator,id=" + simulator) }} -derivedDataPath {{ formal_host }}/ios/build/simulator-derived CODE_SIGNING_ALLOWED=NO -only-testing:BlengHostNativeTests -parallel-testing-enabled NO -collect-test-diagnostics never test-without-building

# Build and run the Release bundled iOS simulator UI test suite (`BlengHostUITests`).
formal-host-ios-ui-test simulator: formal-host-ios-build
    test -n {{ quote(simulator) }}
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 {{ formal_host }}/ios/build/ui-test-build.log -- pixi run -e apple-ci xcodebuild -quiet -project {{ formal_host }}/ios/BlengHost.xcodeproj -scheme BlengHostUISimulator -configuration Release -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' -derivedDataPath {{ formal_host }}/ios/build/simulator-ui-derived CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO build-for-testing
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 {{ formal_host }}/ios/build/ui-test-run.log -- pixi run -e apple-ci xcodebuild -quiet -project {{ formal_host }}/ios/BlengHost.xcodeproj -scheme BlengHostUISimulator -configuration Release -destination {{ quote("platform=iOS Simulator,id=" + simulator) }} -derivedDataPath {{ formal_host }}/ios/build/simulator-ui-derived CODE_SIGNING_ALLOWED=NO -only-testing:BlengHostUITests -parallel-testing-enabled NO -collect-test-diagnostics never test-without-building

# Build a signed Debug iOS device `.app` for local testing (never installs or launches).
[macos]
[positional-arguments]
formal-host-ios-device-test-build *args: stage-apple-bleng spm-manifest-check bleng-check formal-host-check
    python -m tools.react_native.ios_device_build "$@"

# Release this repository's formal iOS App if it is still running on a device.
[positional-arguments]
formal-host-ios-release-app *args:
    python -m tools.platform.ios.app_cleanup "$@"

[private]
stage-apple-bleng:
    just ffi::apple-bleng-package
    test -f .work/staged/apple-bleng/Sources/BlengFfi/bleng_ffi.swift
    test -f .work/staged/apple-bleng/Sources/BlengFfi/bleng_core.swift
    test -d .work/staged/apple-bleng/BlengFfiNative.xcframework
    rm -rf .work/staged/apple-bleng-react-native {{ bleng_integration }}/apple-pods
    python -m tools.react_native.stage_apple
    test -d {{ bleng_integration }}/apple/BlengFfiNative.xcframework

[private]
spm-manifest-check:
    pixi run -e apple-ci swift package dump-package --package-path {{ bleng_integration }} > /dev/null

[private]
bleng-check:
    npm --prefix {{ bleng_integration }} run check

# Type-check `examples/react-native-bleng-quickstart` against the package source.
quickstart-typecheck:
    python -m tools.react_native.quickstart_typecheck

# Verify `examples/react-native-bleng-quickstart` transforms cleanly under Babel + React Compiler.
quickstart-compile:
    python -m tools.react_native.quickstart_compile

# Generate TypeDoc signature reference from `integrations/react-native-bleng/src/index.ts`.
api-site:
    npm run docs:api

# Validate TypeDoc signature generation without writing output (warnings fail).
api-site-check:
    npm run docs:api:check
