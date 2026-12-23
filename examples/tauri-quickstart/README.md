# `examples/tauri-quickstart` — the BLEngine quickstart app

[English](README.md) · [简体中文](README.zh-CN.md)

The smallest Tauri app that uses [`integrations/tauri-plugin-bleng`](../../integrations/tauri-plugin-bleng/README.md):
one window, one in-process BLE owner, and its **own** small front end in `ui/` (scan, connect,
disconnect — nothing else). The JS surface it calls is documented in
[`integrations/tauri-plugin-bleng/API.md`](../../integrations/tauri-plugin-bleng/API.md).

It is a **quickstart**, not the test host:

| Directory | Role |
|---|---|
| `examples/tauri-quickstart` (this) | usage quickstart: a window you can open and click |
| `examples/tauri-quickstart/ui` | its front end: React + Astryx over the guest package, small enough to read |
| [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.md) | automated workbench: scene executor, pinned surface, the mobile shells and the scene plans |
| [`integrations/tauri-plugin-bleng`](../../integrations/tauri-plugin-bleng/README.md) | the adapter both consume |

The quickstart has no `--scene` flag and embeds no test plans. It builds for desktop **and** for
iOS/Android: `src/main.rs` is the desktop binary and `src/lib.rs` is the mobile library, so the
mobile bootstrap is the same one the workbench uses (the plugin's Android half; the iOS Xcode
wiring). The automated mobile scene lanes stay in
[`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.md) — this sample only
opens its own window.

### The front end

`ui/` is the sample's own Vite project, built with the same stack as the product dashboard
(React 19 + Astryx/StyleX, with **React Compiler** enabled through `@vitejs/plugin-react`'s
`compiler: true`). It is deliberately **dark** (`<Theme mode="dark">`) with a teal hero band, so an
integrator who has both apps open can tell the sample from the workbench at a glance; the workbench
follows the system scheme. Every control is an Astryx component and every rule is StyleX passed
through its `xstyle` prop, so the app carries no hand-written CSS at all; `main.tsx` imports
Astryx's own reset/component/theme CSS directly, and the build moves Astryx's layer-order statement
out of `index.html` (the window CSP allows no inline style) into the emitted stylesheet. It imports
`@blengine/tauri-bleng` (aliased to the source in `integrations/tauri-plugin-bleng/guest-js`, so a
change to the adapter fails this build instead of drifting), calls
`initialize`/`beginScan`/`beginConnect`/`beginDisconnect`, and renders the result. It is **not** the
workbench's dashboard: the pinned machine surface that the scene executor drives lives in
[`frontends/dashboard`](../../frontends/dashboard/README.md) and is embedded only by the daemon and
the workbench.

```sh
pixi run just tauri::quickstart-ui-deps     # once: pnpm install in ui/
pixi run just tauri::quickstart-ui          # build ui/dist and stamp its inputs
```

The Tauri build hook embeds `ui/dist` (`frontendDist`) and stamps it (`tools.desktop.assets stamp
--ui quickstart`), so `tauri::quickstart-ui-stale` can refuse a window whose UI is older than its
sources — the same content rule the dashboard follows.

## Run it

```sh
# 1. Build the window binary (fake backend, or Apple CoreBluetooth backend):
pixi run just tauri::quickstart-build        # builds UI + fake-backend binary
pixi run just tauri::quickstart-apple-build  # builds UI + CoreBluetooth binary (Rust; no staging needed)

# 2. Launch the already-built window:
pixi run just tauri::quickstart-run          # opens the fake-backend binary
pixi run just tauri::quickstart-run apple    # opens the Apple-linked binary
```

`pixi run` exports `CARGO_TARGET_DIR=.work/cargo-target`, so the fake binary is
`.work/cargo-target/debug/bleng-tauri-quickstart`; the Apple-linked build lives in
`.work/cargo-target/quickstart-apple/debug/` (`tauri::quickstart-apple-build`).

The window's CLI is clap's (`bleng-tauri-quickstart --help`): `--backend <BACKEND>` chooses the
backend. `BLENG_DESKTOP_BACKEND` sets the same option through the environment.
`BackendChoice::parse` accepts `apple` (alias `macos`) and `fake` (aliases `in-memory` and
`in_memory`). The selected backend must be linked into the build.

The `tauri build` hook resolves this app's own `ui/` through `git rev-parse --show-toplevel` and
runs it with `pixi run pnpm`, so it works from any directory (Tauri does not run the hook in the app
directory, and a non-pixi `PATH` has no `pnpm`), and it then records the build's input fingerprint
(`tools.desktop.assets stamp --ui quickstart`) so a bundle cannot embed a UI older than its sources.
There is no `devUrl`/`beforeDevCommand`: `build.rs` refuses a build without `custom-protocol`, so
this app has no Tauri dev server.

| Build | Default backend | Override |
|---|---|---|
| `cargo build` (no features) | `fake` — no radio, not RF evidence | `--backend apple` or `BLENG_DESKTOP_BACKEND=apple` |
| `--features apple-backend` | `apple` — the Rust CoreBluetooth backend (`backends/apple`) | `--backend fake` or `BLENG_DESKTOP_BACKEND=fake` |

An unknown backend name (flag or environment) is a clap usage error: exit `2`, never a silent
fallback. On desktop the app is also single-instance (`tauri-plugin-single-instance`, registered
first): a second launch focuses the first window instead of assembling a second owner on the same
radio.

## Mobile

`src/lib.rs` carries the `#[cfg_attr(mobile, tauri::mobile_entry_point)]` entry, and the crate is a
mobile library too (`[lib] crate-type = ["staticlib", "cdylib", "rlib"]`). The project directories
are generated by the Tauri CLI — a human step, exactly as in the workbench:

```sh
cd examples/tauri-quickstart
cargo tauri ios init         # then: cargo tauri ios build
cargo tauri android init     # then: cargo tauri android build
```

What each platform assembles:

| Platform | Backend | Why |
|---|---|---|
| Desktop | `--backend` / `BLENG_DESKTOP_BACKEND`, defaulting to `apple` when linked, else `fake` | the process can select a linked backend |
| Android | `init(BackendChoice::Android)` | shared setup registers the Kotlin half before the host constructs the backend |
| iOS with `--features apple-backend` | the Rust Apple backend, built during setup | `backends/apple` creates the central in this process |
| iOS without it | the in-memory `fake` (never touches a radio) | a simulator has no `bluetoothd` |

Compile coverage without a device: `pixi run just tauri::quickstart-mobile-check
aarch64-apple-ios` (and `aarch64-linux-android`). That checks the library only; a phone, a signing
identity and the generated project remain human steps, and a simulator pass is not RF evidence.

## Logging

Everything below the app only emits `tracing` records — the plugin, `backends/apple` and
the `crates/*` libraries install no subscriber, because a library must not choose where logs go.
This app is the process, so the shared entry installs the sink where each platform can show it:

| Platform | Sink |
|---|---|
| Desktop | stderr (`RUST_LOG` sets the level) |
| Android | logcat (`tracing-android`; a native process has no usable stderr) |
| iOS | stderr, which Tauri's `log_stdout` forwards to the console for both streams |

```sh
RUST_LOG=debug pixi run just tauri::quickstart-run     # per-target levels
RUST_LOG=bleng=trace,tauri_plugin_bleng=trace pixi run just tauri::quickstart-run
```

`eprintln!` is reserved for CLI output (usage errors) and the plugin's verbatim `bleng: `
development-receipt lines — those are data a host tool greps, not log records.

## What the quickstart shows

The adapter is the whole BLE surface: on desktop and iOS the plugin assembles one host in
`setup`, and on Android it ships the platform half and assembles the Rust Android backend there.
The JS side calls the typed commands (`initialize`, `beginScan` → `waitUntilStarted` →
`nextEvent`, `beginConnect` → `wait`, `beginSubscription` → `waitUntilEnabled` → `nextEvent`, …)
through `@blengine/tauri-bleng`. Every stream is a bounded cursor the page pulls — there are no
event topics. The sample's own `ui/` imports that surface from source (`@blengine/tauri-bleng` is
aliased to `guest-js`), so the app adds no BLE code of its own.

