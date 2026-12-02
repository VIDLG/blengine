# Rust Android backend — a standing connect, proven on the phone

Date: 2026-11-30
Scope: `auto_connect` in `platforms/android-rust`, the host handoff channel it needed, and the
fixture mode that makes the proof possible. Device: OnePlus PHB110 (`3ac5cc09`), peer: nRF52840 DK A.

## What was needed, and why

`ConnectCommand.auto_connect` is "connect when this peer appears". The platform can do that itself:
Android's `BluetoothDevice.connectGatt(context, autoConnect = true, …)` hands the wait to the
controller, which keeps looking and connects when the peer shows up. So the backend change is one
boolean through the seam — `connectGatt(Context, address, connection, boolean)` — and nothing else.
Before this round the command was refused with a `NotSupported` naming it.

The hard part was **evidence**, not code. A standing connect can only be proven in three host moves,
in this order:

1. the App has seen the peer (so it holds a peripheral id),
2. the peer is **gone** when the link is requested,
3. the peer comes back, and a link appears **without a second tap**.

Steps 1 and 2/3 interleave the phone with the fixture, and the phone cannot write the host
filesystem. That channel did not exist for Android: `handoff` steps relied on
`BLENG_SCENE_COORDINATION`, an environment variable only a desktop launch can set.

## What was built

| Piece | Owns |
|---|---|
| `BleHubSeam.connectGatt(Context, address, connection, autoConnect)` | passes the flag straight to the framework; the state change can arrive much later than the call |
| `scene.rs` handoff channel | when the launch names no coordination directory, the request goes to `<receipt dir>/handoff`; an action that the fixture must *perform* (`peer-withdrawn`, `peer-returned`) is waited for until `<action>-applied` appears, so a plan never races the radio |
| `HANDOFFS` table | one closed vocabulary with a per-action flag: a marker the fixture only consumes needs no ack, a fact the plan must observe does |
| `tools/tauri_mobile/android_scene.py --handoff` | carries each request from the app's sandbox to the fixture's directory and writes the ack back (the ack must be one `run-as … sh -c` command; splitting it let the phone's shell perform the redirect as the wrong user and the ack silently vanished) |
| fixture mode `auto-connect` | waits for `peer-withdrawn` → `stop_advertising()`, then `peer-returned` → re-advertise, acknowledging each |
| `just tauri::android-auto-connect` | starts the fixture in that mode, waits for it to report ready, runs the plan with `--handoff` |

## The run

```
pixi run just tauri::android-auto-connect
android_bootstrap=installed adapter=powered_on scene=passed backend=android-rust device=3ac5cc09
  wait   phase=connected
  wait   adapter-state=powered_on
  tap    Scan 5s                 -> 11 advertisements, including BleHubMultiRfV2DK
  handoff peer-withdrawn         -> acknowledged
  tap    auto-connect            -> the standing request is on
  tap    Connect                 -> no row appears (nothing is advertising)
  wait   connection count 0
  handoff peer-returned          -> acknowledged
  wait   connection contains "connection"   -> "connection 2"
  read   log-line                -> "scan started: session 1 / connected: 2"
  tap    Disconnect              -> connection count 0
```

The middle pair is the proof: the link was requested while the peer was not advertising, the surface
showed no link, and the link appeared only after the fixture came back — with no further interaction
from the plan.

## What this does not establish

- **A link that survives a drop.** This backend (like the Kotlin one) treats `STATE_DISCONNECTED` as
  a link's terminal, so the platform's own reconnect after a drop is a *new* request, not the same
  link. The scene proves the standing request; it does not claim link continuity.
- Anything about **companion association** (`CompanionDeviceManager` opens a system chooser, which is
  a human tap) or about the advertisement's **service-data** sections.
- The handoff channel is new: it is exercised only by this one scene so far, and only on Android.
  The desktop lane keeps using `BLENG_SCENE_COORDINATION` unchanged.
