# 2026-12-12 BLEngine 0.2.1: independent package consumption

Local macOS arm64 worktree based on `6946b35015166047942d86e84322964f62fcd1f8`, with uncommitted changes. The commit alone does not identify this candidate. No tag, upload, signing, device install, firmware or RF operation. ABI unfrozen.

## Candidate identity

| Item | SHA-256 |
|---|---|
| Final Apple input fingerprint (211 files) | `64cffba59fde46822c83394ea0d9319ad23ed1aab96715a9e5a08175c28a69aa` |
| `BlengFfiNative-0.2.1.xcframework.zip` | `d6bc30cfd80da2b7f98e291ed28641e2c4fce1c58109831e6a55d51a5353c0c7` |
| `dev.blengine:bleng:0.2.1` AAR | `4f11a4c0656eb54cdf550b1e41d81c60f856139d78b8aa3c1d87e7565bb71fa6` |
| `dist/release/0.2.1/release.json` | `4d24ba071b191fd98585f7ee112e59f108f8f1eb178d0232f71ba6b43ff9f79f` |
| `dist/release/0.2.1/SHA256SUMS` | `750ac4780292834c1dc9c2ac3f4118bc7a411f55137ec1648adc852832971240` |

## Observations

- Apple: manual links succeeded with an explicit nested header path but the initial unmodified SwiftPM build failed to find `RustBuffer`. A generated forwarding module map using the same component inventory fixed automatic discovery. `pixi run just ffi::apple-bleng-package`, `package::apple`, and `package::apple-smoke` passed. Xcode built the isolated package for generic iOS Simulator with signing disabled. Swift 6.4.2, simulator SDK 27.2.
- Fingerprint: the first rebuild appeared fresh, then went stale during `verify`. Of 214 inputs only a SwiftPM `.build/index-build/.../lock.mdb` changed. Excluding `.build` removed three cache files. The regression still detects changes to `Package.swift` and Rust sources. Rebuilt the Apple staging tree and confirmed the packed contents and export remained fresh.
- Android: `pixi run just ffi::android-candidate-build`, `ffi::android-bleng-audit`, `package::maven` passed. Both arm64-v8a and x86_64 ELFs passed single-image checks. An independent Android library resolved the local AAR and compiled Java calls with Gradle 9.6.1, AGP 9.3.1, JDK 21 and SDK 36. Empty-cache resolution of all transitive dependencies failed as expected for a repository containing only the product coordinate. `gradle --offline --no-daemon --no-watch-fs --console=plain -PandroidConsumer -Pandroid.builder.sdkDownload=false -Pandroid.useAndroidX=true checkReleaseFiles assembleRelease` passed with a read-only third-party cache. JNA, coroutines, Kotlin and AndroidX dependencies are external.
- Export: the initial RN and Flutter archives contained a local SwiftPM binary path without the binary. The corrected `package::release` derives both manifests from the actual ZIP. `swift package compute-checksum` agreed with both extracted manifests. `package::verify` passed for six packages and seven assets; `package::stale-strict` reported all six and the release fresh. `shasum -a 256 -c SHA256SUMS` passed for all listed files.
- npm: the old local host used RN 0.87.1. Cold offline and stale metadata attempts failed to resolve 0.89.0. `pixi run just package::release-smoke --allow-registry` succeeded with third-party registry access; the isolated offline `package::release-smoke` then passed on the final export with RN 0.89.0, TypeScript and 66 Jest tests. The test uses native mocks and does not exercise JSI or WebView runtime.
- Flutter: an independent consumer of the extracted pub archive used a temporary pub cache with cached third-party packages after sandbox denial of a global cache write. Flutter 3.50.2 / Dart 3.14.2: offline pub resolution, `dart analyze` and two public API tests passed without native initialization.
- `pixi run just verify` passed, including six reviewed snapshots and 150 packaging tests. `pixi run just test::tools` passed 1,040 cases and 2,882 subtests. Temporary standalone checkouts were under `.work/staged/`; the two automated smoke recipes clean up their own temporary directories.

## Limitations

No network download of the unpublished XCFramework, signed device build, Android runtime JNI load, mobile end-to-end integration, real RF, or long-duration soak was verified. The release workflow was updated but not executed on hosted runners. This is package evidence, not a phase exit. Obtain explicit authorization and fresh leases before any physical run, in Apple then Android order.