Releasing the owner is explicit: on `RunEvent::Exit` the app calls
`tauri_plugin_bleng::shutdown`, which reports the resource snapshot (or the failure) instead of
letting a closed window hide it.

## Files

| Path | Role |
|---|---|
| `src/lib.rs` | the shared app: logging, backend selection, plugin registration, the single-instance guard and the exit-time release; the mobile entry point |
| `src/main.rs` | the desktop binary: the clap surface (`--backend`, `--help`, `--version`) |
| `ui/` | the window's own front end (React + Astryx + React Compiler); Vite project, aliased to `guest-js` |
| `tauri.conf.json` | window, `frontendDist` (`ui/dist`), CSP, bundle |
| `capabilities/default.json` | grants `bleng:default` (the plugin's whole typed command surface) to the `main` window |
| `build.rs` | `tauri_build::build()`, the `custom-protocol` refusal |
| `icons/icon.png` | window icon; generated by `tools/desktop/icon.py --check` |
| `Info.plist` / `Entitlements.plist` | Bluetooth usage strings; sandbox entitlement (inert until the sandbox is on) |

The bundle configuration of both apps is checked offline by `tauri::bundle-check`
(`tools/desktop/bundle.py`); `tauri::quickstart-bundle` builds the unsigned `.app` and is an
optional human step, never a gate.
