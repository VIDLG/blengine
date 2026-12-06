set working-directory := "../.."

bleng_integration := "integrations/react-native-bleng"
formal_host := "tests/consumers/react-native-bleng"

# Install the formal React Native consumer's locked npm dependencies.
[working-directory("tests/consumers/react-native-bleng")]
formal-host-install:
    npm ci --ignore-scripts --no-audit --no-fund

# Read-only dependency use: bootstrap/lock changes require explicit formal-host-install.
[working-directory("tests/consumers/react-native-bleng")]
formal-host-check:
    npm run typecheck
    node -e 'const {execFileSync}=require("node:child_process"); const config=JSON.parse(execFileSync("./node_modules/.bin/react-native",["config","--platform","android"],{encoding:"utf8"})); const dependency=config.dependencies["@blengine/react-native-bleng"]; if (!dependency?.platforms?.android) throw new Error("formal RN Android dependency was not autolinked"); if (config.dependencies["@blehub/react-native-internal"]) throw new Error("transitional internal dependency leaked into formal host"); console.log("formal RN consumer autolinking passed")'

# Explicit maintainer setup: fetch and build the pinned JSI generator under .work/ubrn-port.
ubrn-build-port:
    sh tools/ubrn/build-port.sh

# Rebuild the host metadata image and regenerate the JSI bindings and their SHA256SUMS.
ubrn-generate:
    sh {{ bleng_integration }}/scripts/regenerate-ubrn.sh

# Fail when the checked-in `src/generated/` or `cpp/generated/` tree drifts from a fresh generation
# with the pinned generator. The output is checked in because consumers never run the generator;
# this recipe is what makes "checked in" mean "reproducible".
ubrn-generated-check:
    sh {{ bleng_integration }}/scripts/check-ubrn-generated.sh

# Debug includes native contract tests; explicit release packages JS without Metro.
formal-host-android-build variant="debug": formal-host-check
    # A cache generated from another checkout makes Gradle configure projects under the old
    # absolute path; clear it so the next configuration regenerates it from this root.
    python -m tools.react_native.autolinking_cache
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 {{ quote(".work/logs/formal-host-android-" + variant + "-build.log") }} -- pixi run -e android {{ formal_host }}/android/gradlew -p {{ formal_host }}/android {{ if variant == "debug" { ":app:assembleDebug :app:assembleDebugAndroidTest" } else if variant == "release" { ":app:assembleRelease" } else { error("formal-host-android-build variant must be debug or release") } }} --no-daemon

# A minified release is a different program: R8 drops whatever is only named at run time. This
# builds the host with `enableProguardInReleaseBuilds` forced on and reads the shipped dex, so a
# keep rule that goes missing fails here instead of on a phone. Offline: SDK build-tools only, no
# device. The same verifier applies to any other minified APK (`--apk`, `--surface`).
formal-host-android-minify:
    python -m tools.react_native.autolinking_cache
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 .work/logs/formal-host-android-minify-build.log -- pixi run -e android {{ formal_host }}/android/gradlew -p {{ formal_host }}/android :app:assembleRelease -PblengMinifyRelease=true --no-daemon
    pixi run -e android python -m tools.platform.android.minified_seam --expect-minified --apk {{ formal_host }}/android/app/build/outputs/apk/release/app-release.apk

# Formal App tests mock only the public package boundary.
[working-directory("tests/consumers/react-native-bleng")]
formal-host-test:
    npm test

# Ordinary builds verify local Pods evidence; only explicit true permits refresh/network.
formal-host-ios-build refresh_pods="false": stage-apple-bleng spm-manifest-check bleng-check formal-host-check
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 .work/logs/formal-host-ios-build.log -- pixi run -e apple-ci python -m tools.react_native.ios_consumer {{ if refresh_pods == "true" { "--refresh-pods" } else if refresh_pods == "false" { "" } else { error("refresh_pods must be true or false") } }}

