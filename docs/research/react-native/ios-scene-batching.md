# iOS scene batching: one App session per sequence

> Historical measurements and XCTest proposal. The [current mobile runner](../../testing/mobile-scene-lanes.md) batches standard scenes through in-process file IPC. The [iOS Settings experiments](../../testing/apple.md) use a separate, explicitly authorized XCTest runner.

Status: **Stage A landed and device-verified 2026-12-04** — one App install/launch/boot and one
phone lease per sequence, one XCTest attach per scene. Measured: 1 143.4 s instead of 1 505.6 s
(22/22). Stage B (one XCTest invocation for the whole batch) is still design. Evidence, the
shared-process rules and the defects the gate found:
[the report](../../testing/reports/2026-12/2026-12-04-ios-scene-batching.md).

## The measurement that motivates it

One 22-scene sequence is ~1 506 s. Per scene, the fixed part is a device round-trip floor:

| Step | Cost | Why it exists |
| --- | --- | --- |
| `01-before-install` apps + processes inventories | 2.0 s | refuse a copy this run did not start |
| `devicectl install` | 3.55 s | the App this scene runs is the frozen tree |
| `03-before-launch` apps + processes inventories | 2.0 s | the platform can restore the App between install and launch |
| `devicectl launch` | 1.0 s | a fresh native boot, pinned by run id |
| identity challenge (Darwin + files) | ~1.5 s | a live native boot, not just a PID |
| screen-awake check | 2.0 s | a sleeping phone accepts every command and answers none |
| XCTest attach + App cold start | ~4 s | one `test-without-building` per plan |
| `finalize` (inventory + terminate) | 2.0 s | the App this scene launched is gone afterwards |

Everything except the plan itself is paid **22 times**. A batch pays it once.

## Feasibility evidence (2026-12-04, lab iPhone)

Proven before writing any batching code, because everything else depends on it: after a normal
`devices-kinds` scene the producer leaves the App running (the default keeps it as evidence), and a
second `xcodebuild test-without-building` invocation attached to that **same process**
(`launch: false`) and re-ran the same 24-step plan — `status: passed`, `xcodebuild_returncode: 0`.

So one App process serves sequential plan executions, and XCTest attach does not require a fresh
launch. What blocks batching is only the identity split below, not the App or XCTest. The probe used
the plan the first run had already published
(`.work/ios-native-sequence/20261204-derived-args/devices-kinds/*/driver/plan.json`); no code from
this design is in the tree yet.

## Identity model (the reason this is not a small change)

Today one value is three identities at once:

- `run_ios_scan` calls `fixture_session.prepare_session(..., session_id=run_id)`;
- `IosCandidateOwner(run_id=run_id, ...)`;
- `IosRadioLease(device, run_id, ...)`.

`run_prepared_scene` then requires `candidate.require_scan_handoff(run_id=plan.session_id, ...)`,
where `IosCandidateOwner` enforces `run_id == self._run_id` and a one-shot `_binding_attempted`.
The id is written into every receipt, manifest and bundle.

Batching splits it in two, and that split is the whole change:

| Level | Owns | Lifetime |
| --- | --- | --- |
| **session** (`session_id`) | phone lease, App install, App launch, native identity (boot id), screen-awake check, one XCTest invocation | one sequence run |
| **scene** (`run_id`) | fixture session (coordination handshake is consumed once per session, so scenes cannot share one), plan execution, evidence root, bundle, verdict | one scene |

Rules that keep it honest:

1. A scene's receipt records **both** ids (`session_id`, `run_id`), and the manifest names the
   session it ran under. A bundle is still self-contained.
2. The fixture session id stays per scene; it is what a peer-side receipt can be correlated with.
3. The phone lease journal moves from per scene to per session, and its receipt lists the scenes
   it covered. It still proves: one owner, one boot, released once.
4. Failure semantics do not change: the first failed scene stops the batch, remaining scenes are
   `skipped`, and the session is torn down with the same bounded cleanup.

## Driver protocol

One `xcodebuild test-without-building` per session, with a plan queue the host feeds:

```
<session>/plans/000.json      # host writes; the driver polls
<session>/plans/000.done      # driver writes {"verdict": "passed"|"failed", ...}
<session>/plans/stop          # host writes to end the loop after a failure
```

- The driver (`BlengSceneDriverUITests`) gains `BLEHUB_SCENE_PLANS=<dir>`: when set, it loops
  `000, 001, …`, runs each plan through the existing step interpreter, attaches a receipt named
  `ios-scene-driver-receipt-<index>`, writes `<index>.done`, and stops on the first failure (or on
  `stop`).
- The host must be free between plans to re-open the fixture session (per-scene coordination mode
  and the consumed `notification` handshake), which is what the queue makes possible.
- `ios_sdk` gains a batched runner: start `xcodebuild` once (bounded), service the queue, wait for
  the process, export attachments once, and map `…-receipt-<index>` back to scene `index`.

## Module changes

