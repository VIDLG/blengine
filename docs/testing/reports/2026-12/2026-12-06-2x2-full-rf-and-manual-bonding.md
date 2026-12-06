# 2026-12-06 2×2 Full-Tier Real-Device RF & Manual Bonding Candidate Report

> **Candidate status:** This report records observed results from real-device runs and offline gates on the 2026-12-06 candidate tree. It does **not** freeze ABI (`api-snapshots/` remains unfrozen), claim release exit, or upgrade `host_gate_status=pending`.

## 1. Test Matrix & Candidate Digests

- **Android DUT:** OnePlus PHB110 (`3ac5cc09`, rooted test device) paired with `dk_a` (`jlink:1050252028`, `/dev/cu.usbmodem0010502520281`, profile `multifunction-rf-v2-a.json`, `BleHubMultiRfV2DKA`).
- **iOS DUT:** iPhone 14 Plus (`00008110-000C61160C39401E`) paired with `dk_b` (`jlink:1050251479`, `/dev/cu.usbmodem0010502514791`, profile `multifunction-rf-v2-b.json`, `BleHubMultiRfV2DKB`).
- **Firmware:** Standalone nRF52840 Multifunction Fault v2 + BTP (`nrf-multifunction-rf-v2-{a,b}`, schema v1). Dynamic BTP GATT table includes `0x2901` CUD on `updates` (`fff2`) and symmetric `manufacturer_data` (`company_id=89`, `b1eb` / `b2eb`) without reflashing.

| Quadrant | Candidate Artifact | SHA-256 / Tree SHA-256 | `gate` (17 scenes) | `recovery-ten` (10 cycles) | `manual-bonding` |
|---|---|---|---|---|---|
| **RN Android** | `app-release.apk` | `343e4800…` (`gate`) / `d01ca8a1…` (post-`RemoveBond` fix) | **17/17 PASS** (~153s) | **PASS** (49s) | **PASS** (`6a778cd4…`) |
| **RN iOS (`Release-iphoneos`)** | `BleHubBlengHost.app` | `0786a611…` | **17/17 PASS** (~154s) | **PASS** (38s) | **PASS** (`91e2778c…`) |
| **Tauri Android** | `app-universal-debug.apk` | `a2e8ec5b…` (`gate`) / `6f6bfe57…` (post-`RemoveBond` fix) | **17/17 PASS** (~157s) | **PASS** (51s) | **PASS** (`30fe046e…`) |
| **Tauri iOS** | `BLEngine Workbench.app` | `800471c8…` | **17/17 PASS** (~161s) | **PASS** (42s) | **PASS** (`3d50e47c…`) |

All 68 `gate` bundles under `.work/rf-v5-gate/` and all 4 `recovery-ten` bundles under `.work/rf-v5-full/` completed with `status=passed` and `cleanup_errors=[]`.

## 2. Newly Verified Real-Hardware Capabilities

1. **RN iOS `Release-iphoneos` SIGBUS Fix:**
   - Root cause: `tools/react_native/ios_consumer.py` pinned local `-debug.tar.gz` prebuilt tarballs during `pod install`, leaving Debug `React.framework` linked into `Release-iphoneos` builds and crashing with `SIGBUS` in `RNCSafeAreaViewProps`.
   - Fix: `ensure_prebuilt_rn_configuration("Debug" | "Release")` invokes React Native's official `replace-rncore-version.js` and `replace_dependencies_version.js` before `xcodebuild`.
   - Observed: Signed `Release-iphoneos/BleHubBlengHost.app` completed 18/18 full-tier scenes + `manual-bonding` with zero crashes and zero stalls.
2. **Post-MTU >20B (64-Byte) GATT Round-Trip (`link-facts`):**
   - All 4 quadrants verified `fff10000-0000-4000-8000-000000000000: wrote 64 bytes (withResponse)` followed by `64 bytes [42 4c 45 4e 47 2d 4d 54 55 2d 36 34 42 2d 30 31 …]`.
3. **Writable Non-CCCD Descriptor `0x2901` CUD + CCCD Refusal (`descriptor-io`):**
   - All 4 quadrants verified CCCD `0x2902` refusal (`operation/bleng.dispatch_rejected.not_supported`) AND positive CUD `0x2901` read `426c65487562` (`"BleHub"`) -> write `"BlengOK"` (`done`) -> readback `426c656e674f4b` (including Apple CoreBluetooth `NSString` decoding on iOS).
4. **Symmetric `manufacturer_data` Advertising (`scan`):**
   - Both `dk_a` (`company=89: [b1 eb]`) and `dk_b` (`company=89: [b2 eb]`) verified across Android and iOS.
