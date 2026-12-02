# Rust Android backend — the whole React Native managed sequence passes

Date: 2026-11-30. Candidate: the worktree after the workbench's Kotlin retirement and the RN
package's move to `Supervisor.nativeAndroid`.

Scope: `platforms/android-rust` (crate `blehub-android`) and the shared fixture diagnostic in
`tests/peripherals/nrf52840/direct_fixture.py`. Device: OnePlus PHB110 (`3ac5cc09`), peer:
nRF52840 DK A (`jlink:1050252028`) running the multifunction fixture image `nrf-multifunction-rf-v2-a`.
This is real-RF evidence for **all 22** managed scenes in one run, the first time the RN lane has
driven them against the Rust owner.

## Result

```
scene_sequence=passed scenes=scan,notification,indication,background,io,link-facts,disconnect,
descriptor-io,devices-query,devices-kinds,adopt,adopt-platform,adapter-control,connect-failure,
auto-connect,cancellation,write-reject,ccc-enable-reject,ccc-disable-reject,passive-disconnect,
recovery,recovery-ten
app    dev.blengine.reactnative.host  sha256 40891f964d554bfec771d5092d6cf18c4913e713322e11b470ca6901c3580998
test   app-debug-androidTest.apk      sha256 8f7a786572bfb7bde0f3672058c54f3a2bf2fd9999f4a21278d0b0dc0dfd9f23
root   .work/rn-managed/sequence-20261130-d
```

Two back-to-back runs before it stopped at `cancellation` (`.work/rn-managed/sequence-20261130-b`,
15 scenes) and at `write-reject` (`.work/rn-managed/sequence-20261130-c`, 16 scenes). Each stopping
point was a real backend defect, not a flake, and both are fixed below.

## Defect 1 — cancel answered `NotInFlight`, so the queued read was never withdrawn

`cancellation` waits for `gattRead=cancelled; gattReads=1` after cancelling the second of two reads,
the first of which the peer is holding. The backend answered every cancel with
`CancelOutcome::NotInFlight`:

```
gattRead=done; gattReads=0; gattReadTotal=2; failure=android/14
```

With the cancel refused, the queued read stayed behind the held one until the fixture's own 20 s
hold cap expired; the peer then answered the expired read with ATT `0x0e`, which settled the first
read and let the second start, and that one failed too. The App reported the two terminals it
actually saw.

The fix puts the decision in the lane module it belongs to, `gatt::cancel_queued`:

| Command state | Answer | Terminal |
|---|---|---|
| queued, never dispatched | `Requested` | `CommandCompleted` with `BleErrorCategory::Cancelled` |
| at the framework (`active`), a pending connect, or a discovery | `NotCancellable` | none — the callback is the only terminal |
| nowhere | `NotInFlight` | none |

Withdrawing a queued operation is purely local: no native call is outstanding, so nothing downstream
can still answer for it. Three host tests pin the three answers, and the shape mirrors the Apple Rust
backend, which had the same rule already.

## Defect 2 — every acknowledged write went out as a Write Command

`write-reject` arms the fixture for one `RESPONSE_WRITE` and expects the App's write to be parked.
Instead the peer retired the ticket and dropped the link:

```
armed response_write left ARMED without a held request: phase=RETIRED
outcome=PROTOCOL_FAILURE infrastructure=CONFLICTING_TRAFFIC opcode=0x00 observed= before=00
expected=37 expected_before=00
```

The firmware's `att_fault_recv` raises `CONFLICTING_TRAFFIC` on an armed handle for exactly three
opcodes besides the expected `WRITE_REQ`: `WRITE_CMD`, `SIGNED_WRITE_CMD` and `PREPARE_WRITE_REQ`;
with no capture yet (`opcode=0x00`, empty `observed`) the last two are impossible for a one-byte
write, so the phone sent a **Write Command**. The phone's own stack agreed: the write log line had
no `Starting ATT response timer` beside it, unlike the reads in the same run.

The cause was a mirrored constant. `BleHubSeam.writeCharacteristic` took an `int` write type and the
Rust bridge passed `1` for "default" and `2` for "no response". Android's values are the other way
round — `BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE = 0x01`,
`WRITE_TYPE_DEFAULT = 0x02` (both pinned in `docs/platform-api-reference/android/`) — so every
`WithResponse` write was dispatched as a Write Command.

The seam now takes `boolean withoutResponse` and picks the framework's own named constant itself, so
the framework's values are not restated in Rust at all; the JNI signature became `(JI[BZ)Z`.

This is what made the scene sequence worth running: `io` **passed** while the backend was still
wrong, because a Write Command is stored by the peer just the same — its receipt (`wrote 1 bytes
(withResponse)`, read-back `37`) reports the App's intent and the peer's store, neither of which
distinguishes the ATT opcode. Only a peer that decides the answer can.

After the fix, `write-reject` reports the whole peer-decided cycle: `write:held`, `write:rejected`,
`value:unchanged`, `write:recovered`, `value:stored`.

## Defect 3 (diagnostic) — a retired ticket said nothing

`DirectFixture.require_hold_held` reported only `phase` and `outcome`, which left the three early
exits from ARMED (conflicting traffic, a changed precondition, an expired arm) indistinguishable.
It now carries the firmware's own evidence — `infrastructure`, `request_opcode`, `observed`,
`before`, and the arm's `expected` / `expected_before` — which is what identified the Write Command
above instead of a guess.

## Consequences — the Kotlin backend is gone

With the sequence green the last consumer of `platforms/android` had no remaining claim, so the
retirement it had been waiting on landed in the same round:

- `platforms/android` (the Kotlin backend) and `tests/consumers/android/blehub` (its only artifact
  consumer) are deleted, together with `tools/android/native_hil.py` and the `android-backend-*` /
  `android-native-hil` recipes.
- The Maven package line is **one** repository and **one** coordinate: `dev.blengine:bleng`
  (`.work/staged/android-bleng-maven`). `android-production` (its fingerprint profile and staged
  repository) went with it; `dist` was re-packed and reads `fresh=5 stale=0`.
- What still proves Android: `ffi::android <serial>` (UniFFI runtime ABI on ART),
  `ffi::android-bleng-build` (+ `ffi::android-bleng <serial>`), and the managed scene lanes
  (`run_bleng_android_scan(s)` for RN, `just tauri android-rust-radio` for the workbench).
- Gates after the sweep: `just lint`, `just fmt`, `just docs-check-mermaid`, `just verify`,
  `just react-native tools-test` (1206 passed), `just tauri gate` — all green.

## What this does not establish

- **iOS RF.** The same sequence on a signed iPhone still needs the phone in hand; the Rust Apple
  backend has macOS RF evidence and an iOS simulator assembly proof only.
- **Companion association** (`beginAssociateCompanion(..., chooser)` device flavour) still needs the
  system chooser, i.e. a human tap.
- **Advertisement service-data sections** remain unimplemented; no scene consumes them yet.
- The lane still has no `platforms/android` counterpart on iOS/wear: this report covers Android only.
- `host_gate=pending` in every bundle is the daemon-lane gate the RN scene lane never runs; it is not
  a claim about the desktop carrier.