| Module | Change |
| --- | --- |
| `tests/consumers/react-native-bleng/ios/BleHubBlengHostUITests/BlengSceneDriverUITests.swift` | plan-queue loop + per-index attachments; the single-plan entry stays for the standalone driver |
| `tools/platform/ios/sdk.py` | `run_scene_batch`: one `xcodebuild`, queue service, attachment export + index mapping |
| `tools/rf/runner.py` | `run_prepared_scene` accepts a session-owned candidate/phone: no per-scene finalize, no per-scene handoff equality, identity recorded as `(session_id, run_id)` |
| `tools/platform/ios/candidate.py` | `IosCandidateOwner` represents a **session**: bind once, `require_session_handoff(scene_run_id)` instead of the equality; receipts name the session |
| `tools/rf/ios_runner.py` | split into `open_ios_session(...)` / `run_ios_scan(session=...)` / `close_ios_session(...)`; the single-scene entry is a session of one |
| `tools/rf/sequence.py` | the sequence asks the platform for a batch producer instead of one producer per scene; progress stays one line per scene |
| `tools/rf/cli.py` | binds the batch producer (`python -m tools.rf sequence --surface rn --platform ios`); `--only` still selects a subset |

## Expected payoff

Measured on the lab iPhone (2026-12-04): **1 143.4 s instead of 1 505.6 s**, i.e. 362 s (24 %)
removed by paying install (3.55 s), launch (1 s), identity (~1.5 s), the screen check (2 s, once)
and finalize (2 s) once per sequence instead of once per scene.
- The plan work (the evidence) is untouched. XCTest attach remains per scene until Stage B, and
  the input reset below removed the clear-and-retype cost from every `setText` that was already
  at its declared value.

## Shared-process rules (device facts, not assumptions)

One App process means scene *N+1* sees scene *N*'s UI state. Three rules make that honest; all
were found by device runs:

1. A scene's pre-start state is `idle` on a fresh launch and `closed` after the previous scene's
   `close-session`; both mean "no run in progress" (`_no_session`), and `started` is refused.
2. Starting a session resets the declared inputs (service filter, observation budget, GATT
   target, write payload), so no scene can inherit the previous scene's request.
3. `setText` states the value it wants, skips the edit when the field already holds it, and
   retries a dropped keystroke within the step budget. Typing is transport; the exact final
   value is still verified.

## The bundle verifier is the second hard gate

A scene that borrowed the session records `session_id` + `phone_status=borrowed` and one
`phone.borrowed` (never `phone.finish`), and carries no candidate/journal of its own. Because a
scene bundle alone would then claim an App nobody installed, `verify_scan_bundle` requires the
session directory whenever a bundle names a session, and `verify_ios_session` proves the one release. Both are in `tools/rf/evidence.py`; neither is a flag.

## Progress

- **Gate 0 (landed 2026-12-04).** `IosCandidateOwner` accepts an optional `session_id`: a one-scene
  owner still admits only its own run id, while a session owner admits each scene's canonical run id
  (so its bundle can record `session_id` and `run_id` separately).
- **Stage A (landed 2026-12-04).** `open_ios_session` / `run_ios_scan(session=…)` /
  `close_ios_session`; the sequence opens one session, and the single-scene entry is still a scene
  with no session. A session scene records `session_id`, `phone_status=borrowed`, one
  `phone.borrowed` and no `phone.finish`, and must not carry its own candidate or journal;
  `verify_scan_bundle(bundle, session_root=…)` fails closed without the session, and
  `verify_ios_session` proves the single release. 2-scene smoke, a 6-scene subset and the full
  22/22 all passed on the lab iPhone; 1 143.4 s vs 1 505.6 s.
- **Next.** Stage B: the plan queue and one `xcodebuild` invocation for the batch, plus a
  documented recovery for a failed scene that leaves an iOS background-central link (the fixture
  refuses an unowned peer; the report records the explicit recovery).

## Gates

**Stage A — session identity, one attach per scene (no driver change).** ✅ 2026-12-04

1. `IosCandidateOwner` gains an optional `session_id`; `require_scan_handoff(run_id=...)` accepts it
   (the single-scene path keeps the current equality), and `bind_native` stays one-shot per session.
2. `run_prepared_scene(..., session_owned=...)`: a session-owned candidate is finalized once
   by the session, never per scene.
3. `tools/rf/ios_runner.py` exposes `open_ios_session()` / `run_ios_scan(session=...)` /
   `close_ios_session()`; the single-scene entry is a sessionless scene.
4. `tools/rf/cli.py` (`formal-host-ios-managed-sequence`) opens one session per sequence and passes it to each producer call.
5. Validated: `devices-kinds` + `write-reject`, a 6-scene subset (scan, notification, background,
   io, descriptor-io, recovery) and the full 22/22; each bundle records `session_id` + `run_id`,
   the session receipt is `released`, and every bundle replays offline with its session.

**Stage B — the plan queue (one XCTest invocation for the batch).**

6. Driver queue + host queue service, 2 scenes: receipts mapped to the right scene, fixture
   coordination still applied per scene.
7. The full 22-scene sequence on the signed phone, compared scene by scene against
   `.work/ios-native-sequence/20261204-final`.
8. Offline: `just verify`, `just test::tools`, `just tauri::gate`.

Do not merge a partially batched lane: the current per-scene identity is what the 22/22 result
proves, and a half-applied session model would make those bundles unreadable.
