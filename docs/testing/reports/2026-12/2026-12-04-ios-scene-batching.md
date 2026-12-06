# iOS scene batching: one App session per sequence (Stage A)

Status: **landed and device-verified 2026-12-04.** Stage A keeps one App install, launch,
native boot and phone lease for a whole managed iOS sequence while every scene keeps its own
fixture session, evidence bundle and verdict. The measured sequence is **1 143.4 s instead of
1 505.6 s (−362.2 s, −24.1 %)** on the signed lab iPhone.

Design: [`docs/research/react-native/ios-scene-batching.md`](../../../research/react-native/ios-scene-batching.md).
The earlier identity analysis it replaces is
[`docs/research/cross-cutting/ios-batch-scene-identity.md`](../../../research/cross-cutting/ios-batch-scene-identity.md).

## Result

| Run | Root | Result |
| --- | --- | --- |
| Baseline, one session per scene | `.work/ios-native-sequence/20261204-final` | 22/22, 1 505.6 s |
| Batch, one session for the sequence | `.work/ios-native-sequence/20261204-batch-full3` | **22/22, 1 143.4 s** |

The batch run's per-scene wall time:

```
scan 24  notification 39  indication 39  background 89  io 40  link-facts 32
disconnect 53  descriptor-io 41  devices-query 26  devices-kinds 19  adopt 28
adopt-platform 28  adapter-control 19  connect-failure 72  auto-connect 39
cancellation 55  write-reject 53  ccc-enable-reject 52  ccc-disable-reject 71
passive-disconnect 46  recovery 76  recovery-ten 201
```

Both runs are the same signed App, the same `multifunction-rf-v2-a` fixture profile, the same
order (`scene_sequence.ORDER`). The batch sequence opened **one** session
(`.work/ios-native-sequence/20261204-batch-full3/session/e2b90a84-…`): one frozen App tree,
one install, one launch, one native identity challenge, one phone lease, and one XCTest attach
per plan.

Offline, every bundle was re-verified against the session it names:

```
22 × verify_scan_bundle(bundle, session_root=<session>)  → status=passed, phone_status=borrowed
    verify_ios_session(<session>, <22 bundles>)          → status=released, scenes=22
```

No bundle carries its own frozen App, candidate receipts or phone journal; those live in the
session, and a bundle that claims one without the other is refused.

## Identity model

| Level | Id | Owns |
| --- | --- | --- |
| session | `session_id` | frozen App tree, `devicectl install`/`launch`, native identity, phone lease, screen-awake check; releases all of it once at close |
| scene | `run_id` | fixture session (its coordination handshake is consumed once, so scenes cannot share one), plan execution, evidence root `<output>/<scene>/<run_id>/`, bundle, verdict |

Every iOS scene result and request now records `session_id` (absent/`None` for a scene that
installed its own copy). A session scene:

- declares `phone_status=borrowed` and one `phone.borrowed` in the inner cleanup order, never
  `phone.finish`;
- must **not** carry its own `candidate.app`, `candidate/` or `phone.json`;
- cites the session's frozen tree, install/launch receipts and native identity challenge, all
  read from `<output>/session/<session_id>/`;
- is verified with its session: `verify_scan_bundle(attempt, session_root=...)` fails closed
  when a session-naming bundle has no session evidence.

The session publishes `session.json` at close (`scope=ios-scene-session`) with the App id, App
tree hash, phone journal path/status and cleanup errors. `verify_ios_session` re-proves:
`status=released`, the phone journal itself `released` with no error, the frozen tree hash, the
candidate finalization (`action=terminate`, `released_retained_app=true`, bound identity when a
scene passed), and that every named scene bundle ran in this session with a borrowed lease.
Both `session_id` and the request field are optional on replay so pre-batching bundles still
verify.

## Shared-process rules the device forced

One App process means scene *N+1* inherits scene *N*'s UI state. Three facts had to be stated
explicitly (all found by device runs, none guessed):

1. **Precondition.** A fresh launch reports `state=idle`; a scene that ended with its own
   `close-session` leaves `closed`. Both mean "no run is in progress", so a scene's pre-start
   read accepts either (`_no_session` in `scene_native.py`). `started` is still refused.
