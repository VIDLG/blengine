# Tauri iOS scene lane: the same plans, in-process, on a simulator

Date: 2026-11-29. Scope: the Tauri workbench's iOS target gained a host-driven scene lane. No
BLE semantics changed; the new path only assembles an existing backend and runs the existing
executor.

## Problem

Android had a scene lane: the host pushes `bleng-scene.json` into the app and the app runs the
shared executor (`tests/consumers/tauri-bleng/src/scene.rs`). iOS had only the bootstrap receipt:
it proved that `Host::assemble_with` handed a live Apple owner to the deferred plugin, but no
command had crossed the webview on that platform.

Two iOS facts shaped the design:

- there is no adb-style file push; the app's data container is reachable through
  `xcrun simctl get_app_container`, so the host writes the plan there;
- a simulator has no `bluetoothd`, so an Apple-backed scene can only fail. Driving a plan needs
  the in-memory backend (`crates/blehub-fake`), which the desktop fake scenes already use.

## Design

- **Opt-in is the plan's presence, expressed as an environment variable.** `simctl` passes
  `SIMCTL_CHILD_*` into the app, so the launch sets
  `BLENG_SCENE_PLAN=Documents/bleng-scene.json`. A relative name is joined with the app's `HOME`
  inside the app, the same rule the bootstrap receipt uses.
- **Backend selection is explicit, not inferred.** `BLENG_SCENE_BACKEND=fake` installs the
  in-memory backend through the **same** `install_owner` seam (`Host::assemble_with` +
  `deliver_backend`); without it the Apple backend is installed exactly as before. The iOS target
  takes `blehub-fake` as an optional, `dev-fake-backend`-gated dependency.
- **One executor.** `src/scene.rs` is compiled for iOS too; there is no second runner and no
  second plan vocabulary. The receipt is the same JSON the window and Android write
  (`verdict`, per-step records, observations, the resource snapshot from the final `shutdown`).
- **The host never installs a helper or runs a WebDriver server.** `tools/tauri_mobile/ios_scene.py`
  installs the built app idempotently, writes the plan, launches, and polls for the receipt.

## Evidence

iPhone 17 Pro simulator, iOS 26.5, app `dev.bleng.workbench`, built with
`--features apple-backend` (the default `dev-fake-backend` supplies the in-memory backend):

```text
pixi run just tauri::ios-scene scan
  ios_scene=passed plan=scan backend=fake steps=8 device=633606C2-…
```

All eleven fake-backend plans, one launch each — `pixi run just tauri::ios-scenes`. The executor
retires the owner at the end of a plan, so a second scene is a fresh launch:

```text
scan            passed  8 steps
scan-filter     passed 12
cancel-connect  passed 12
gatt            passed  9
io              passed 16
io-hex          passed 14
notify          passed 13
descriptor      passed 21
link-facts      passed 16
bonds           passed 14
adapter         passed  7
```

The Apple path is unchanged and still reports assembly:

```text
pixi run just tauri::ios-bootstrap
  ios_bootstrap=installed adapter=unavailable device=633606C2-… app=dev.bleng.workbench
```

## What this proves, and what it does not

Proves: on iOS, a command crosses the webview, the plugin, the host and a backend inside the app's
own process, and the shared plan vocabulary and executor are platform-neutral. It is a software
gate on the real app, not a harness.

Does not prove: any radio behaviour. The simulator has no Bluetooth and the plan ran against the
in-memory backend. iOS physical-device BLE still needs a signed app (a human step), and no
background/soak claim is made for iOS.