5. **Independent `manual-bonding` Check (`CreateBond` / `RemoveBond`):**
   - Excluded from unattended `smoke`/`gate`/`full` tiers; invoked via `python -m tools.rf manual-bonding`.
   - Android (RN + Tauri): verified OS pairing dialog confirmation -> `CreateBond` (`bond=bonded`) -> `devices-bonded` (`devicesPeer=yes`) -> `RemoveBond` (`bond=removed`) -> `devices-bonded` (`devicesPeer=no`) -> `close-session`.
   - iOS (RN + Tauri): verified truthful `bond=unsupported` with `not_supported` failure code.

## 3. Defects Uncovered & Fixed During Live Hardware Verification

1. **Android `RemoveBond` ACL Disconnect Race (Production Bug):**
   - Observed: On physical Android, `BluetoothDevice.removeBond()` tears down the ACL link (`HCI_ERR_CONN_CAUSE_LOCAL_HOST`, status `22`) *before* broadcasting `ACTION_BOND_STATE_CHANGED (BOND_NONE)`. Previously, `backends/android/src/link.rs` and `crates/bleng/src/runtime/` failed `RemoveBond` on disconnect (`operation/bleng.disconnected`) and retired the connection reservation early, causing `RemoveBond` on a connected peer to fail even though the OS successfully removed the bond.
   - Fix: Marked `IoKind::RemoveBond` as surviving connection loss (same policy as `Disconnect`) in `crates/bleng/src/runtime/{actor.rs,reservations/{io.rs,connection.rs,connections.rs,mod.rs}}`, preserved `BondRequestKind::Remove` across link teardown in `backends/android/src/{link.rs,bond.rs,model.rs}` (bounded by its own watchdog and disposal), added unit regression tests in both crates, rebuilt both Android APKs, and verified live on OnePlus for both RN Android and Tauri Android.
2. **iOS `candidate.py` `_refuse_running` Receipt Collision:**
   - `_refuse_running` reused hardcoded `01-before-install-release.json` when called a second time for `03-before-launch.json`; changed to derive release/terminate filenames from `receipt.stem`.
3. **BTP `GAP_SET_IO_CAP` Opcode & `manual_bonding.py` Android Launch Component:**
   - Corrected `GAP_SET_IO_CAP` in `tests/peripherals/nrf52840/gap_commands.py` from `0x13` to `0x10` (`BTP_GAP_SET_IO_CAP`), and normalized `<package>/<activity>` for `am start -n` in `tools/rf/manual_bonding.py`.
4. **Upstream Zephyr BTP Firmware Note (`btp_gatt.c:reset_server`):**
   - Upstream Zephyr's `GATT_RESET_SERVER` (`tests/bluetooth/tester/src/btp_gatt.c`) clears `server_db` and `ccc_added` but omits `memset(ccc_values, 0, sizeof(ccc_values))`. Changing GATT topology via `GATT_RESET_SERVER` without a board reset shifts `fff5` indication's CCC slot out of sync with `ccc_values[]`. Hardware-resetting the DKs via `JLinkExe` cleared RAM cleanly; `manual_bonding.py` sets `_preserve_gatt = True` to avoid triggering `GATT_RESET_SERVER`. Future firmware updates should add `memset(ccc_values, 0, sizeof(ccc_values));` in `reset_server`.

## 4. Offline Gates Verified

- `pixi run just fmt` & `pixi run just lint` (Rust clippy `-D warnings`, Ruff across `tools` + `tests/peripherals/nrf52840`, profile isolation, Cargo layering): **PASS**
- `pixi run just docs-check-mermaid`: **PASS**
- `pixi run just verify` (Workspace Rust 805 passed, Tauri plugin 44 passed, Dashboard Vitest 7/7, API snapshots 6/6, `freeze_inventory=fresh`, Packaging 128 passed, dist verify 5/5, UI assets fresh): **PASS**
- `pixi run just tauri::gate`: **PASS**
- `python -m unittest discover -s tools/tests -t . -q`: **PASS** (1,067 tests)
- `pixi run just peripheral::nrf52840-test`: **PASS** (351 + 5 tests)
- `npm --prefix tests/consumers/react-native-bleng test`: **PASS** (22 suites / 239 tests)

## 5. Explicitly Not Covered Here

- Android `gate` (17 scenes) ran on APK digests `343e4800…` / `a2e8ec5b…`; after the `RemoveBond` fix, rebuilt APKs `d01ca8a1…` / `6f6bfe57…` were verified live with `manual-bonding` and `recovery-ten` (10 cycles) plus full offline Rust/Python gates.
- ABI freeze, npm/crates/Maven publishing, and Windows/Linux desktop backends remain out of scope.
