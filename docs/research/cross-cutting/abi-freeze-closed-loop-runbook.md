# ABI-freeze closed-loop runbook

The freeze needs **one complete run on one candidate**: both platforms' managed scene sequences,
the Android native lanes and contract test, the six artifact consumers, the package docs, and the
nine reviewed snapshots. This page is the checklist for that run.

- Machine form (single source of truth): `pixi run just freeze::closed-loop` (Markdown) or
  `pixi run just freeze::closed-loop-json` (JSON), generated from `tools/freeze_closed_loop.py`.
- Offline part, runnable now: `pixi run just freeze::closed-loop-offline`.
- It is **not** a freeze announcement and it does not change Phase exit conditions
  (see [`abi-freeze-readiness.md`](abi-freeze-readiness.md)).

## One command when the hardware is ready

The device half is a controlled executor, not a silent auto-run. `tools/freeze_closed_loop.py`
**prints** every step by default and only **executes the offline ones**; the device/artifact steps
run only from an explicit config through an explicit `--execute`, because they drive real phones,
the radio, permissions and the DK, and each lane owns its own flags. The repository forbids silent
device, radio, permission or firmware actions.

```sh
# 1. Write a template: every device/artifact step's argv is `null` (fill it, or skip it).
pixi run just freeze::closed-loop-init .work/freeze-closed-loop.json

# 2. Fill each step's argv (`[]` = no args) or move a key into "skip". See the commands below.
#    Example entries:
#      "android-native-contract": ["3ac5cc09"],
#      "android-backend-consumer": ["physical"],
#      "consumer-ios": [],
#      "android-sequence": ["--device", "3ac5cc09", "--output", ".work/android-native-sequence/<ts>"],
#      "ios-sequence": ["--device", "00008110-...", "--output", ".work/ios-native-sequence/<ts>"]
#    Top-level "artifacts" (label -> value) is recorded verbatim (device serials, Peripheral
#    identity). "artifacts_from_files" (label -> repo-relative path) is sha256-hashed after the
#    run; a missing file is recorded as `<missing: path>`. The Android APKs are hashed
#    automatically when present. Example:
#      "artifacts": {"iPhone": "00008110-...", "Peripheral": "jlink:1050252028 v2-a"},
#      "artifacts_from_files": {"iOS main.jsbundle": "tests/.../main.jsbundle", "xctestrun": "..."}

# 3. Preview the exact command per step; nothing is run.
pixi run just freeze::closed-loop-dry-run .work/freeze-closed-loop.json

# 4. Run it. Fail-closed on any unresolved step; stops at the first failure; writes a summary.
#    Any `skip` makes the verdict `incomplete`, never `passed`.
pixi run just freeze::closed-loop-execute .work/freeze-closed-loop.json

# 5. Render the formal report from the summary (and optional artifacts JSON). The runbook shape
#    is produced automatically; fill anything still "Not recorded" before treating it as evidence.
pixi run just freeze::closed-loop-report \
  .work/freeze-closed-loop/<ts>/summary.json \
  docs/testing/reports/<date>-closed-loop.md \
  <optional artifacts.json>
```

If you prefer to run gates by hand, use the printed commands and the four verdict rules below. A
step that was skipped is **not** a pass.

## Prerequisites (human)

- **Android**: the formal App device (OnePlus PHB110) reachable over `adb`; the SDK from the pixi
  env; the host APK/test APK built by the lane (`formal-host-android-build`).
- **iPhone**: unlocked, display **bright** (a sleeping screen accepts every command and answers none;
  `run_ios_scan` refuses a black screen — set Auto-Lock to Never), automation mode permitted; the
  signed App + `build-for-testing` manifest from `formal-host-ios-device-test-build` (uses only
  signing material already on this Mac).
- **Peripheral**: the DK (A or B) running the attested multifunction image, advertising with the
  `persistent` policy the scene sequences declare. Resolve identity from the receipt; do not flash
  or reset to make the run pass.
- **Toolchains**: Xcode and the Android SDK inside the pixi envs; no tool is installed by the run.

## The ordered loop

Offline gates are safe and cheap; the runbook's `closed-loop-offline` recipe runs exactly these:

1. **snapshots-blehub** — `pixi run just binding snapshot-check`
2. **snapshots-bleng** — `pixi run just binding bleng-snapshot-check`
3. **freeze-inventory** — `pixi run just binding freeze-inventory-check`
4. **api-docs** — `pixi run python -m unittest -q tools.tests.react_native.test_api_docs`
5. **quickstart** — `pixi run just react-native quickstart-typecheck`

Artifact consumers (build/run from staged artifacts; some need a device):

6. `pixi run just ffi android-backend-consumer <auto|physical>`
7. `pixi run just ffi android-bleng-build`
8. `pixi run just apple consumer-ios`
9. `pixi run just apple consumer-macos`
10. `pixi run just apple consumer-bleng-macos`
11. `pixi run just apple consumer-bleng-ios-unsigned`

Device gates (real phone/DK; flags owned by each lane — see the lane docs):

12. `pixi run just react-native formal-host-android-native-test <serial>`
13. `pixi run just react-native formal-host-android-native-notification <lane args>`
14. `pixi run just react-native formal-host-android-native-multi-link <peer args>`
15. `pixi run just react-native formal-host-android-native-adapter-transition <lane args>`
16. `pixi run just react-native formal-host-android-native-permission-transition <lane args>`
17. `pixi run just react-native formal-host-android-managed-sequence <device/output args>`
18. `pixi run just react-native formal-host-ios-managed-sequence <device/output args>`

Per-lane flags (contract/profile/peer/ring) live in each runner's `--help` and the lane reports
under `docs/testing/reports/` (for example `2026-11-26-android-native-lanes.md`).

## What to record

Every conclusion binds to the exact artifacts below (the "same candidate" rule). The runner
fills what it can mechanically: it sha256-hashes the Android APKs when they were built here, and
every `artifacts_from_files` entry; a missing file becomes `<missing: path>`. Use `artifacts`
literals for anything it cannot know (device serials, Peripheral identity), and point
`artifacts_from_files` at the iOS bundle/`xctestrun`/receipt files so their hashes are recorded
too. Capture the rest in the report, not from memory:

| Item | Where |
|---|---|
| Android App APK sha256, test APK sha256 | `tests/consumers/react-native-bleng/android/app/build/outputs/apk/**` |
| iOS App tree sha256 **and** `main.jsbundle` sha256 | the build output; compare by `main.jsbundle`, not the tree hash (two builds of one source differ) |
| `xctestrun` sha256 | `formal-host-ios-device-test-build` output |
| Peripheral image digest, boot nonce, identity (A/B) | the fixture receipt and the physical lease |
| Device serials + OS versions | `adb devices`, `xcrun` |

Evidence roots: `.work/{android,ios}-native-sequence/<timestamp>/`. Each scene writes its own
bundle; verify every bundle offline (`bleng_scan_evidence`) and require `integrity=passed` and
`cleanup_errors=[]`.

## Verdict rules

- **Same candidate only.** A snapshot pass on one build and a scene pass on another is not a loop.
- **Skip is not pass.** Every device/artifact step above must be run; a missing one means the loop
  is incomplete, not green.
- **Host gate is separate.** Managed scenes are `host_gate=pending`; 20/20 scenes is not a host-gate
  pass.
- **No stress/soak** is implied by the loop; `recovery-ten` is scene-level repetition.
- Report shape: follow [`2026-11-26-closed-loop.md`](../../testing/reports/2026-11-26-closed-loop.md).
