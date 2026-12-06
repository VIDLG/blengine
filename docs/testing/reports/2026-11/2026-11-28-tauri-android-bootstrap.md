# Tauri Android: one Rust image, a Kotlin backend, and a real GATT pass

Date: 2026-11-28. Candidate: the uncommitted worktree at `377b30c8` + the desktop/mobile lane
changes. Evidence, not a plan change: `PLAN.md` §5.7 owns the design.

## What was added

| Piece | Where |
|---|---|
| Kotlin bootstrap (ticket → backend → deliver → install, permission request, receipt on failure) | `examples/tauri/android/src/main/kotlin/dev/bleng/workbench/BlengBootstrap.kt` |
| The two JNI entry points (`blengBackendTicket`, `blengInstallOwner`) | `examples/tauri/src/android.rs` |
| Re-runnable project patch (Gradle repo + dependency + source dir + packaging + permissions + `MainActivity` hooks) | `tools/tauri_mobile/android_owner_bootstrap.py` |
| Host-side driver (push a plan, launch, read the receipts) | `tools/tauri_mobile/android_scene.py`, `pixi run just desktop::tauri-android-scene [plan]` |
| Mobile scan plan | `examples/tauri/scenes/mobile-radio-scan.json` |

Names that claimed a platform were corrected in the same pass, because the app ships on a phone:
the identifier is `dev.bleng.workbench` (not `dev.bleng.desktop`), the Kotlin package and JNI names
follow it, and the shared SwiftPM package is `BlengAppleLauncher`. The CLI daemon's launchd label
stays `dev.bleng.desktop` — that one really is desktop-only.

