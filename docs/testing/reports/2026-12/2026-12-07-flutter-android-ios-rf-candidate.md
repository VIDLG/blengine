# 2026-12-07 Flutter (`flutter_bleng`) Android, iOS & macOS Candidate Verification Report

> **Candidate status:** This report records observed results from real-device RF runs, live macOS FFI smoke, and offline gates on the 2026-12-06/07 candidate tree (`Flutter 3.50.2` / `Dart 3.14.2`, `VIDLG/uniffi-dart@0.32.2-vidlg.1`). It does **not** freeze ABI (`api-snapshots/` remains unfrozen with 0 drift), claim release exit, or upgrade `host_gate_status=pending`.

## 1. Test Matrix & Candidate Digests

- **Android DUT:** OnePlus PHB110 (`3ac5cc09`, rooted test device) paired with `dk_a` (`jlink:1050252028`, `/dev/cu.usbmodem0010502520281`, profile `multifunction-rf-v2-a.json`, `BleHubMultiRfV2DKA`).
- **iOS DUT:** iPhone 14 Plus (`00008110-000C61160C39401E`, local Apple Development team injected from git-ignored `blehub.local.toml`) paired with `dk_b` (`jlink:1050251479`, `/dev/cu.usbmodem0010502514791`, profile `multifunction-rf-v2-b.json`, `BleHubMultiRfV2DKB`).
- **macOS Host:** Apple Silicon macOS host running real CoreBluetooth via Apple-linked `.work/cargo-target/apple/debug/libbleng_ffi.dylib` (`--features native-apple-owner`).
- **Unified FFI Image:** Single `crates/bleng-ffi` image exporting strictly `bleng_core` + `bleng_ffi` (6/6 reviewed API snapshots unchanged; `uniffi_dart_generated=fresh` verified 5/5 deterministic).

| Surface / Platform | Candidate Artifact | SHA-256 / Tree SHA-256 | `gate` (17 scenes) | `recovery-ten` (10 cycles) | `manual-bonding` / Extra |
|---|---|---|---|---|---|
| **Flutter Android** | `app-release.apk` (R8-minified, `arm64-v8a` + `x86_64`, `minified_seam` **28/28**) | `4a8a2109…` | **17/17 PASS** (149s) | **PASS** (46s) | — |
| **Flutter iOS** | `Runner.app` (signed `Release-iphoneos`) | `481c02fa…` | **17/17 PASS** (153s) | **PASS** (37s) | **PASS** (3s, `bond=unsupported`, `4be9428a…`) |
| **Flutter macOS** | `libbleng_ffi.dylib` + `flutter_bleng_host.app` / `flutter_bleng_quickstart.app` | — | — | — | `just flutter::macos-smoke` **PASS** (live CoreBluetooth `Central.nativeApple()` + `bleng_central_retain`/`retire`) |

All 34 `gate` bundles (`.work/flutter-android-managed/2026-12-06-gate-6` and `.work/flutter-ios-managed/2026-12-07-gate-1`) and both `recovery-ten` bundles (`.work/flutter-android-managed/2026-12-06-recovery-ten-2` and `.work/flutter-ios-managed/2026-12-07-recovery-ten-1`) completed with `status=passed`, `cleanup_errors=[]`, and cleanly released sessions (`session=released scenes=17`).

## 2. Real-Hardware Findings Fixed During Bring-Up

1. **Android 32-bit `libjnidispatch.so` Exclusion & APK Gate (`tools/rf/evidence.py`):**
   - Added `require_flutter_android_apk` checking `AndroidManifest.xml`, `classes*.dex`, `libbleng_ffi.so`, and `libflutter.so` per packaged ABI while rejecting stray/legacy `blehub`/`bleng` `.so` files. Excluded unused 32-bit `**/armeabi-v7a/**` and `**/x86/**` JNA libraries in both Flutter Android apps.
2. **Android Scene IPC Root (`MainActivity.kt`):**
   - Aligned `dev.blengine.flutter_host/scene_dir` on Android to `applicationContext.applicationInfo.dataDir` (matching `tools/platform/android/app_ipc.py` and RN's `SceneBridgeModule.kt`).
3. **iOS Opaque `candidate.app/` Asset Hashing (`tools/io/evidence_io.py`, `tools/rf/evidence.py`):**
   - Flutter iOS apps embed `Frameworks/App.framework/flutter_assets/FontManifest.json` as a top-level JSON array. Added `opaque_directories=frozenset({"candidate.app"})` to `evidence_io.snapshot()` and excluded `candidate.app/` from `_documents()`, keeping full SHA-256 / size / mode / drift verification without mistaking app assets for BLeng JSON receipts.
4. **Deterministic `uniffi-dart` Codegen (`integrations/flutter-bleng/scripts/regenerate-dart.sh`):**
   - Invoking `uniffi_bindgen_dart` without `--crate` iterated components in `HashMap` order and alternated `uniffi_runtime.dart` between `ffi_bleng_ffi_rustbuffer_*` and `ffi_bleng_core_rustbuffer_*`. Invoking `--crate bleng_core` followed by `--crate bleng_ffi` made regeneration 100% deterministic (verified 5/5 consecutive `just flutter::generated-check` passes).
5. **Workbench Controller Alignment (`tests/consumers/flutter-bleng/lib/workbench/workbench_controller.dart`):**
   - Added `_scanPullPending` / `_notifyPending` re-entrancy guards, `_settleLinkEnd()` ending active notifications on link teardown, `_descriptorWriteBytes()` (UTF-8 for non-CCCD `0x2901`, last-read hex for CCCD `0x2902`), and `_resetRunFields()` on `startScan()` for multi-cycle `recovery` runs. Covered by unit regression tests in `workbench_controller_test.dart`.

## 3. Offline & Regression Gates

- `integrations/flutter-bleng`: `flutter pub get`, `dart analyze --fatal-infos .` (with `flutter_lints: ^6.0.0`), `flutter test` (17/17 + 1 live macOS smoke): **PASS**
- `examples/flutter-bleng-quickstart`: `dart analyze --fatal-infos .`, `flutter test` (1/1), Android Release APK `minified_seam` (28/28), macOS Debug build: **PASS**
- `tests/consumers/flutter-bleng`: `dart analyze --fatal-infos .`, `flutter test` (2/2), Android Release APK `minified_seam` (28/28), `just flutter::consumer-ios-device-build`, macOS Debug build: **PASS**
- `cargo test --locked -p bleng-ffi`: **74/74 PASS**
- `just fmt`, `just lint`, `just docs-check-mermaid`, `just binding::snapshot-check` (6/6), `just binding::freeze-inventory-check`, `just flutter::generated-check` (5/5): **PASS**
- `TMPDIR=/private/tmp pixi run just test::tools`: **1079 passed, 21 skipped, 3027 subtests passed, 0 failed**

## 4. Explicitly Not Covered Here

- Android `manual-bonding` (requires human confirmation on the Android pairing popup) was not run in this session.
- Swift Package Manager (`Package.swift`) manifests for `flutter_bleng` (iOS/macOS) remain deferred until the published binary XCFramework channel lands; CocoaPods is active today.
- ABI freeze, pub.dev/Maven/npm publishing, and Windows/Linux desktop backends remain out of scope.