2. **Declared inputs reset per session.** A session is a new run, so `reset()` (called when a
   scene starts a new owner) restores the scan service filter, observation budget, GATT target
   and write payload to their defaults. A batched scene can then never inherit the previous
   scene's declared request — and its `setText` steps start from a known value.
3. **Typing is transport, not a fact.** `setText` now skips the edit when the field already
   holds the declared value, and retries a dropped keystroke within the same step budget
   (three attempts, each recorded; the final value is still verified exactly). Measured
   symptoms without this: a controlled React input could not be cleared (`never cleared`), and
   a UUID lost one character (`fd600000-…` → `fd0000-…`). Both were transport faults, never an
   App answer.

## Defects the gate found and fixed

| Symptom | Cause | Fix |
| --- | --- | --- |
| `error: the following arguments are required: --output` | the sequence parser owns `--output`, so the producer parser used by `_open_session` never saw it | `_open_session` restates it |
| `explicit 10-character signing team required` | `open_ios_session` validated the producer inputs with empty team/identity | the resolved team/identity are passed through |
| `the in-process driver needs an explicit absolute .xctestrun` | the session validated a driver input it never uses | `validate_ios_scan_inputs(require_xctestrun=False)` for the session |
| `binding requires a finite non-extending deadline` | a scene's later budget was compared with the session's | a session keeps its own window; scenes never narrow or extend it |
| `a session-scoped scene requires its session evidence` on a scene that passed | `_facts` re-wrapped an already-computed session tuple; the publish-time replay call had no session root | `_facts` takes `session_root`; `_verify` receives it |
| `App already running; refusing takeover` | the sequence opened its session without the release rule it applies to every scene | the session is opened with `release_always(arguments)` |

## Lab-state consequence (not a product claim)

When a scene fails **while a link is up**, the session terminates that App, and iOS keeps the
background-central link (`bluetooth-central` + restoration) long enough that the next fixture
session refuses to start (`fixture startup refuses an unowned connected peer`, peer address in
the firmware's LIMITS). This happened once during this work (the `io` scene failed on text
entry). Recovery is explicit and recorded, exactly like a stale lease:

1. terminate the App the killed run launched (its pid is in the session's
   `candidate/04-launch.json`);
2. archive the held lease with
   `python -m tools.react_native.ios_radio_lease archive-observation <udid> --journal … --journal-sha256 … --owner-sha256 … --output … --authorize-archive`;
3. drop the stale link from the fixture side (GAP `disconnect` at the address LIMITS reports)
   and wait until `peer_present=false`.

To avoid it, stop an interrupted sequence's App and lease before starting another one; a
sequence that stopped between scenes (no link up) leaves no peer.

## Gates

- `pixi run just fmt`, `pixi run just lint` — green.
- `pixi run just react-native tools-test` — 1 092 passed, 21 skipped, 3 545 subtests.
- `tests/consumers/react-native-bleng`: `npm test` — 242 passed (includes the new "a new
  session starts from the declared input defaults" test).
- `pixi run just verify` — green (832 Rust tests, API snapshots, freeze inventory, packages).
- `pixi run just apple test-tools`, `pixi run just tauri gate` — green.
- Device: `pixi run just react-native formal-host-ios-sequence` (or
  `pixi run python -m tools.react_native.ios_scene_sequence`) → `scene_sequence=passed`,
  `session=released scenes=22`, offline replay as above.

## Explicitly not proven

- **Stage B** (one `xcodebuild test-without-building` invocation for the whole batch, a plan
  queue between host and driver) is not implemented: this run still attaches once per scene
  (~4 s/scene remains on the table). The design and protocol are in the research doc.
- Real background **restoration relaunch** (`willRestoreState`) remains unverified: only a
  system-initiated launch delivers it. The link persistence after termination above is a
  symptom of that mechanism, not a proof of it.
- A failed scene that leaves a link is not auto-recovered; the recovery above is a recorded
  human/agent step, on purpose (never drop a peer the fixture cannot attribute).
