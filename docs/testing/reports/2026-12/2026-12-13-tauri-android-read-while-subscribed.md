# 2026-12-13 Tauri Android read while subscribed

**Passed on one physical PHB110 running Android API 36.** The Tauri debug workbench completed two explicit reads during one active notification subscription to DK-A. The app then pulled a notification on that subscription, disabled it and closed. This is a targeted `mobile-rf-probe` with `host_gate_status=pending`. The 18-scene gate and ABI status are unchanged.

## Candidate and run

- BLEngine `0.2.1` from the uncommitted worktree based on `6946b35015166047942d86e84322964f62fcd1f8`. Engine sources changed during the first build. The tested rebuild had matching source fingerprints before and after the build.
- `pixi run --frozen --no-install just tauri::android-build aarch64 debug` built `dev.blengine.workbench`. `pixi run --frozen --no-install just desktop::web-stale` reported 39 fresh inputs.
- Frozen and installed APK SHA-256 `a83e3a3766bccc42d74602a1cf52ab8fb2d9044998c01a32ba83e148294f3f05`.
- `pixi run --frozen --no-install python -m tools.rf probe --surface tauri --platform android --probe read-while-subscribed` used the selected physical device, the pinned APK, DK-A only, `--authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root` and a fresh output directory. The probe selects shell installation separately from permission management.
- Local evidence root `.work/probes/2026-12-13-tauri-android-read-while-subscribed-a/`. Run `317ee2a7-5ff4-4aa6-bb53-dbcd6b51193a`, Android session `8d25d724-b110-4fed-978e-dc9f8fbcc2d2`, fixture session `625c7da3-0b9b-4414-b9b4-2bf5c9ec65e8`.

## Physical observations

The scan found `BleHubMultiRfV2DKA` advertising `fd600000-0000-4000-8000-000000000000`. The pinned Multifunction Fault v2 A profile mapped `updates` to `fff20000-0000-4000-8000-000000000000`. The app reported `gattMatch=one`, `gattProps=read,notify,indicate` and `notifyMode=notification`. The ledger recorded one connection, one discovery and one enable. The target stayed unchanged through disable.

| Observation | Subscription | Completed reads | Events pulled | Bytes |
|---|---|---:|---:|---|
| Enable acknowledged | subscribed | 0 | 0 | |
| Explicit read 1 | subscribed | 1 | 0 | `00` |
| One acknowledged DK-A publication | subscribed | 1 | 0 | `ef` |
| Explicit read 2 | subscribed | 2 | 0 | `ef` |
| Notification pull | subscribed | 2 | 1 | `ef` |
| Disable acknowledged | ended | 2 | 1 | |

Both `gatt-result` observations named the full UUID. `notify-latest` carried the byte value alone. The single active subscription, unique target and uninterrupted ledger identify its source. The second read left the event available for a separate pull. The run does not establish the precise ordering of native callbacks, behavior on other Android versions, or concurrent ATT operations.

All 48 steps passed. All 16 raw UI reads agreed with their receipt summaries. The action ledger contained 19 successes and zero omissions. The harness reached `state=closed`. Its final link label still showed `connected`. The independent native shutdown snapshot reported `callbacks=0`, `connections=0`, `pending_io=0` and `peripherals=0`.

## Evidence and safety

The offline replay reconstructed the same plan from the captured fixture profile. A new inventory matched all 58 files and five directories in the manifest. The manifest SHA-256 was `38fb21eff7680098975b64f4e77f8379ec77947ed56ebe00983830d9fabe7481`. The fixture request, live under-lease identity proof, contract and profile hashes, and passive close agreed.

The managed install receipt recorded `use_root=false` and `grant=false`. Only the test workbench was updated. Root authority was limited to the test host's Bluetooth permission scope and scene IPC. SCAN and CONNECT were granted at baseline and matched after cleanup. The bound process identity matched finalization. The host remained installed and stopped. The phone lease was released, DK-A advertising was inactive, fixture resources were closed and cleanup reported no errors. No firmware programming, radio toggles, interactive approval, permission revocation or foreign app cleanup occurred.

## Rerun B on the updated Tauri Android candidate

**Passed on the same PHB110, API 36, and DK-A.** After the acknowledged disable the app still reported `link=connected`. The final observation changed to `state=closed`, `link=none`, `linkEnd=none`. It retained `notify=ended`, `notifyMode=notification` and `notifyTotal=1`. No disconnect command appeared in the ledger. Run A above remains the record of the earlier `link=connected` label after close.

### Commands and build identity

These commands ran from the repository root. The output directory belongs to this run and must remain intact.