**One Rust image, proven at the symbol level.** The Tauri app's `libbleng_tauri_lib.so` exports
`uniffi_blehub_fn_*`, `uniffi_blehub_checksum_*` and — decisively —
`ffi_blehub_uniffi_contract_version` (checked with the NDK's `llvm-nm`). So the published AAR's
Kotlin bindings are pointed at it with
`System.setProperty("uniffi.component.blehub.libraryOverride", "bleng_tauri_lib")` before first
use, and the AAR's own `libblehub_uniffi.so` is excluded from packaging. The alternative — shipping
both `.so` files — would give two Rust images and two ticket registries, so `deliver_backend` would
answer `unknown backend handoff ticket`; that is the same defect the macOS/iOS lanes avoid with one
link owner.

**Ordering is not a race.** Kotlin's `MainActivity.onCreate` runs after `super.onCreate`, which is
where the Rust app starts — but the two are not ordered against each other. `blengInstallOwner`
therefore records its request and answers it immediately when the `AppHandle` already exists, or
leaves it for Tauri's `setup`, which answers it as soon as the handle is created. The call returns
`2` ("deferred") in that case. No sleep-and-retry loop.

**The adapter answer is not a race either.** The plugin's adapter lane can deliver its first
snapshot before/after a listener registers, so the bootstrap records the backend's state at
assembly (`Host::start` already asked it) before delivering the owner, and `receipt::record`
collapses consecutive identical lines. Two consecutive launches now both print
`adapter=powered_on`.

## Commands and results

```text
cargo tauri android build --debug --target aarch64 --apk \
  --config '{"build":{"beforeBuildCommand":"true"}}'
  Finished 1 APK …/app-universal-debug.apk

python -m tools.android.install_apk --device physical --serial 3ac5cc09 --apk …
  android_apk_install=passed

# grants are a device step: the shell may not grant runtime permissions
adb shell su -c 'pm grant dev.bleng.workbench android.permission.BLUETOOTH_SCAN'
adb shell su -c 'pm grant dev.bleng.workbench android.permission.BLUETOOTH_CONNECT'

pixi run just desktop::tauri-android-scene
  android_bootstrap=installed adapter=powered_on scene=not-requested device=3ac5cc09
  (twice, identical)

pixi run just desktop::tauri-android-scene examples/tauri/scenes/radio-gatt.json
  android_bootstrap=installed adapter=powered_on scene=passed device=3ac5cc09
  wait   adapter-state = powered_on
  tap    "Scan 5s"        (19 advertisements, real peers)
  tap    "Connect"        → connection 2
  tap    "Discover GATT"  → 21 characteristics, log "gatt: 4 service(s)"
  tap    "Read"           → fff30000 contains "42 6c 65 48 75 62"
  tap    "Disconnect"     → connection count 0

pixi run just desktop::tauri-android-scene examples/tauri/scenes/mobile-radio-scan.json
  scene=passed; two real advertisements; log "scan finished"

pixi run just desktop::tauri-android-scene examples/tauri/scenes/radio-io.json
  scene=passed: Connect → Discover GATT (21) → type "cli" → Write → Read → 63 6c 69

pixi run just desktop::tauri-android-scene examples/tauri/scenes/radio-write-commit.json
  scene=passed: Write → log "wrote 22 (3)" → Read → "x" → Disconnect

# real notification: the fixture's coordination handshake
pixi run just desktop::radio-fixture a .work/desktop-radio/notify
pixi run just desktop::tauri-android-scene \
  examples/tauri/scenes/mobile-radio-notify.json .work/desktop-radio/notify
  android_bootstrap=installed adapter=powered_on scene=passed notification=applied
  … subscribed 23 → notification … (value set by the fixture after the host wrote
    subscription-enabled) … Unsubscribe

pixi run just desktop::tauri-android-scene examples/tauri/scenes/mobile-radio-descriptor.json
  scene=passed: the fff20000 CCCD reads 00 00 before the subscription and 01 00 after it
  (recorded as cccd_before / cccd_subscribed)
```

The scene receipt is the detail (`files/bleng-scene-receipt.json`): every step with its observation
and timing, written by the **desktop** executor (`examples/tauri/src/scene.rs`), reused unchanged.

### Runtime permissions: the app asks now

`BlengBootstrap.install` checks `BLUETOOTH_SCAN`/`BLUETOOTH_CONNECT` on API 31+, requests the
missing ones and continues from `onRequestPermissionsResult` (the patch adds that override to
`MainActivity`). A refusal is **not** a failure: the owner is installed anyway and the backend
reports the authorization it actually has.

Measured, with `BLUETOOTH_SCAN` revoked:

```text
I BlengBootstrap: requesting Bluetooth permissions: android.permission.BLUETOOTH_SCAN
I BlengBootstrap: owner install deferred to the Tauri setup
receipt: adapter=powered_on / bootstrap=installed
```

The request path runs and the bootstrap proceeds with whatever was granted. The **dialog's
"Allow" button is still a person's tap**, so radio runs on this rooted lab phone pre-grant with
`adb shell su -c pm grant …`; the ROM also answered the revoked-by-shell case without showing a
dialog. What is unverified is the interactive dialog acceptance, not the request/refusal handling.

## Two defects this run caught

### 1. `BLUETOOTH_SCAN` without `neverForLocation` scans, but sees nothing

First scene run: tap scanned, the UI logged `scan started: session 1` and `scan finished: session
1`, and **zero** advertisements arrived. The manifest had a plain `BLUETOOTH_SCAN` permission. On
Android 12+ a scan permission without `usesPermissionFlags="neverForLocation"` leaves results
filtered unless the app also holds location access. Fixed by mirroring the RN host's declarations
(`neverForLocation` plus `ACCESS_FINE_LOCATION maxSdkVersion=30`), after which the same plan
delivered 19 advertisements.

### 2. The adapter lane's first snapshot is order-dependent

The bootstrap originally relied on the plugin's `bleng://adapter` event for `adapter=…`, which
produced the line only sometimes (identical plan, same device: `adapter=powered_on`, then just no
line at all — the host tool reports that as `not-observed`). The fix is not a longer wait: the
assembly already asks the backend for its adapter state (`Host::start` → `adapter_snapshot`), so
that fact is recorded before delivery and the event only adds later changes.

### Subscription and notification (fixture handshake)

The fixture already has the coordination protocol the RN lanes use: it waits for
`subscription-enabled`, sets the `updates` value (which the Zephyr stack notifies), writes
`value-applied`, and waits for `subscription-disabled`. `desktop::radio-fixture a <dir>` now passes
a coordination directory to `provider direct-start`, and `desktop::tauri-android-scene <plan> <dir>`
writes the marker ~30 s after launch (scan + connect + discover + subscribe finish well inside
that) and acknowledges the disable when the scene ends.

Measured:

```text
android_bootstrap=installed adapter=powered_on scene=passed notification=applied device=3ac5cc09
  tap  Subscribe        → log "subscribed 23 → notification"
  wait characteristic   → ef (the fixture's notification_value_hex)
  tap  Unsubscribe      → log "unsubscribed …"
```

The coordination directory ends with all four markers (`subscription-enabled`, `value-applied`,
`subscription-disabled`, `post-disable-triggered`), so the peer really set the value after the
subscription and the App received it.

### Descriptor I/O (CCCD across a subscription)

The peer's CCCD (`00002902…`) can be read before and after a subscription, which is the descriptor
side of the same lifecycle the notification test covers. The plan needed one UI fact the surface
did not expose: every CCCD row renders the same UUID, so `within: "descriptor"` could only reach
the first one. Each descriptor row now renders `descriptor <uuid> of <characteristic-uuid>`, which
lets the existing `within_text` scoping name the right row without a new plan verb:

```text
cccd_before     … of fff20000-…  00 00
cccd_subscribed … of fff20000-…  01 00
```

### Background window (home → notify → back)

The App is sent home by the host (the plan runs inside it, so it cannot reliably foreground
itself), the fixture is told to notify, and the host brings the task back. Timestamps decide
whether the notification was processed *while away* or only on return:

```text
android_background=home               at=1795880800432
android_background=subscription-enabled at=1795880800434
android_scene_window=1795880778601-1795880805112   ← scene end, 4.7 s after HOME
android_background=resumed            at≈1795880812432 (HOME + 12 s)
android_bootstrap=installed adapter=powered_on scene=passed notification=applied
  background=away:12s device=3ac5cc09
```

The post-sleep `wait` for `ef` matched in **13 ms** and the scene (read + unsubscribe +
`unsubscribed`) finished 4.7 s after HOME — before the resume. The pid was still the same process
afterwards (`am start` answered “current task has been brought to the front”), so this is not a
restarted app replaying state.

**What this does not prove:** that a *long* background or Doze can be survived. The sample has no
`connectedDevice` foreground service (the RN lane does), the dwell here is 12 s, and the phone was
plugged in with the WebView in memory. Those are the next measurements, not assumptions from this
run.

## What is proven

- The Kotlin platform backend (`platforms/android`) is constructed on its own looper thread, handed
  to Rust through a `BackendHandoff` ticket, assembled into one owner and delivered to the deferred
  plugin — `bootstrap=installed` on a real OnePlus PHB110 (Android 16).
- The radio answered: `adapter=powered_on`.
- A command crossed the whole path — **webview → IPC → plugin → host → Android backend → radio →
  back to the UI**: scan delivered real advertisements, connect established `connection 2`,
  GATT discovery returned 21 characteristics across 4 services, a read of `fff30000` returned
  the fixture's `BleHub` bytes, a write/read-back of `fff10000` returned `cli`, a write of `x`
  logged `wrote 22 (3)` and read back `"x"`, and disconnect returned the connection count to 0.
- The app requests the Bluetooth runtime permissions itself and installs the owner even when the
  answer is a refusal.
- A real subscription delivers a real notification: subscribe → the fixture sets `ef` → the App
  shows it → unsubscribe, with the fixture's own `value-applied` acknowledgement.
- Descriptor I/O follows the same lifecycle: the `fff20000` CCCD reads `00 00` before the
  subscription and `01 00` after it.
- A 12 s home/away window does not stop the App from processing a real notification and its own
  unsubscribe: the scene finished 4.7 s after HOME, before the host resumed the task, in the same
  pid. This is a short-window result, not a background/Doze pass.
- One Rust image: the app `.so` carries the UniFFI contract symbol the published bindings check, and
  the AAR's `.so` is not packaged.

## What is not proven

- **The permission dialog's "Allow" is still a person's tap.** The request and refusal paths run
  (measured), but accepting the system dialog was not exercised; radio runs pre-grant with `pm`.
- **Debug APK, no soak, no background/foreground lane.** The `background` scene and the
  connected-device foreground service are RN-lane evidence, not Tauri's.
- **iOS has no device evidence**: the simulator assembles the Apple owner and has no Bluetooth, so
  `adapter=unavailable` there is the backend's assembly answer.
- The receipt is app-private (`files/`); reading it needs a debuggable build (`run-as`) or root.

## Next

1. The same `install_owner` path on a physical iPhone (signing identity is a human step).
2. A real background lane: a `connectedDevice` foreground service plus a long/away window (Doze,
cached-process freezer) and a soak, mirroring the RN evidence instead of extrapolating from the
12 s run.
3. Re-run the 11 fake scenes, the four radio plans and the background run after any UI change; the
   descriptor row's text and the pinned surface are part of that contract now.