# Signed App for one physical iPhone. Uses only signing material already on this Mac
# (Team, Apple Development identity, downloaded development profile) and never requests
# a provisioning update, registers a device or touches an Apple account. Pods are keyed by
# the package's own spec/bridge hashes, so a changed spec needs the explicit refresh: a
# device build must never silently compile against an older preparation than it claims.
[macos]
formal-host-ios-device-build device refresh_pods="false": stage-apple-bleng spm-manifest-check bleng-check formal-host-check
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 .work/logs/formal-host-ios-device-build.log -- pixi run -e apple-ci python -m tools.react_native.ios_consumer --device {{ quote(device) }} {{ if refresh_pods == "true" { "--refresh-pods" } else if refresh_pods == "false" { "" } else { error("refresh_pods must be true or false") } }}

# Platform-simulated companion presence through the real backend and the library's own
# CompanionDeviceService. CDM creates a synthetic association for this package and simulates
# appear/disappear; no chooser, no physical peer and no RF. The test creates and removes the
# association itself, and asserts the presence lane reports both transitions with one key.
formal-host-android-companion-presence device: formal-host-android-build
    test -n {{ quote(device) }}
    pixi run -e android python -m tools.platform.android.run_instrumentation --device physical --serial {{ quote(device) }} --app-apk {{ formal_host }}/android/app/build/outputs/apk/debug/app-debug.apk --test-apk {{ formal_host }}/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk --test-component dev.blengine.reactnative.host.test/androidx.test.runner.AndroidJUnitRunner --test-class dev.blengine.reactnative.host.BlengCompanionPresenceInstrumentedTest --log {{ formal_host }}/android/build/companion-presence-test.log --timeout 180

# Real-device engine reload gate: start a session, reload the React host, and start a second
# session. A successor refused by the "one Android owner per process" guard means the old
# owner was not retired on JS teardown. No fixture and no Bluetooth permission are needed.
formal-host-android-engine-reload device: formal-host-android-build
    test -n {{ quote(device) }}
    pixi run -e android python -m tools.react_native.engine_reload --device {{ quote(device) }} --app-apk {{ formal_host }}/android/app/build/outputs/apk/debug/app-debug.apk --test-apk {{ formal_host }}/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk --log {{ formal_host }}/android/build/engine-reload-test.log --authorize-bluetooth-permissions --use-root

formal-host-ios-native-test simulator: formal-host-ios-build
    test -n {{ quote(simulator) }}
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 {{ formal_host }}/ios/build/native-test-run.log -- pixi run -e apple-ci xcodebuild -quiet -workspace {{ formal_host }}/ios/BleHubBlengHost.xcworkspace -scheme BleHubBlengHost -configuration Debug -destination {{ quote("platform=iOS Simulator,id=" + simulator) }} -derivedDataPath {{ formal_host }}/ios/build/simulator-derived CODE_SIGNING_ALLOWED=NO -only-testing:BleHubBlengHostNativeTests -parallel-testing-enabled NO -collect-test-diagnostics never test-without-building

# Release bundled UI gate. The UI-only scheme builds App + UI tests without the
# native @testable target, so no testability override enters the production App.
formal-host-ios-ui-test simulator: formal-host-ios-build
    test -n {{ quote(simulator) }}
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 {{ formal_host }}/ios/build/ui-test-build.log -- pixi run -e apple-ci xcodebuild -quiet -workspace {{ formal_host }}/ios/BleHubBlengHost.xcworkspace -scheme BleHubBlengHostUISimulator -configuration Release -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' -derivedDataPath {{ formal_host }}/ios/build/simulator-ui-derived CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO build-for-testing
    python -m tools.io.run_quiet --no-tty --progress-seconds 20 {{ formal_host }}/ios/build/ui-test-run.log -- pixi run -e apple-ci xcodebuild -quiet -workspace {{ formal_host }}/ios/BleHubBlengHost.xcworkspace -scheme BleHubBlengHostUISimulator -configuration Release -destination {{ quote("platform=iOS Simulator,id=" + simulator) }} -derivedDataPath {{ formal_host }}/ios/build/simulator-ui-derived CODE_SIGNING_ALLOWED=NO -only-testing:BleHubBlengHostUITests -parallel-testing-enabled NO -collect-test-diagnostics never test-without-building

# Run one managed Android RF scene (`scan`, `notification`, `io`, etc.) on a physical device.
# No build, firmware provisioning or reset is a prerequisite.
[positional-arguments]
formal-host-android-managed-scene scene +args:
    python -m tools.rf scene --surface rn --platform android --scene {{ quote(scene) }} "$@"

