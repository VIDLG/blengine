# Freeze closed loop, first pass: the Apple BLeng consumer is stale against the reviewed ABI (2026-11-28)

Candidate evidence for the ABI freeze gate (`docs/research/cross-cutting/abi-freeze-closed-loop-runbook.md`).
This records a **stopped run**: the loop was started, four steps passed, and the fifth found a
real defect. Per the runbook's verdict rules ("same candidate only", "skip is not pass"), the
loop is **not** green.

## What was built first (same candidate)

From this worktree, before any loop step:

- `pixi run just apple prepare` → `.work/staged/apple-production`, `…-bindings`,
  `…-apple-backend-production` staged; component symbols and xcframework slices passed.
- `pixi run just react-native formal-host-android-build` → formal host APKs
  (`app-debug.apk`, `app-debug-androidTest.apk`), autolinking check passed.
- `pixi run just freeze::closed-loop-offline` → **`offline=passed`** (3 + 6 reviewed snapshots,
  freeze inventory fresh, api-docs 6, quickstart typecheck).

## Steps run

| Step | Result |
|---|---|
| `consumer-ios` | **passed** — unsigned iOS + simulator builds of the staged package |
| `consumer-macos` | **passed** — `apple_artifact_consumer=passed`, backend resources retired (`macos-native-non-rf-not-iphone`) |
| `consumer-bleng-macos` | **FAILED** — does not compile |
| `consumer-bleng-ios-unsigned` | **FAILED** — same sources, same errors |

Everything after those was not run: a red consumer step makes the loop incomplete by rule, and
the remaining steps cost ~40 minutes of real-device sequences.

## The defect

`tests/consumers/apple/bleng/macos/Sources/BlengArtifactConsumer/TypedOperations.swift` is
written against the **removed** scan-proxy surface:

```
error: value of type 'Supervisor' has no member 'beginScan'
error: value of type 'SupervisedScan' has no member 'waitUntilStarted'
error: value of type 'SupervisedScan' has no member 'nextEvent'
error: value of type 'SupervisedScan' has no member 'cancelStart'
error: cannot find 'ScanSessionError' in scope
```

The **reviewed snapshot is the authority**, and it says the surface is:

```swift
func beginScanView(context:options:) -> ForeignScanBeginResult      // .scan / .failure
func startResult(timeoutMs:)       async -> ForeignOperationCommandResult
func cancelStartResult()           async -> ForeignOperationCommandResult
func nextObservation(timeoutMs:)   async -> ForeignScanObservation  // advertisement / ended / failure
func observationSnapshot() -> ForeignScanDeliverySnapshot
func beginStopView() -> ForeignScanStopResult
```

`binding snapshot-check` and `binding bleng-snapshot-check` both pass, so this is **not** an ABI
regression: the consumer drifted away from an API the snapshots already froze, and the freeze
loop did exactly what it exists for — find the consumer that no longer matches the reviewed
image. The file was last touched by `d02ac642 test(consumers): organize artifact consumers by
package`; nothing in the desktop work touched it.

## Why the port is not a rename (and was not attempted here)

The consumer is a behavioural test, not a smoke call. It asserts, in order: two queued
advertisements before `started`, duplicate start waits, completed-start cancellation carrying
the command id, observation timeouts releasing the pull, a late advertisement, the stop
operation's double-wait and completed-cancel identity, owner-retirement delivery, and the exact
drained `ForeignScanEventEnvelope` / event sequence. The new failure surface is
`ForeignOperationFailure { domain, code, message }` with a string vocabulary
(`invalid_timeout`, `operation_result_consumed`, `operation_already_completed`, `timeout`,
`cancelled`, `delivery.owner_retired`, …). Most of the port is therefore mechanical
(`session_failure` maps each old variant to one domain + code), but two assertions have no
equivalent in the current ABI:

- The old test asserts a typed `OperationAlreadyCompleted(commandId:)`, i.e. that the failure
  *carries the command identity*; `ForeignOperationFailure` has only code and message.
- The stop half asserts `stop.commandId()` to build the expected platform event
  (`ScanEvent.stopped(reason: .requested(commandId:))`). The reviewed
  `SupervisorScanStopProtocol` exposes **only** `waitResult` and `cancelResult` — no command
  id — so the expected stop event has to be derived from the platform side instead.

Both are decisions about what the consumer should now prove (weaker code-string assertions, or
reading the identity from the backend's recorded stop command). That is why this is a reviewed
change to evidence, not a rename, and why it was not forced through here.

## Repo-side state

- `git status` clean; snapshots untouched and verified.
- `desktop::test` 70, `desktop::web-gate` 21, `desktop::web-e2e` 7, `desktop::scenes` 11 all
  green before this run; `desktop::lint` clean apart from the pre-existing warning.
- Artifacts built for this candidate are under `.work/` and are not evidence until the loop runs
  end to end.

## Next actions, in order

1. Port `TypedOperations.swift`'s scan section to `beginScanView` + `startResult` /
   `cancelStartResult` / `nextObservation` with `ForeignOperationFailure` codes; keep every
   existing assertion that still has a counterpart, and record each re-decided one in a report.
2. Re-run `consumer-bleng-macos` and `consumer-bleng-ios-unsigned`.
3. Run the remaining steps with their declared fixtures (5 Android native lanes, 2 sequences)
   and the iPhone/DK conditions, then `freeze::closed-loop-execute` → `closed-loop-report`.
