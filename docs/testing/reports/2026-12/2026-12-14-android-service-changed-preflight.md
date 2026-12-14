# 2026-12-14 Android Service Changed on DK-A

**Passed 50/50 steps including the post-read checkpoint** on the managed API 36 phone and DK-A. The unmodified Tauri scene harness observed GATT invalidation without pulling notifications. The phone explicitly subscribed to Service Changed (`2A05`). This targeted `mobile-rf-probe` leaves the host gate pending.

## Preflight correction

Excluding historical subscribers was an extra precaution in the first preflight. The managed fixture permits transient database changes. Both DKs attested under fresh leases, reported GATT mask `0xf7dbffffe` including `CHANGE_DB`, and had no live peer or temporary service. Disconnected CCCD reads cannot enumerate retained subscriptions. Only DK-A participated in RF.

## Reproduction

```sh
pixi run --frozen --no-install just tauri::android-build aarch64 debug
pixi run --frozen --no-install just desktop::web-stale
pixi run --frozen --no-install python -m tools.rf probe --surface tauri --platform android \
  --probe service-changed --device <android-device> --dk-a-identity jlink:<dk_a-serial> \
  --apk tests/consumers/tauri-bleng/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk \
  --apk-sha256 4feb1e1ec2ae3991675a445305d92d3de365a0c51a5cfb78d03e0d38c273cc5b \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root \
  --output .work/probes/2026-12-14-tauri-android-service-changed-e
```

Use a fresh output directory and the actual APK hash for another run. All 40 dashboard inputs were fresh. Installation used shell (`use_root=false`, `grant=false`). Root was confined to test permissions and IPC.

## Final run with the post-read checkpoint

Run `64a7caeb-a1da-4574-b4be-62ad5e79496d` (`-e`) used fresh phone session `10d5227c-7157-4357-8c47-1fbf55d943d1` and fixture session `7af7ba78-0b7a-4e04-95bb-5020a94526b9`. The shell-installed APK matched the hash above. DK-A attested as `7eec5c77a5d5a3df5bc21f1ea90d54c34cfef7795e68ec4d818e3b9d43fd475f`.

- The phone read the run's 16-byte challenge before subscribing. Service Changed CCCD 4 went from `0000` to `0200`. The separate updates CCCD remained `0000` at binding. The tester added handle 51 to the 50-attribute table.
- Receipt indices 32, 35 and 44 showed `ready → none → ready` on one connected link. The subscription ended and the addressable match disappeared before rediscovery. The recovered read at index 43 returned the same challenge. Handoff 45 confirmed the original peer, connection epoch 21, bearer epoch 21 and database epoch `99 → 100 → 100` before close at index 46.
- The bound workbench process (PID 3857, UID 10401) logged `BluetoothGatt.onServiceChanged` at `1797184523.717`, between the first `onSearchComplete` at `1797184519.700` and rediscovery at `1797184524.905`. These device logcat markers are outside the sealed manifest.

### Caller observation

After discovery, [the controller](../../../../frontends/dashboard/src/sceneHarness/controller.ts#L1144-L1151) starts `observeGatt` for that link and session. [The live client](../../../../frontends/dashboard/src/sceneHarness/client.ts#L45) calls `awaitGattInvalidated`, which waits on [retained session validity](../../../../integrations/tauri-plugin-bleng/src/commands/gatt.rs#L32-L49). Success withdraws the GATT view and marks the subscription ended. Observation loss would show `failed` and `unverified`. The complete 18-action ledger contained one connect, two discoveries and no `notify-pull`, explicit disable or cache refresh. `notifyTotal` stayed zero.

This proves caller observation independent of notification pulls **with an explicit `2A05` subscription**. Neither the initial disabled CCCD nor attempt `-b` establishes RF delivery without that subscription. The separate fake-backend tests `gatt_invalidated_without_subscription_is_retryable_and_retained` and `unsolicited_invalidation_is_visible_without_consuming_the_backlog` both passed.

### Cleanup and replay

All four native counters reached zero. After disconnect the owner removed the temporary service and verified the original table and value. Advertising was inactive, the serial port was free, and the app and its UID were absent. SCAN and CONNECT matched their baseline grants. Both leases were released with no cleanup errors. Offline replay verified the plan, receipt, attestation and all 58 files and five directories. Manifest SHA-256 was `489372ce05fd9176cf5611418c04444a462adaeec9575584113bf8bcdb1db25b`.

**Preserved failure `-d`.** Run `3b07ae1e-867d-4505-bcfa-428d69530155` completed 50 steps and restored DK-A. Android finalization still saw the app or UID after force-stop and quarantined the phone lease. The run remains failed. After confirming the app and UID were absent and owner PID 24108 had exited, `tools.platform.android.release_stale_lease` released only that session. The audit receipt is `.work/android-radio-leases/stale-release-cb8a54ed-aee6-4b81-9b3d-0b96f4f7f888.json`. Its probe manifest also matched on replay. No reset, radio toggle, pairing, firmware change or foreign process stop was used.

## Earlier runs before the post-read checkpoint

Sibling attempt `-a` reversed the BTP address twice. The corrected `-b` saw updates CCCD `0100` while Service Changed remained `0000` for three seconds. Neither issued ADD.

Run `5c31ba76-293a-45d1-99f5-8962d962ea89` (`-c`) passed 49/49 steps. It read the unique 16-byte challenge, then explicitly subscribed to `2A05`. The leased tester observed CCCD 4 changing `0000` → `0200`. GAP and ATT agreed on the peer. Connection and bearer epochs stayed 836. [Zephyr ADD](https://github.com/VIDLG/zephyr/blob/cd51f1f728cdb689f71c24924fcf073c9e9c0ff6/tests/bluetooth/tester/src/btp_gatt.c#L2741-L2796) added only handle 51. Database epoch advanced 3936 → 3937.

Device `BluetoothGatt` logcat markers filtered to bound PID 19275 and UID 10401 are transcribed below, outside the sealed manifest.

```text
1797180336.335 onSearchComplete
1797180340.430 onServiceChanged
1797180341.648 discoverServices
1797180341.657 onSearchComplete
```

The receipt showed `ready → none → ready`, subscription ended, and identical challenge readback without reconnect or cache refresh. All four native counters reached zero. After disconnect the owner removed its service and verified the original 50 attributes and value. All three manifests matched. Permissions matched baseline, the app stopped, advertising ceased, and leases released without cleanup errors. No pairing, bond removal, radio toggle, reset or flash occurred.

## Rerun after bounded process polling

Run `2db19132-edb4-4fb8-a8d3-fe4ce62abd41` (`-f`) passed 50/50 on the same APK under fresh leases. Android logged `onServiceChanged`. The post-read check confirmed the same peer, connection and bearer epochs 22, and database epoch `109 → 110 → 110`. Receipt replay, manifest and cleanup checks passed.

**No delayed PID was observed.** After one `021-force-stop`, the first and only inventory (`022-processes`) showed no PID 9034, UID 10401 or workbench package. The two-second settling loop needed no retry.
