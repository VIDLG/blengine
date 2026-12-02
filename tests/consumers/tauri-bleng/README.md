# Tauri BLEngine consumer (the workbench)

This directory is both the downstream consumer and the **workbench app** for
[`integrations/tauri-plugin-bleng`](../../../integrations/tauri-plugin-bleng/README.md):
one Tauri crate that serves macOS, iOS and Android, driven by declarative scene plans
instead of clicks. It is the Tauri counterpart of
[`react-native-bleng/`](../react-native-bleng/README.md).

It is **self-contained**: its own `Cargo.toml`/`tauri.conf.json`, mobile shells and icons live
here. It consumes **packages only** — `crates/`, `integrations/`, and
the shared React/Astryx front end in `frontends/dashboard` — never `examples/`, and it reads the
lane-neutral scene plans from [`tests/scenes/`](../../scenes/README.md) rather than keeping a
copy. The usage demo lives separately in [`examples/tauri-quickstart`](../../../examples/tauri-quickstart/README.md).

Its Android platform half is **not here**: it ships in the plugin
(`integrations/tauri-plugin-bleng/android/`) and `tauri-build` wires it into the generated project,
so this crate is an ordinary consumer with no Kotlin source and no Gradle patch.

| Path | Role |
|---|---|
| `Cargo.toml`, `src/` | the app crate (`bleng-tauri`, lib `bleng_tauri_lib`, desktop bin `bleng-desktop-window`) |
| `src/scene.rs` | the host-owned scene executor over the webview's `data-testid` surface |
| `tauri.conf.json`, `capabilities/`, `Info.plist`, `Entitlements.plist`, `icons/` | the app shell (desktop identifier `dev.blengine.workbench`) |
| `gen/apple`, `gen/android` | generated, git-ignored platform projects; recreated by `init`, with the Android plugin module wired in by `tauri-build` |
| [`tests/scenes/`](../../scenes/README.md) | the shared plans this executor runs; not owned by this directory |
| [`APP.md`](APP.md) | the detailed build/run/mobile guide and the measured behaviour |

## Boundary: the workbench drives a sample host

The native consumers under [`../android`](../android/) and [`../apple`](../apple/) resolve
**staged production artifacts**. This lane cannot: no `tauri-plugin-bleng` package is
published, and the plugin is a Rust crate consumed by path. So:

- the workbench is the system under test, driven over its real command surface
  (the adapter's typed commands and its pull cursors), not through `crates/` internals;
- a plan is owned here; the crate accepts `--scene <plan.json>` and embeds none;
- when a Tauri plugin artifact is published this lane must switch to it. The demo must then
  stay a demo — never a second build of the plugin.

## One plan, three carriers

| Carrier | Entry | Backend | Plan execution |
|---|---|---|---|
| macOS window | `bleng-desktop-window --scene <plan>` (`tauri::scene`) | `fake` (no radio) or `apple-rust` (production Rust CoreBluetooth backend) | yes |
| Android app | `tauri::android-scene <plan>` | the app's own Rust backend (`platforms/android-rust`), installed by the plugin's Android half | yes (plan pushed into the app's files dir) |
| iOS app | `tauri::ios-scene <plan>` (in-memory backend) / `tauri::ios-bootstrap` (Apple owner) | the app's own process; a simulator has no Bluetooth, so scene plans run against the in-memory backend | yes (in-memory); the Apple owner is proven by the bootstrap receipt, not by a plan |

A plan is a declarative list of steps over the App's pinned `data-testid` surface (`phase`,
`adapter-state`, `advertisement`, `characteristic`, `log-line`, …). It never scrolls, never
guesses coordinates and never reads a platform accessibility tree. A fact the App does not
publish is a missing pin in the App, not a driver trick.

The first steps of a plan are carrier-scoped on purpose (`host-platform = test` for the fake,
`host-platform = apple` for the macOS radio lane, `adapter-state = powered_on` for the mobile
lanes), so a plan cannot silently pass on the wrong carrier.

## Scene inventory

Fake backend — no radio, no permission prompt, no human click (`tauri::scenes` on macOS,
`tauri::ios-scene <plan>` on the iOS simulator). 21 plans, each run one launch:

`scan`, `scan-filter`, `cancel-connect`, `connect-failure`, `gatt`, `io`, `io-hex`, `notify`,
`descriptor`, `link-facts`, `bonds`, `adapter`, `devices-query`, `devices-kinds`, `adopt`,
`adopt-platform`, `auto-connect`, `disconnect`, `passive-disconnect`, `recovery`, `recovery-ten`.

The same plans run against the daemon over WebSocket
([`tests/consumers/desktop`](../desktop/README.md)), so a plan that passes proves both carriers
agree. What the plans cover is what the sample's pinned surface exposes. One adapter capability has
no control there, so no plan can drive it: companion presence (Android-association only, and the
dev fake has no associations). It is covered at the adapter level instead
(`cargo test -p tauri-plugin-bleng`, which exercises every one of the 38 commands, including the
refusals), and it is not RF evidence either way.

macOS production backend against the Mac's own controller (`tauri::scenes-radio`):

`radio-ready`, `radio-scan`.

macOS production backend against a physical nRF52840 fixture (`tauri::scene-radio`,
`tauri::radio-write-reject|commit`):

`radio-connect`, `radio-reconnect`, `radio-gatt`, `radio-io`, `radio-indication`, `radio-write-reject`,
`radio-write-commit`, `radio-two-peers`, `radio-two-links`.

Mobile app against the same fixture (`tauri::android-scene`):

`mobile-radio-scan`, `mobile-radio-notify`, `mobile-radio-descriptor`, `mobile-radio-background`, `mobile-radio-indication`,
`mobile-radio-write-reject`.

## Evidence levels

1. **Software** — the fake backend in the real window, or `tauri::workbench-test` /
   `tauri::plugin-test`. No radio, no permission, not RF evidence.
2. **Real radio** — a plan against the Mac controller or the fixture (`fake` never qualifies).
3. **Mobile radio** — the plan ran inside the installed **Android** app on a physical device,
   the receipt came back from that process, and the fixture's coordination markers agree with
   what the App reported (for notify/background). **iOS scenes** run in-process on a simulator
   against the in-memory backend; that proves the command path, not RF — iOS physical-device
   BLE still needs a signed app and is not covered yet.

`scene=passed` means: this plan's steps completed against the App's reported state within their
timeouts. It is **not** an ABI/package freeze, resource-zero or release exit — those are owned by
`tests/consumers/{android,apple}` and the freeze inventory.

## Checks

```sh
# Offline: dashboard build, workbench build + embedded-asset check, plugin tests/lint,
# demo build, tooling tests and the plan ↔ dashboard guard. No radio, no device.
pixi run just tauri::gate

# Just the plan guard: every plan id/within must be a testid the dashboard declares,
# the demo must own no plans, and the workbench must not nest an app/ directory.
pixi run python -m unittest tools.tests.tauri_mobile.test_scene_plans -q
```

The guard is what keeps a plan honest: rename a control in the dashboard and the plan fails by
name here instead of timing out on a device.

## Running

```sh
# fake, fully automatic, one receipt per scene under .work/desktop-scenes/
pixi run just tauri::scene scan
pixi run just tauri::scenes

# macOS production backend (needs `pixi run just apple prepare`)
pixi run just tauri::scenes-radio

# physical fixture + desktop peer scenes
pixi run just tauri::radio-fixture a
pixi run just tauri::scene-radio radio-gatt

# Android app on the lab phone
pixi run just tauri::android-scene tests/scenes/radio-gatt.json
```

Physical control stays an explicit, caller-owned step: this lane never installs, grants, flashes
or starts a fixture implicitly, and an old receipt is never replayed as a pass.
