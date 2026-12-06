# Fixture image re-verification: both sequences re-passed on the current image (2026-11-27)

The fixture image changed with
[`2026-11-27-fixture-gatt-write-capacity.md`](2026-11-27-fixture-gatt-write-capacity.md) (tester
commit `cd51f1f728cd`, normalized images A `7eec5c77…` / B `f3a3ea4c…`), and the tracked
contracts moved with it. The mobile baseline in `AGENTS.md` cites runs from **2026-11-26 on the
previous image**, so those claims cannot describe what is installed now. This is the re-run.

## Android: 20/20 on the current image

```text
pixi run just react-native::formal-host-android-managed-sequence \
  --output .work/android-native-sequence/2026-11-27-c --device 3ac5cc09 \
  --app-id com.blehubblenghost --activity com.blehubblenghost.MainActivity \
  --apk …/apk/debug/app-debug.apk --apk-sha256 a6a536a145c575802c9140d5051f48ceea6039ee17f6f6c7a389cfeefd187d45 \
  --test-apk …/androidTest/debug/app-debug-androidTest.apk --test-apk-sha256 0578d9b2690398cd6dd17097b6929e9c27997903a7f9aeff801bfc65fbafc7ad \
  --fixture-contract …/contracts/multifunction-rf-v2-a.json \
  --fixture-profile …/profiles/multifunction-rf-v2-a.json \
  --fixture-port /dev/cu.usbmodem0010502520281 --fixture-resource-identity jlink:1050252028 \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root
```

`scene_sequence=passed`, all 20 scenes, 730 s (12.2 min):

```text
scan notification indication background io link-facts disconnect descriptor-io
devices-query devices-kinds adapter-control connect-failure auto-connect cancellation
write-reject ccc-enable-reject ccc-disable-reject passive-disconnect recovery recovery-ten
```

Per scene: `status=passed`, `fixture_status=passed`, `phone_status=passed`,
`session_status=passed`, `cleanup_errors=[]`. `host_gate_status=pending` is the declared
design state (the App's own result is not the host gate), unchanged from previous runs. The
same lane passed 20/20 earlier the same day on the previous image
(`.work/android-native-sequence/2026-11-27-b`), so this compares like with like: the firmware
change did not move any Android managed scene.

## iOS: 20/20 on the current image, after the phone was rebooted

Three attempts were never admitted, device `00008110-000C61160C39401E`, App tree
`1eef8b9b…`, xctestrun `BleHubBlengHost_iphoneos27.2-arm64.xctestrun`:

| Attempt | Root | Result |
|---|---|---|
| 1 | `.work/ios-native-sequence/2026-11-27-b` | `scan` failed at scene admission |
| 2 | `.work/ios-native-sequence/2026-11-27-c` | same, new root |
| 3 | `.work/ios-native-sequence/2026-11-27-d` | same, after a 45 s pause |

Every attempt failed with the same platform error at the XCTest runner's own initialisation,
before any scene step ran:

```text
RuntimeError: XCTest reported "The test runner failed to initialize for UI testing.
(Underlying Error: Timed out while enabling automation mode.)" (xcodebuild exit=65).
```

What was checked, so the conclusion was not a guess:

- the phone display was lit (`display_state`: `awake=True`, luminance `233.14`) — not the
  sleeping-screen failure mode;
- no leftover `xcodebuild` / `testmanagerd` / host App process before the retries;
- each attempt installed and launched the frozen tree, started and closed the fixture, published
  its bundle with `cleanup_errors=[]` — the failures were isolated to the UI-testing channel;
- the same condition hit the **last** scene of today's earlier run on the previous image
  (`.work/ios-native-sequence/2026-11-27-a`: 19 scenes passed, `recovery-ten` failed with the
  identical message).

Per `AGENTS.md` this is the known XCTest automation-channel degradation. The fix was the
phone's own reboot — a human action; nothing here reboots or resets a device. The first run after
it, with unchanged device/App tree/xctestrun/fixture inputs, passed **all 20 scenes**:

```text
scene_sequence=passed scenes=scan,notification,indication,background,io,link-facts,disconnect,
descriptor-io,devices-query,devices-kinds,adapter-control,connect-failure,auto-connect,
cancellation,write-reject,ccc-enable-reject,ccc-disable-reject,passive-disconnect,recovery,recovery-ten
root=.work/ios-native-sequence/2026-11-27-e
```

20 scenes, every `status=passed`, `cleanup_errors=[]`, `host_gate=pending` (declared design
state), 1 498 s (25.0 min). That the blocker was environmental is measured rather than assumed:
the same frozen inputs failed admission three times and then passed every scene once the
automation channel came back.

## Offline suites (all green)

| Suite | Result |
|---|---|
| `tests/peripherals/nrf52840` | 378 passed |
| `tools/tests` | 1081 passed, 1 skipped |
| `tools/tests/react_native` | 990 passed, 1 skipped |
| `pixi run just binding freeze-inventory` | regenerated; `test_freeze_inventory` passes |
| `ruff check` / `ruff format --check` / `just --fmt --check` | clean |

Two offline gaps were **found and fixed in this slice**; both were left behind by the session
schema 2 change rather than by the firmware work:

1. `tools/tests/react_native/test_bleng_scan_evidence.py` still wrote a schema-1 fixture request
   without `advertising_policy`, and a receipt without `advertising_policy`, and built an
   eleven-capability contract. It now uses `fixture_session.SESSION_SCHEMA_VERSION`, declares
   `one-shot`, and lists the twelve capabilities.
2. `tools/react_native/bleng_scan_evidence.py` kept its own copy of the request key set and
   rejected the schema-2 request as a partial snapshot. `fixture_session.REQUEST_KEYS` is now the
   single source, used by both the loader and the offline verifier.

The freeze inventory document was also stale: it did not know the `BackendHandoff` declaration
added earlier in this working tree (77 vs 78), so it is regenerated (it is generated, never
hand-edited).

## Not proven

- Android instrumentation / companion lanes and the native HIL lanes were not re-run in this
  slice; only the managed 20-scene sequences were.
- The iOS sequence used DK-A's contract/profile (the same inputs its previous sequence used), so
the two DKs' images are proven separately rather than in one iOS run.