# Run managed Android RF scenes in dependency order (`--tier gate|full`, `--only a,b`).
[positional-arguments]
formal-host-android-managed-sequence *args:
    python -m tools.rf sequence --surface rn --platform android "$@"

# Interactive OS-popup bonding check (`CreateBond` / `RemoveBond`) on physical Android.
# Excluded from unattended tiers; requires a human to approve the system pairing dialog.
[positional-arguments]
formal-host-android-manual-bonding *args:
    python -m tools.rf manual-bonding --surface rn --platform android "$@"

# Run one managed iOS RF scene (`scan`, `notification`, `io`, etc.) on a physical iPhone.
# No build, firmware provisioning or reset is a prerequisite.
[positional-arguments]
formal-host-ios-managed-scene scene +args:
    python -m tools.rf scene --surface rn --platform ios --scene {{ quote(scene) }} "$@"

# Produce the signed Debug device App from the formal host project using local signing material.
# Never installs, launches or registers.
[macos]
[positional-arguments]
formal-host-ios-device-test-build *args: stage-apple-bleng spm-manifest-check bleng-check formal-host-check
    python -m tools.react_native.ios_device_build "$@"

# Release this repository's own formal iOS App if it is still running.
[positional-arguments]
formal-host-ios-release-app *args:
    python -m tools.platform.ios.app_cleanup "$@"

# Run managed iOS RF scenes in one batched session (`--tier gate|full`, `--only a,b`).
[positional-arguments]
formal-host-ios-managed-sequence *args:
    python -m tools.rf sequence --surface rn --platform ios "$@"

# Interactive bonding check on physical iPhone (verifies Apple `not_supported` refusal).
[macos]
[positional-arguments]
formal-host-ios-manual-bonding *args:
    python -m tools.rf manual-bonding --surface rn --platform ios "$@"

# Offline scan replay cannot authorize hardware or upgrade the RF verdict.
formal-host-scan-verify attempt:
    python -m tools.rf.evidence {{ quote(attempt) }}

# Stage the combined Apple BLeng UniFFI image for the formal React Native BLeng package.
[private]
stage-apple-bleng:
    just ffi::apple-bleng-package
    test -f .work/staged/apple-bleng/Sources/BlengFfi/bleng_ffi.swift
    test -f .work/staged/apple-bleng/Sources/BlengFfi/bleng_core.swift
    test -d .work/staged/apple-bleng/BlengFfiNative.xcframework
    rm -rf .work/staged/apple-bleng-react-native {{ bleng_integration }}/apple-pods
    python -m tools.react_native.stage_apple
    test -f .work/staged/apple-bleng-react-native/BlengFfi/Sources/BlengFfi/bleng_ffi.swift
    test -f .work/staged/apple-bleng-react-native/BlengFfi/BlengFfi.podspec

# The RN package now ships two manifests. This checks the SwiftPM one parses and keeps its
# expected shape without resolving a React Native app graph (that belongs to the SPM lane).
[private]
spm-manifest-check:
    pixi run -e apple-ci swift package dump-package --package-path {{ bleng_integration }} > /dev/null

# Validate the formal BLeng spec surface and prove the checked-in ubrn bindings are fresh.
[private]
bleng-check:
    npm --prefix {{ bleng_integration }} run check

# The runnable example's type layer is its contract: it compiles against the same package source a
# consumer resolves. Reuses the formal host's installed toolchain (no second install, nothing
# written into the example) and fails closed when that toolchain is absent.
quickstart-typecheck:
    python -m tools.react_native.quickstart_typecheck

# The example's Babel config is executed, not assumed: every source must compile with it and every
# component must actually be transformed by React Compiler. Same host toolchain, example read-only.
quickstart-compile:
    python -m tools.react_native.quickstart_compile

# Signature-level reference generated from the package's public entry point (`src/index.ts`). The
# site is derived from the specs, never hand-edited, and behaviour contracts stay in API.md /
# API.zh.md — see docs/research/react-native/typedoc-site.md.
api-site:
    npm run docs:api

# Same entry point validated without writing a site; any TypeDoc warning fails the check.
api-site-check:
    npm run docs:api:check