```sh
pixi run --frozen --no-install -e android python -m tools.platform.android.toolchain verify
pixi run --frozen --no-install -e android python -m tools.platform.android.toolchain device-select --mode physical
pixi run --frozen --no-install just tauri::android-build aarch64 debug
pixi run --frozen --no-install just desktop::web-stale
shasum -a 256 tests/consumers/tauri-bleng/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
pixi run --frozen --no-install pnpm --dir frontends/dashboard run test src/sceneHarness/SceneHarness.test.tsx
pixi run --frozen --no-install ruff check tools/rf/probe_subscribed.py
pixi run --frozen --no-install ruff format --check tools/rf/probe_subscribed.py
pixi run --frozen --no-install python -m pytest -q tools/tests/rf/test_mobile_probe.py
pixi run --frozen --no-install python -m tools.rf probe --surface tauri --platform android \
  --probe read-while-subscribed --device <android-device> \
  --apk tests/consumers/tauri-bleng/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk \
  --apk-sha256 aaa11e4d6c0375e39ecc5492ac5d35ed02e7c6757a6fd000e93af07e7329b4f7 \
  --dk-a-identity jlink:<dk_a-serial> --authorize-install --authorize-fixture-start \
  --authorize-bluetooth-permissions --use-root \
  --output .work/probes/2026-12-13-tauri-android-read-while-subscribed-b
```

The Android recipe ran `just desktop::web` including `tsc --noEmit && vite build`. The freshness check passed for all 39 inputs. The selected 272 source and configuration files had the same fingerprint before the build and after the probe. The built, frozen and installed APKs matched the SHA-256 above. The generated dashboard bundle `index-Bq0eGLXV.js` and packaged arm64 native library both contained `gatt_invalidated`. The library also contained the bundle name. This probe did not trigger a GATT invalidation or verify the behavior of `awaitGattInvalidated`.

The dashboard harness passed 7 tests. The offline mobile probe suite passed 27 tests and 97 subtests. Both scoped Ruff checks passed. The new check in `tools/rf/probe_subscribed.py` requires `link=none` and `linkEnd=none` after this scene's direct close. It rejected run A's stale label and rejected an in-memory copy of run B with an invented `linkEnd=ownerClosed`.

### Fresh evidence and cleanup

- Run `c8b6f240-26a3-4449-88cf-258e40deeabc`, phone session `fc08a10a-c403-44e2-b4f9-780032e4b9f7`, fixture session `3444a644-06d3-4bed-b409-e6ba142de9f1`.
- The app found `BleHubMultiRfV2DKA` and matched one `fff20000-0000-4000-8000-000000000000`. Both explicit read results named that UUID. Read 1 returned `00`. The host published `ef` once through DK-A between the reads and acknowledged the handoff. Read 2 returned `ef`. Both completed with `notify=subscribed` and zero pulls. A separate notification pull returned `ef` on the single active subscription.
- Offline replay reconstructed the plan from the captured profile and verified all 48 steps, 16 raw UI observations and 19 successful ledger entries with zero omissions. Native shutdown reported `callbacks=0`, `connections=0`, `pending_io=0` and `peripherals=0`. The manifest matched 58 files and five directories. Its SHA-256 was `31d17568a9a0dd9212cbe83c0ae2af54138d4795c19f7512db67c06798b5cd38`.
- The shell installer updated only `dev.blengine.workbench` with `use_root=false` and `grant=false`. Root authority was limited to test-host Bluetooth permissions and scene IPC. The bound process matched finalization. The workbench remained installed and stopped. SCAN and CONNECT matched their granted baselines. The phone session was released, DK-A advertising was inactive and fixture resources were closed. There were no cleanup errors, firmware changes, radio toggles, prompts or foreign app stops.

Only this probe ran on the updated candidate. Its scope remains `mobile-rf-probe` with `host_gate_status=pending`.

## Rerun C after the scene harness started observing GATT lifetime

The same managed `read-while-subscribed` probe passed 48 of 48 steps with a fresh Tauri debug build, PHB110 on API 36 and DK-A. The dashboard freshness check covered 40 inputs. Run C used APK SHA-256 `4feb1e1ec2ae3991675a445305d92d3de365a0c51a5cfb78d03e0d38c273cc5b`. The verified evidence is under `.work/probes/2026-12-13-tauri-android-read-while-subscribed-c/`.

The two explicit reads returned `00` then `ef`, and the notification pull independently returned `ef`. Final status was `state=closed`, `link=none`, `linkEnd=none`, `notify=ended`. All four native resource counters were zero. The host was stopped, permission grants restored, the fixture closed and both leases released. The probe exercised the updated observer during normal use. It did not trigger a native Service Changed event. The full host gate remains pending.
