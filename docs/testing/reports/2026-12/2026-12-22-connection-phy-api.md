# Connection PHY Query & Negotiation API (L0–L3 + ABI Snapshot Review)

- **Date:** 2026-12-22
- **Scope:** Deliberate pre-freeze public-API addition of connection PHY query (`begin_query_phy` /
  `beginQueryPhy`) and preferred PHY negotiation (`begin_request_phy` / `beginRequestPhy`) across
  BLEngine L0–L3, platform backends, generated bindings, reviewed API snapshots, and freeze inventory.
- **ABI status:** Unfrozen (reviewed additive snapshot update; zero removals or breaking renames).

## 1. Contract & Architecture Summary

### L0 (`crates/bleng-core`, `BLENG_CONTRACT_VERSION`: `8 → 9`)

- Added pure value DTOs behind `#[cfg_attr(feature = "ffi", derive(uniffi::...))]`, `wire` serde
  (`camelCase`), and `ts` (`ts-rs`):
  - `BlePhy` (`Le1m`, `Le2m`, `LeCoded`)
  - `CodedPhyOption` (`NoPreferred`, `S2`, `S8`)
  - `PhyMask { le1m: bool, le2m: bool, le_coded: bool }` (with `le_1m()`, `le_2m()`, `le_coded()`,
    `all()`, `is_empty()`)
  - `PhyPreference { tx: PhyMask, rx: PhyMask, coded_option: CodedPhyOption }` (with `le_2m()`,
    `le_coded(CodedPhyOption)`)
  - `PhyInfo { tx_phy: BlePhy, rx_phy: BlePhy }`
- Added single dual-mode `PhyCommand { command_id, connection_id, request: Option<PhyPreference> }`
  symmetric with `MtuCommand`, rejecting empty `tx` or `rx` masks at `BackendGate` with
  `CommandDispatchError::InvalidRequest`.
- Added `BleCommand::Phy(PhyCommand)`, `BleEvent::PhyRead { command_id, connection_id, info }`, and
  `OperationKind::Phy`.
- Regenerated checked-in `crates/bleng-core/ts/index.ts`.

### L1 Platform Backends (`backends/*`)

- **Android (`backends/android`, minSdk 31):**
  - `BlengSeam.java` adds `readPhy(long)` / `setPreferredPhy(long, int, int, int)` (total `30/30`
    public static JNI methods guarded by R8 `minified_seam`) and forwards `onPhyRead` / `onPhyUpdate`
    via `nativePhyRead` / `nativePhyUpdate`.
  - `io.rs` serializes both operations on the per-connection `Io` queue under separate
    `IoKey::PhyRead` and `IoKey::PhyUpdate` tokens with existing I/O watchdog protection, ignoring
    unsolicited peer-initiated `onPhyUpdate` callbacks when no `SetPreferredPhy` is in flight.
  - `mapper.rs` converts `PhyMask` / `CodedPhyOption` bitmasks (`PHY_LE_1M_MASK=1`,
    `PHY_LE_2M_MASK=2`, `PHY_LE_CODED_MASK=4`; `PHY_OPTION_NO_PREFERRED=0`, `S2=1`, `S8=2`) and
    decodes `BluetoothDevice.PHY_LE_*` (`1`/`2`/`3`).
- **Apple (`backends/apple`):**
  - CoreBluetooth exposes neither connection PHY readback nor client-initiated PHY negotiation.
    `AppleBackend::phy` returns a typed `CommandDispatchError::NotSupported` honestly without
    fabricating defaults or timing out.
- **In-Memory (`backends/in-memory`):**
  - Tracks per-link `phy: PhyInfo` (initialized to `Le1m`/`Le1m`), negotiates highest requested PHY
    per direction (`Le2m` → `LeCoded` → `Le1m`), and returns the active `PhyInfo` on `query` /
    `request`.

### L2 Engine (`crates/bleng`) & Testkit (`testkits/bleng-testkit`)

- Added `PhyOperation = Operation<PhyInfo>`, `Bleng::begin_query_phy`, `Bleng::begin_request_phy`,
  `WaiterSuccess::PhyRead`, and `IoKind::Phy` / `IoSpec::Phy`.
- Unlike `IoKind::MtuSnapshot`, both PHY query and request enter the serialized native GATT I/O
  queue on Android, so `IoKind::Phy` blocks concurrent GATT discovery and survives
  `GattInvalidated`.
- Updated `bleng-testkit` (`CommandKind::Phy`, `CommandEventKind::PhyRead`, conformance matching).

### L3 Foreign Surface, Wire, CLI, Tauri, RN, Flutter & Dashboard

- **`crates/bleng-ffi`:** Added `CentralPhy` (`wait(timeout_ms) -> Result<PhyInfo>`, `cancel()`),
  `CentralConnection::begin_query_phy`, `CentralConnection::begin_request_phy(preference)` (with
  synchronous `invalid_phy` input validation).
