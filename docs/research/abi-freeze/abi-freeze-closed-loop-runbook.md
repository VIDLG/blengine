# ABI-freeze closed-loop runbook

The freeze needs **one complete run on one candidate**: both platforms' managed scene sequences
(17/17 `--tier gate` or 18/18 `--tier full`), the precompiled RN binary + minification checks, the
package docs, and the six reviewed snapshots. This page is the checklist for that run.

- Machine form (single source of truth): `pixi run just binding::closed-loop` (Markdown) or
  `pixi run just binding::closed-loop-json` (JSON), generated from `tools/abi/freeze_closed_loop.py`.
- Offline part, runnable now: `pixi run just binding::closed-loop-offline`.
- It is **not** a freeze announcement and it does not change Phase exit conditions
  (see [`abi-freeze-readiness.md`](abi-freeze-readiness.md)).

## One command when the hardware is ready

The device half is a controlled executor, not a silent auto-run. `tools/abi/freeze_closed_loop.py`
**prints** every step by default and only **executes the offline ones**; the device/artifact steps
run only from an explicit config through an explicit `--execute`, because they drive real phones,
the radio, permissions and the DK, and each lane owns its own flags. The repository forbids silent
device, radio, permission or firmware actions.

```sh
# 1. Write a template: every device/artifact step's argv is `null` (fill it, or skip it).
pixi run just binding::closed-loop-init .work/freeze-closed-loop.json

# 2. Fill each step's argv (`[]` = no args) or move a key into "skip". See the commands below.
#    Example entries:
#      "android-bleng-aar": [],
#      "apple-bleng-xcframework": [],
#      "rn-minified-release": [],
#      "android-sequence": ["--device", "<android-serial>", "--output", ".work/android-native-sequence/<ts>"],
#      "ios-sequence": ["--device", "00008110-...", "--output", ".work/ios-native-sequence/<ts>"]
#    Top-level "artifacts" (label -> value) is recorded verbatim (device serials, Peripheral
#    identity). "artifacts_from_files" (label -> repo-relative path) is sha256-hashed after the
#    run; a missing file is recorded as `<missing: path>`. The Android APKs are hashed
#    automatically when present. Example:
#      "artifacts": {"iPhone": "00008110-...", "Peripheral": "jlink:1000000101 v2-a"},
#      "artifacts_from_files": {"iOS main.jsbundle": "tests/.../main.jsbundle"}

# 3. Preview the exact command per step; nothing is run.
pixi run just binding::closed-loop-dry-run .work/freeze-closed-loop.json

# 4. Run it. Fail-closed on any unresolved step; stops at the first failure; writes a summary.
#    Any `skip` makes the verdict `incomplete`, never `passed`.
pixi run just binding::closed-loop-execute .work/freeze-closed-loop.json

# 5. Render the formal report from the summary (and optional artifacts JSON). The runbook shape
#    is produced automatically; fill anything still "Not recorded" before treating it as evidence.
pixi run just binding::closed-loop-report \
  .work/freeze-closed-loop/<ts>/summary.json \
  docs/testing/reports/YYYY-MM/<date>-closed-loop.md \
  <optional artifacts.json>
```

If you prefer to run gates by hand, use the printed commands and the four verdict rules below. A
step that was skipped is **not** a pass.

## Prerequisites (human)

- **Android**: the formal App device (OnePlus PHB110) reachable over `adb`; the SDK from the pixi
  env; the host APK/test APK built by the lane (`formal-host-android-build`).
- **iPhone**: unlocked, display **bright** (a sleeping screen accepts every command and answers none;
  `open_ios_session` refuses a black screen via `require_awake_display` — set Auto-Lock to Never); the signed App from
  `formal-host-ios-device-build` / `formal-host-ios-device-test-build` (uses only signing material
  already on this Mac; the unified in-process file-IPC runner no longer requires an `.xctestrun` UI
  test bundle).
- **Peripheral**: the DK (A or B) running the attested multifunction image, advertising with the
  `persistent` policy the scene sequences declare. Resolve identity from the receipt; do not flash
  or reset to make the run pass.
- **Toolchains**: Xcode and the Android SDK inside the pixi envs; no tool is installed by the run.

## The ordered loop

Offline gates are safe and cheap; the runbook's `closed-loop-offline` recipe runs exactly these:

1. **snapshots** — `pixi run just binding snapshot-check`
2. **freeze-inventory** — `pixi run just binding freeze-inventory-check`
3. **api-docs** — `pixi run python -m unittest -q tools.tests.react_native.test_api_docs`
4. **quickstart** — `pixi run just react-native quickstart-typecheck`

Artifact & packaging gates (precompiled RN binaries + minified dex seam check):

5. `pixi run just ffi android-bleng-build` (Android `dev.blengine:bleng` AAR build & ELF audit)
6. `pixi run just ffi apple-bleng-package` (Apple iOS `BlengFfi` XCFramework build & symbol audit)
7. `pixi run just react-native formal-host-android-minify` (RN host minified release keeps the Java seam)

The cross-platform package scope in `PLAN.md` §1.6 retired standalone native Swift and Kotlin consumer gates on 2026-12-06. RN and Flutter use the shared precompiled binaries.

Device gates (real phone/DK; flags owned by each lane — see the lane docs):

8. `pixi run just rf::sequence rn android <device/output + apk/app-id/activity + --native-cli/--manifest + --authorize-* flags>`
9. `pixi run just rf::sequence rn ios <device/output + app/team/identity + --native-cli/--manifest + --authorize-* flags>`

The closed loop uses the Rust `nrfix` fixture owner (`just rf::sequence` injects
`--fixture-backend native` automatically; `zephyr-v2` and `--reference-only` are retired). Supply
the native runner's required `--device`, `--output`, `--authorize-install`,
`--authorize-fixture-start`, `--native-cli PATH SHA256`, and `--manifest PATH SHA256` flags (plus
iOS `--app`/`--app-tree-sha256`/`--team`/`--identity` or Android
`--apk`/`--apk-sha256`/`--app-id`/`--activity`/`--authorize-bluetooth-permissions`) in the
placeholder above.

Optional Android device checks outside the core closed-loop sequence:
`pixi run just react-native formal-host-android-companion-presence <serial>` and
`pixi run just react-native formal-host-android-engine-reload <serial>`. The former Android Nitro
non-UI lanes (native contract, native notification, multi-link, adapter transition, permission
transition) were retired with the Android Nitro implementation on 2026-12-03, and the legacy
companion association/peer-leaves recipes were retired with them.

Per-lane flags (contract/profile/peer/ring) live in each runner's `--help` and the lane reports
under `docs/testing/reports/` (the 2026-11-26 Android native-lane report is historical).

## What to record

Every conclusion binds to the exact artifacts below (the "same candidate" rule). The runner
fills what it can mechanically: it sha256-hashes the Android APKs when they were built here, and
every `artifacts_from_files` entry; a missing file becomes `<missing: path>`. Use `artifacts`
literals for anything it cannot know (device serials, Peripheral identity), and point
`artifacts_from_files` at the iOS `main.jsbundle`/receipt files so their hashes are recorded
too. Capture the rest in the report, not from memory:

| Item | Where |
|---|---|
| Android App APK sha256, test APK sha256 | `tests/consumers/react-native-bleng/android/app/build/outputs/apk/**` |
| iOS App tree sha256 **and** `main.jsbundle` sha256 | the build output; compare by `main.jsbundle`, not the tree hash (two builds of one source differ) |
| Peripheral image digest, boot nonce, identity (A/B) | the fixture receipt and the physical lease |
| Device serials + OS versions | `adb devices`, `xcrun` |

Evidence roots: `.work/{android,ios}-native-sequence/<timestamp>/`. Each scene writes its own
bundle; verify every bundle offline (`python -m tools.rf.evidence <attempt>`) and require `integrity=passed` and
`cleanup_errors=[]`.

## Verdict rules

- **Same candidate only.** A snapshot pass on one build and a scene pass on another is not a loop.
- **Skip is not pass.** Every device/artifact step above must be run; a missing one means the loop
  is incomplete, not green.
- **Host gate is separate.** Managed scenes are `host_gate=pending`; 17/17 (`--tier gate`) or 18/18
  (`--tier full`) scenes is not a host-gate pass.
- **No stress/soak** is implied by the loop; `recovery-ten` is scene-level repetition.
- Report shape: follow [`2026-11-26-closed-loop.md`](../../testing/reports/2026-11/2026-11-26-closed-loop.md).
