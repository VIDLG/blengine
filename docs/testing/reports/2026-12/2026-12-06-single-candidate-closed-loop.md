# 2026-12-06 Single-Candidate Closed-Loop Report (`5140c04f`)

> **Candidate status:** This report records observed results from offline gates, dual-platform
> prebuilt packaging, and real-device RF runs executed on the single candidate commit `5140c04f`
> (`main`). It does **not** freeze ABI (`api-snapshots/` remains unfrozen), claim release exit, or
> upgrade `host_gate_status=pending`.

## 1. Candidate & Generator Provenance

- **BLEngine commit:** `5140c04f` (`feat: four-layer architecture consolidation, ABI refactor, and VIDLG ubrn fork`)
- **`ubrn` generator fork:** `VIDLG/uniffi-bindgen-react-native`
  - Branch: `vidlg/uniffi-0.32.2`
  - Tag / Commit: `0.32.2-vidlg.1` (`bb50ec65c028c7165c684fa7bb7b38b2af516348`)
  - Upstream base: `70d5794` (`Release 0.31.0-8`, matching npm `@ubjs/core@0.31.0-8`)
  - Orthogonal commits on top of `70d5794`:
    1. `2c2a724` — `feat: upgrade uniffi to 0.32.2` (plus `ffi_module_player` unit test fix)
    2. `ba7cf26` — `fix(jsi): thread-safe per-runtime callbacks and owned buffers`
    3. `bb50ec6` — `chore: set fork version to 0.32.2-vidlg.1`
  - Upstream issues filed on `jhugman/uniffi-bindgen-react-native`:
    - [#548](https://github.com/jhugman/uniffi-bindgen-react-native/issues/548) — classic JSI C++ callback thread-safety/reload UAF, `invokeBlocking` teardown deadlock, `CMutableBuffer` leaks, and `wrapper.cpp::set` (referencing `ba7cf26`)
    - [#549](https://github.com/jhugman/uniffi-bindgen-react-native/issues/549) — `uniffi-rs 0.33.0` upgrade tracking (referencing `2c2a724` as a `0.32.2` stepping stone alongside `#449`)
- **Pinned UniFFI version:** `0.32.2` (`Cargo.lock`, `bleng-core`, `bleng-ffi`, and `ubrn` fork).

## 2. Offline & Artifact Build Gates (All on `5140c04f`)

| Gate | Command | Observed Result |
| --- | --- | --- |
| Workspace lint & layering | `pixi run env -u RUSTC_WRAPPER just lint` | **PASS** (`just --fmt --check`, `cargo fmt --check` across 4 workspaces, `cargo clippy --workspace --all-targets -- -D warnings` 0 warnings, `ruff check`, `profiles-check`, `test_layering` 3/3) |
| Reviewed API snapshots | `pixi run env -u RUSTC_WRAPPER just binding::snapshot-check` | **PASS** (`verified 6 reviewed API snapshots`, 8/8 unit tests) |
| Freeze inventory | `pixi run env -u RUSTC_WRAPPER just binding::freeze-inventory-check` | **PASS** (`freeze_inventory=fresh`) |
| RN↔Tauri API parity | `pixi run env -u RUSTC_WRAPPER just binding::api-parity` | **PASS** (9/9) |
| Checked-in TS schemas | `pixi run env -u RUSTC_WRAPPER just binding::ts-check` | **PASS** (`bleng-core` + `bleng-wire` current) |
| RN generated bindings | `sh integrations/react-native-bleng/scripts/check-ubrn-generated.sh` | **PASS** (`ubrn_generated=fresh` against `0.32.2-vidlg.1` binary) |
| RN docs & quickstart | `tools.tests.react_native.test_api_docs` & `just react-native::quickstart-typecheck` | **PASS** (7/7 + `quickstart-typecheck: passed`) |
| RN host Jest suite | `pixi run just react-native::formal-host-test` | **PASS** (22/22 suites, 239/239 tests) |
| Android AAR & ELF audit | `pixi run just ffi::android-bleng-build` | **PASS** (`arm64-v8a` & `x86_64` `bleng_core+bleng_ffi single-image`; `dev.blengine:bleng:0.0.1` AAR) |
| RN Android Debug/Test APK | `pixi run just react-native::formal-host-android-build` | **PASS** (typecheck, autolinking, Debug & AndroidTest APKs) |
| RN Android R8 Minify Seam | `pixi run just react-native::formal-host-android-minify` | **PASS** (`minified_seam=passed class=dev.blengine.bleng.rust.BlengSeam methods=28/28`, 26 obfuscated classes; APK SHA-256 `5e6667e4ec2273af86dd7eea2a46d338576f3b79383d3ddeac19ead8944a43ef`) |
| Apple XCFramework + iOS Simulator Host | `pixi run just react-native::formal-host-ios-build` | **PASS** (`arm64` device + `arm64/x86_64` sim slices, symbol audit, `swift package dump-package`, `ubrn_generated=fresh`, Xcode simulator build) |
| Packaging & strict freshness | `just package::{gate,all,maven,apple,release,verify,stale-strict}` | **PASS** (128 packaging tests; `dist_packages=5 fresh=5 stale=0 unverifiable=0 release=fresh`, 7 assets in `dist/release/0.0.1`) |
| Markdown & Mermaid | `pixi run just docs-check-mermaid` | **PASS** |

## 3. Real-Device & Simulator Execution Gates (All on `5140c04f`)

- **Android DUT:** OnePlus PHB110 (`3ac5cc09`, rooted lab device)
- **iOS DUT:** iPhone 14 Plus (`00008110-000C61160C39401E`, local development signing Team `FWVYQ287W5`)
- **iOS Simulator:** iPhone 17 Pro (`633606C2-89B2-4707-9CF7-2FEF326D7100`)
- **RF Peer:** nRF52840 Multifunction Fault v2 (`dk_b`, `jlink:1050251479`, `/dev/cu.usbmodem0010502514791`, `BleHubMultiRfV2DKB`)

| Gate | Candidate Artifact / Digest | Observed Result | Evidence |
| --- | --- | --- | --- |
| Android `engine-reload` | Debug + AndroidTest APKs (`5140c04f`) | **PASS** (`engine_reload_gate=passed run_id=24b648ac-62cf-4f19-b940-51c6e22b0bd8`) | `tests/consumers/react-native-bleng/android/build/engine-reload-test.log` |
| Android `companion-presence` | Debug + AndroidTest APKs (`5140c04f`) | **PASS** (`android_instrumentation=passed`) | `tests/consumers/react-native-bleng/android/build/companion-presence-test.log` |
| **RN Android RF Gate (17 scenes)** | **R8-minified Release APK** (`5e6667e4ec2273af86dd7eea2a46d338576f3b79383d3ddeac19ead8944a43ef`) | **17/17 PASS** (~152 s, `session=released`) | `.work/android-native-sequence/2026-12-06-gate-b/session/34f6d45f-d8f8-43a2-aed6-63f228ec87a4` |
| iOS Simulator Native Contract | `BleHubBlengHostNativeTests` (`5140c04f`) | **PASS** (Hermes + `ubrn` JSI + retention + `nativeApple`) | `tests/consumers/react-native-bleng/ios/build/native-test-run.log` |
| **RN iOS RF Gate (17 scenes)** | Signed `Debug-iphoneos/BleHubBlengHost.app` (tree SHA-256 `74780b4c3b1dc9baaa91975b968d9413f1d999c5ea0bad251c37579447348d3c`) | **17/17 PASS** (~165 s, `session=released`) | `.work/ios-native-sequence/2026-12-06-gate-b/session/deedc0f3-8462-4a81-9217-acb8be41428a` |

All 17 `gate` scenes passed on both platforms:
`scan`, `notification`, `indication`, `background`, `io`, `link-facts`, `disconnect`, `descriptor-io`,
`inventory-adopt`, `connect-failure`, `cancel-connect`, `auto-connect`, `cancellation`,
`write-reject`, `ccc-enable-reject`, `ccc-disable-reject`, `recovery`.

## 4. Operational Observation (`dk_a` Residual State)

An initial Android attempt against `dk_a` (`jlink:1050252028`) passed scenes 1–7 (`scan` through
`disconnect`) and failed at `descriptor-io` step 24 because the peer returned initial CCCD `0100`
before subscription. This matches the known Zephyr BTP firmware RAM/bond-state persistence note in
[`2026-12-06-2x2-full-rf-and-manual-bonding.md`](2026-12-06-2x2-full-rf-and-manual-bonding.md) §3.4
following an earlier `manual-bonding` run on `dk_a`. Running the exact same R8-minified Android APK
against clean `dk_b` (`jlink:1050251479`) passed all 17/17 scenes (`descriptor-io` passed in 5 s).
Reset `dk_a` before reusing it for unbonded sequences after a `manual-bonding` session.

## 5. Explicitly Not Run in This Pass

- `recovery-ten` (10-cycle soak) and `manual-bonding` were not re-run on `5140c04f` (previously
  passed across all 4 quadrants on 2026-12-06 before the `tools/ubrn` fork switch, which produced
  byte-identical generated output verified by `ubrn_generated=fresh`).
- Tauri Android/iOS RF sequences and macOS desktop RF were not re-run in this pass.
- ABI freeze, package publication, and `uniffi 0.33.0` / `jsi2` migration remain explicitly out of
  scope.
