# 2026-12-14 Tauri Android shell installation, recovery and overlap

**Both physical runs passed** on PHB110 `<android-device>` (API 36) with fresh leases. Both retain `host_gate_status=pending`.

The dirty worktree at `6946b350` reused the [verified arm64 debug build](2026-12-14-android-service-changed-preflight.md) of `dev.blengine.workbench`. APK SHA-256 `4feb1e1ec2ae3991675a445305d92d3de365a0c51a5cfb78d03e0d38c273cc5b` matched both frozen copies and installed readbacks. All 40 Dashboard inputs were fresh and the 255 selected build inputs were unchanged across runs.

Both installer logs show only push, `adb shell pm install -r` with `Success`, and removal of the uploaded APK. Shell UID was 2000. Receipts recorded `use_root=false`, `test_only=false` and `grant=false`. `--use-root` was scoped to test-host permissions and scene IPC.

## Recovery on DK-A

`pixi run --frozen --no-install just tauri::android-managed-sequence --only recovery-ten` passed 10 cycles in 59 seconds on `jlink:<dk_a-serial>`. The merged receipt passed 424 steps including 10 drops and 9 advertising resumes. Offline `verify_scan_bundle` and `verify_android_session` passed.

- `.work/tauri-android-managed/2026-12-14-shell-recovery-ten-a/`
- Run `52af3f27-96b6-40e2-bd88-91ad7b7291cc`, session `28e6b026-ead0-43b4-9034-43ea6df92bc0`

## Two-peer overlap

`pixi run --frozen --no-install python -m tools.rf probe --surface tauri --platform android --probe overlap` passed 33 steps. A returned `426c65487562` while DK-B (`jlink:<dk_b-serial>`) held read ticket 26. The same ticket retired on release. B survived A's disconnect and returned the same bytes.

- `.work/probes/2026-12-14-tauri-android-shell-overlap-a/`
- Run `947beb55-f7d4-46ce-8be0-09089a4cf991`, session `6fd0eea8-4c77-4301-ac28-773dc47f1c4d`

Offline `probe_tauri.verify_pair` passed against the rebuilt plan. Both fixture receipts and the manifest (66 files, 6 directories) matched. `verify_android_session` checked release with no scene claims. Bound identity matched finalization separately.

Both runs ended with zero native resource counters, restored SCAN and CONNECT grants, stopped workbench, inactive advertising and clean lease release. No blockers, resets, flashes or radio toggles occurred.