- **`crates/bleng-wire` (`PROTOCOL_VERSION`: `11 → 12`) & `crates/bleng-server` &
  `examples/desktop/cli`:** Added `ClientRequest::{QueryPhy, RequestPhy}`, `ServerFrame::Phy`,
  `SessionContext::phy`, `bleng-desktop phy [--request 1m|2m|coded-s2|coded-s8]`, and regenerated
  `crates/bleng-wire/ts/index.ts`.
- **Tauri (`integrations/tauri-plugin-bleng`):** Added `begin_query_phy` / `begin_request_phy` to
  `commands.txt` (47 commands total), `permissions/default.toml`, Rust command handlers,
  `Project for PhyInfo`, and `@blengine/tauri-bleng` guest-js facade + `validatePhyPreference`
  (shared via `tools/abi/shared-js.ts`).
- **React Native (`integrations/react-native-bleng`):** Added `BlengBlePhy`, `BlengCodedPhyOption`,
  `BlengPhyMask`, `BlengPhyPreference`, `BlengPhyInfo`, `BlengConnection.beginQueryPhy`,
  `BlengConnection.beginRequestPhy`, regenerated `ubrn` TypeScript & C++ bindings.
- **Flutter (`integrations/flutter-bleng`):** Exported `BlePhy`, `CodedPhyOption`, `PhyMask`,
  `PhyPreference`, `PhyInfo`; added `validatePhyPreference`, `BlengConnection.beginQueryPhy`,
  `BlengConnection.beginRequestPhy`; regenerated `uniffi-dart` bindings and both Apple
  `CBlengFfiAnchor/bleng_ffi_anchor.c` symbol anchors (`348` symbols).
- **Dashboard (`frontends/dashboard`):** Updated `PROTOCOL_VERSION = 12`, added `describePhy`,
  reducer & Tauri transport handling, `Query PHY` / `Request PHY 2M` controls, and wired
  `phy-query` / `phy-request` into `sceneHarness` (`client.ts`, `controller.ts`,
  `SceneHarness.tsx`); rebuilt and stamped `frontends/dashboard/dist`.
- **Shared Mobile `link-facts` Scene Contract & Harnesses:**
  - Extended `frontends/scene-contract/` (`ids.ts`, `actionLedger.ts`, `runStatus.ts`) and
    `tools/rf/{run_status,plans,driver,evidence}.py` from 38 to 42 `run-status` fields (`phy`,
    `phyRequest`, `phyValue`, `phyQueryTotal`) and 4 optional PHY ledger actions (`phy-query`,
    `phy-query-wait`, `phy-request`, `phy-request-wait`), verifying `query -> request LE 2M ->
    re-query` on Android and honest typed `NotSupported` refusal on Apple.
  - Wired `phy-query` / `phy-request` into the React Native consumer workbench
    (`tests/consumers/react-native-bleng`) and Flutter consumer workbench
    (`tests/consumers/flutter-bleng`).
- **Active Docs & Workspace Hygiene:**
  - Removed stale BTP wording from 12 active documentation/config/site files (preserving historical
    v1 conformance/firmware evidence artifacts untouched), updated `BlengSeam` JNI audit counts
    from `28/28` to `30/30` and `run-status` field counts from `38` to `42` across living docs, and
    ran `just work-clean-orphans` (reclaiming 21.5 GiB, leaving `work_orphan_dirs=0`).

## 2. Reviewed API Snapshot Diff (`api-snapshots/`)

Additive only (`6 files changed, 114 insertions(+), 0 deletions(-)`):

- `api-snapshots/bleng-core-{rust,kotlin,swift}.txt` (+29 lines each): `BlePhy`, `CodedPhyOption`,
  `PhyInfo`, `PhyMask`, `PhyPreference`.
- `api-snapshots/bleng-{rust,kotlin,swift}.txt` (+9 lines each):
  `CentralConnection::{begin_query_phy, begin_request_phy}` and `CentralPhy::{wait, cancel}`.
- Updated `tools/abi/snapshots.py`, `tools/abi/parity.py`, and regenerated
  `docs/research/abi-freeze/abi-freeze-inventory.md`.

## 3. Verification Matrix

| Check | Command | Observed Result | Status |
|---|---|---|---|
| L0–L3 Rust workspace & Tauri plugin | `just verify` | `test-all` 973 passed, `tauri-plugin-test` 80 passed, `dashboard` 149 passed, `desktop-tools` 224 passed (1016 subtests), `packaging` 184 passed, clippy `-D warnings` clean | Verified (PASS) |
| Tauri full gate (workbench + quickstart) | `just tauri::gate` | Quickstart UI & Dashboard asset freshness verified, `plugin-check`/`plugin-test`/`plugin-lint`, workbench & quickstart builds + embedded window verification, `desktop-tools` 224 passed | Verified (PASS) |
| Full Python tooling & RF semantics suite | `just test::tools` | 1068 passed, 3240 subtests passed, 0 failed (including Android `link-facts` PHY success & Apple `NotSupported` refusal semantics) | Verified (PASS) |
| Reviewed API snapshots & freeze inventory | `just binding::snapshot-check && just binding::freeze-inventory-check` | 6/6 snapshots verified, 9 snapshot-checker tests passed, freeze inventory fresh | Verified (PASS) |
| Cross-surface parity & shared JS | `just binding::api-parity && just binding::shared-js-check` | 12/12 parity tests passed; RN & Tauri `shared-js` + `core-types.ts` fresh | Verified (PASS) |
| React Native bindings, facade, quickstart & workbench | `npm --prefix integrations/react-native-bleng run check && just test::facade-contract && just react-native::quickstart-typecheck && just react-native::api-site-check` + consumer Jest/tsc | `tsc --noEmit` + `ubrn_generated=fresh`, `facade-rn` 127/127, `facade-tauri` 78/78, `facade-flutter` 72/72, RN workbench 22 suites / 331/331 Jest tests passed, TypeDoc 0 warnings | Verified (PASS) |
| Flutter gate | `just flutter::gate` | `uniffi_dart_generated=fresh`, `flutter_apple_ffi_anchors=fresh symbols=348`, `dart analyze --fatal-infos` clean across plugin/quickstart/host, 75 + 1 + 21 tests passed | Verified (PASS) |
| Android SDK `javac` + host JVM JNI probe | `python backends/android/tests/jni/run.py .../android-36/android.jar` | `BlengSeam.java` compiled against Android 36 SDK; `java -Xcheck:jni DisconnectProbe` passed; `test_plugin_jni` & `test_plugin_minify` passed (`30/30` JNI methods) | Verified (PASS) |
| Local `0.4.0` packaging & freshness | `just ffi::android-bleng-build && just ffi::apple-bleng-package && just package::maven && just package::apple && just package::all && just package::release && just package::verify && just package::stale` | `dev.blengine:bleng:0.4.0` dependency-free AAR (`arm64-v8a` + `x86_64` single-image), 5-target `BlengFfiNative.xcframework`, `dist_packages=5 verified=5 fresh=5 stale=0 release=fresh` | Verified (PASS) |
| React Native Android Release R8 minify audit | `just react-native::formal-host-android-minify` | `minified_seam=passed class=dev.blengine.bleng.rust.BlengSeam methods=30/30`, `obfuscated_classes=26`, APK SHA-256 `d6886c2ef8b3bc2b8c549bf370360493213500799fa65186d99edf416132298c` | Verified (PASS) |
| Flutter Android Release R8 minify audit | `just flutter::consumer-android-minify` | `minified_seam=passed class=dev.blengine.bleng.rust.BlengSeam methods=30/30`, `obfuscated_classes=26`, APK SHA-256 `ef296e0e2a575bfc50fa52cce110ae8d16511778e53a140963bc4f0c9107185d` | Verified (PASS) |
| Layer 1 offline RF contract harness | `just test::rf-rust` | 18/18 passed (including `query_phy`, `request_phy(LE 2M)`, `request_phy(LE Coded S8)`) | Verified (PASS) |
| Layer 1 live Apple hardware RF (full suite) | `CARGO_TARGET_DIR=.work/cargo-target/rf-rust-apple cargo test --offline -p bleng-rf-rust --features apple-backend -- --ignored --test-threads=1` | **21/21 passed (76.55s, 0 failed)** against nRF52840 DK-A (`72dcba8e…`) & DK-B (`713d5c9c…`), including LE 2M PHY + large MTU + WriteWithoutResponse flow where CoreBluetooth returns honest typed `NotSupported` without disrupting the live LE 2M link | Verified (PASS) |
| Layer 2 live Android physical phone RF (RN R8 APK `link-facts`) | `python -m tools.rf sequence --surface rn --platform android --fixture-backend native --only link-facts …` + `python -m tools.rf.evidence` | `managed_native=passed surface=rn platform=android scenes=1`, `evidence=passed kind=session`; Android phone (`PHB110`) + DK-A observed `mtuWrites` `20/20 → 248/248`, `phy=done` (`le2m/le2m`, `phyQueryTotal=1`), `phyRequest=done` (`le2m/le2m`), `phyAfter=done` (`le2m/le2m`, `phyQueryTotal=2`), followed by priority, GATT cache refresh, rediscovery, and large-MTU I/O. `session.json` SHA-256 `091b792c4f7bd0c8f606cdaccc8e851d4152cf95a524122c9fee129c6784ce9f`; `bundle.json` SHA-256 `b4159067b68276d943bffaa91263c1dc2f2b5dcad9ebb894cbef8d6c1cda1a67` | Verified (PASS) |
| Layer 2 live Android physical phone RF (Flutter R8 APK `link-facts`) | `python -m tools.rf sequence --surface flutter --platform android --fixture-backend native --only link-facts …` + `python -m tools.rf.evidence` | `managed_native=passed surface=flutter platform=android scenes=1`, `evidence=passed kind=session`; Android phone (`PHB110`) + DK-A observed `mtuWrites` `20/20 → 248/248`, `phy=done` (`le2m/le2m`, `phyQueryTotal=1`), `phyRequest=done` (`le2m/le2m`), `phyAfter=done` (`le2m/le2m`, `phyQueryTotal=2`), followed by priority, GATT cache refresh, rediscovery, and large-MTU I/O. `session.json` SHA-256 `8ae637ea3c73eef7b390ed93632a0ecaa89ae0bc5f4621c4a6445578ced02ccb`; `bundle.json` SHA-256 `9530a8c76436bdafc9fa0b04c4f852053394168b9688db8b7ff4cc86e582359d` | Verified (PASS) |
| Layer 2 live iOS physical phone RF (RN Release `BlengHost.app` `link-facts`) | `just react-native::formal-host-ios-device-build …` + `python -m tools.rf sequence --surface rn --platform ios --fixture-backend native --only link-facts …` + `python -m tools.rf.evidence` | `managed_native=passed surface=rn platform=ios scenes=1`, `evidence=passed kind=session`; iPhone 14 Plus + DK-A observed `mtuWrites=512/248`, `phy=unsupported` (`phyQueryTotal=1`), `phyRequest=unsupported`, `phyAfter=unsupported` (`phyQueryTotal=2`, `operation/bleng.dispatch_rejected.not_supported`), followed by priority, GATT cache refresh, rediscovery, large-MTU I/O, and clean close. `BlengHost.app` tree SHA-256 `35e1fd1335e7ca219a6e0a7521f2efa2cedf1cabfa94f5b73f92e6d8352c73af`; `session.json` SHA-256 `8d77f607e5c7bc3ae8ffff7624f513258b5759f7b1d6eb5e724bcf824a391616`; `bundle.json` SHA-256 `b7ec9f5bc2aca10144d98d42bd88f0eab49613222a4c24a197df61ded8de985d` | Verified (PASS) |
| Layer 2 live iOS physical phone RF (Flutter Release `Runner.app` `link-facts`) | `just flutter::consumer-ios-device-build` + `python -m tools.rf sequence --surface flutter --platform ios --fixture-backend native --only link-facts …` + `python -m tools.rf.evidence` | `managed_native=passed surface=flutter platform=ios scenes=1`, `evidence=passed kind=session`; iPhone 14 Plus + DK-A observed `mtuWrites=512/248`, `phy=unsupported` (`phyQueryTotal=1`), `phyRequest=unsupported`, `phyAfter=unsupported` (`phyQueryTotal=2`, `operation/bleng.dispatch_rejected.not_supported`), followed by priority, GATT cache refresh, rediscovery, large-MTU I/O, and clean close. `Runner.app` tree SHA-256 `9ee038e65d007c002783068f00a77c66608661b59309e630404319a2aa4057dc`; `session.json` SHA-256 `a20b40de3067035f10087a639c7db5e3514c846d17c5d252cb3d6a8018f8d04b`; `bundle.json` SHA-256 `8f1e46876c7835a382de605c5310268921129f972f81a4e1b09ffab4829897b6` | Verified (PASS) |
| Layer 2 live macOS Tauri WebView RF smoke | `just tauri::apple-native-basic-scenes …` | `native basic scenes passed: radio-connect,radio-gatt,radio-io,radio-write-commit` against real Mac CoreBluetooth + DK-A (`nrfix gatt`) | Verified (PASS) |
| Docs, links, version & workspace hygiene (both repos) | `just fmt && just lint && just docs-check-mermaid && just package::version-check && just work-audit` + `nrfix just verify` + cross-repo active link audit | Format & lint clean; `0` broken active Markdown links in both `blengine` and `nrfix`; 98 Mermaid diagrams across 687 Markdown files clean; `version_sync=ok version=0.4.0`; `blengine` `work_orphan_dirs=0`; `nrfix/.work/` pruned `71 GB → 1.7 GB` | Verified (PASS) |
| Tauri mobile (iOS/Android) standalone APK/IPA live PHY RF | — | Not separately built/run on mobile hardware in this turn (Tauri macOS WebView smoke passed on real RF, and Tauri mobile reuses the identical `bleng-backend-android` / `bleng-backend-apple` implementations verified on physical Android + iPhone RN & Flutter hosts) | Unverified on Tauri mobile host |
