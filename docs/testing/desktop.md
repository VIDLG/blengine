# Desktop daemon & Tauri execution guide

[English](desktop.md) · [简体中文](desktop.zh-CN.md)

How to build, run, and verify the desktop CLI/daemon (`apps/bleng-cli`), shared web UI
(`frontends/dashboard`), Tauri 2 plugin (`integrations/tauri-plugin-bleng`), runnable Tauri sample
(`examples/tauri-quickstart`), and automated Tauri workbench (`tests/consumers/tauri-bleng`).

## Components & binary / environment map

```mermaid
flowchart LR
    Plans["tests/scenes/*.json"] --> PW["Playwright Chrome"]
    Plans --> WB["Tauri Workbench"]
    PW -->|"WS + token"| SRV["bleng-desktop serve"]
    WB -->|"Tauri IPC"| PLG["tauri-plugin-bleng"]
    QS["tauri-quickstart"] -->|"Tauri IPC"| PLG
    SRV --> ENG["crates/bleng"]
    PLG --> ENG
```

| Surface | Path | Binary / Identifier | Embedded Frontend |
|---|---|---|---|
| **CLI & Local Daemon** | [`apps/bleng-cli`](../../apps/bleng-cli/README.md) | `bleng-desktop` (`launchd`: `dev.blengine.desktop`) | [`frontends/dashboard`](../../frontends/dashboard/README.md) |
| **Browser Consumer E2E** | [`tests/consumers/desktop`](../../tests/consumers/desktop/README.md) | Playwright Chrome runner | Connects to `bleng-desktop serve` |
| **Tauri 2 Plugin** | [`integrations/tauri-plugin-bleng`](../../integrations/tauri-plugin-bleng/README.md) | `tauri-plugin-bleng` + `@blengine/tauri-bleng` | None (pure adapter) |
| **Tauri Quickstart** | [`examples/tauri-quickstart`](../../examples/tauri-quickstart/README.md) | `bleng-tauri-quickstart` (`dev.blengine.quickstart`) | Own minimal `ui/dist` |
| **Tauri Workbench** | [`tests/consumers/tauri-bleng`](../../tests/consumers/tauri-bleng/README.md) | `bleng-desktop-window` (`dev.blengine.workbench`) | [`frontends/dashboard`](../../frontends/dashboard/README.md) |

- **Release build**: `bleng-desktop-cli` builds one `bleng-desktop` executable. The [macOS arm64 archive](../../apps/bleng-cli/README.md#download-and-run) embeds Dashboard and MCP, without distribution signing, notarization or lab flags. `mcp` and `serve --stdio` use different protocols.
- **Environment variables**: `BLENG_DESKTOP_BACKEND` (`fake` or `apple`; unknown values exit `2`) and
  `BLENG_DESKTOP_SOCKET` (fallback Unix domain socket path for both `serve` and CLI subcommands).
- **Standalone Cargo workspaces**: `integrations/tauri-plugin-bleng`, `examples/tauri-quickstart`, and
  `tests/consumers/tauri-bleng` maintain separate `Cargo.toml` manifests so Tauri dependencies never
  enter the root `Cargo.lock`.
- **Isolated Apple target directories**: `--features apple-backend` builds output to
  `.work/cargo-target/apple` (CLI) and `.work/cargo-target/tauri-apple` (workbench) so ordinary
  feature-less builds never overwrite Apple-linked binaries.

## 1. Daemon, CLI & wire protocol gates (`just desktop::*`)

| Recipe | What it verifies |
|---|---|
| `desktop::check` / `desktop::lint` | Type-checks and runs `clippy -D warnings` across `bleng-wire`, `bleng-server`, and `bleng-desktop`. |
| `desktop::test` | Wire round-trips, multi-client leases, UDS/stdio/HTTP+WS carriers, CSP enforcement (rejects inline `<style>`), scan filter forwarding, independent in-flight `cancel` receipts, single-owner socket refusal, and `bleng-desktop agent install/status/uninstall` `launchd` plist validation (`plutil -lint`). |
| `desktop::check-apple` / `desktop::apple-build` | Compiles `bleng` and `bleng-desktop` with `apple-backend` (`backends/apple`) into `.work/cargo-target/apple`. |

## 2. Shared dashboard & browser E2E gates

Upgrade the daemon, CLI and Dashboard together to internal wire v13. The hello and status frames now identify the backend separately from the platform. Older peers could ignore
`requestId` or miss PHY commands and cancel the wrong connect. Mixed versions must fail at `hello` without downgrade.
This does not change the public BLE ABI. During reconnect, a click before the socket opens must
neither send a connect nor leave a pending attempt after `hello`.

For both daemon and Tauri, resubscribe to the same characteristic in the same GATT session.
Every `notification` must carry `subscription`; a buffered value from the retired subscription
must not overwrite the new value.

A supplied `requestId` on `connect` or `cancel` must be 1–64 UTF-8 bytes. Each connect ID
must be unique among queued and active attempts on the lease, including standing connects
retained across reattachment. The daemon and Tauri reject invalid or duplicate IDs with a
nonfatal `request` error (`invalid_request_id` or `duplicate_request_id`) without echoing
`requestId`, so the original attempt remains pending and cancellable.

Both one-shot and standing connects echo the ID on `connected` or terminal `error`. Send
`{"type":"cancel","operation":"connect","requestId":"a"}` to target only attempt `a`.
A miss returns `notInFlight` without cancelling another attempt. Without an ID, the daemon
keeps the legacy selection: foreground connect first, then the latest standing connect.

The Dashboard tracks each attempt separately over WebSocket and Tauri. `cancelResult` echoes
`requestId`; a cancellation fault uses `error.cancelRequestId`. Neither ends the connect.
Check that cancelling the older of two standing connects leaves the other cancellable, even
if its success arrives before the first attempt's cancellation terminal.

| Recipe | What it verifies |
|---|---|
| `desktop::web-gate` / `desktop::web-stale` | `tsc`, unit tests (reducer, per-connection views, cancel/pending states, monotonic link-end counter, hex parser, protocol fixtures), Vite + React Compiler + Astryx/StyleX build, and content-hashed `ui-build.json` freshness stamp. |
| `desktop::desktop-e2e` | Spawns a real `bleng-desktop serve` (ephemeral loopback port, fragment bearer token, fake backend) and runs **7 carrier/security specs** + all **20 shared scene plans** from `tests/scenes/*.json` in real headless Chrome. |

## 3. Tauri plugin, quickstart & workbench offline gates (`just tauri::*`)

`pixi run just tauri::gate` runs all offline slices below in one command (requiring no radio and no
device):

| Recipe | What it verifies |
|---|---|
| `tauri::assets-stale` / `tauri::icon-check` / `tauri::bundle-check` | Verifies content stamps for both UIs (`frontends/dashboard` and `examples/tauri-quickstart/ui`), deterministic `.png`/`.icns` window icons, and 13 bundle invariants per app (identifier, version, Bluetooth plist strings, non-empty `frontendDist`, strict CSP). |
| `tauri::plugin-check` / `plugin-test` / `plugin-lint` | Compiles `tauri-plugin-bleng` both with and without `dev-fake-backend`, and exercises all 47 commands and ACL permissions under `tauri::test::MockRuntime`. |
| `tauri::workbench-test` / `window-verify` / `quickstart-window-verify` | Verifies single-owner initialization/shutdown guards and asserts both compiled binaries actually embed their `frontendDist` assets (`custom-protocol` active). |
| `tauri::mobile-check <target>` / `quickstart-mobile-check <target>` | Cross-checks the plugin, workbench, and quickstart libraries for `aarch64-apple-ios` and `aarch64-linux-android`. |
| `tauri::scene <name>` / `tauri::scenes` | Runs one or all **20 fake-backend scene plans** (`scan`, `scan-filter`, `cancel-connect`, `connect-failure`, `gatt`, `io`, `io-hex`, `notify`, `descriptor`, `link-facts`, `bonds`, `devices-query`, `devices-kinds`, `adopt`, `adopt-platform`, `auto-connect`, `disconnect`, `passive-disconnect`, `recovery`, `recovery-ten`) in a real macOS GUI window and writes `.work/desktop-scenes/<name>.json` receipts. |
| `tauri::ios-bootstrap` / `tauri::ios-scenes` / `tauri::android-scenes` | Software-only (`fake` backend) execution of the 20 shared plans inside the iOS Simulator or attached Android shell (proves IPC and UI pins, never RF). |
| `binding::api-parity` | Mechanically verifies 1:1 capability and failure-code parity across React Native, Tauri, and Flutter. |

## 4. macOS CoreBluetooth & physical nRF52840 radio gates

Physical radio gates require explicit session authorization. Peer scenes need an exclusive lease on each
[nRF52840 Rust/Embassy `nrfix` board](../../tests/peripherals/nrf52840/README.md) they use (`dk_a` or `dk_b`).

Full macOS CoreBluetooth BLE protocol, fault-injection, subscription, watchdog, recovery, and dual-peer
RF scenarios now run directly in Rust via Layer 1 (`pixi run just rf::rust-apple`, 21 hardware scenes).
The desktop/Tauri Python RF surface is intentionally slimmed down to a thin UI/WebView/WebSocket smoke:

| Recipe | Peer required | What it verifies |
|---|---|---|
| `rf::rust-apple` | 1–2 Rust DKs (`dk_a` / `dk_b`) | **Layer 1 Rust RF (21 live scenes)**: full macOS CoreBluetooth BLE I/O, ATT faults, CCC rejects, notify/indicate, held-read & queued-read cancel, 5 s Apple I/O watchdog retirement, mid-IO disconnect + `AbortFault`, Service Changed rediscovery, LE 2M PHY + large-MTU + `WriteWithoutResponse` flow, standing `auto_connect`, passive disconnect recovery, dual-DK peer loss, `adopt_platform`, dynamic adv/GATT mutation, and burst integrity. |
| `tauri::apple-window-gate` | None | Builds Apple-linked `bleng-desktop-window` into `.work/cargo-target/tauri-apple` and verifies embedded assets. |
| `tauri::scenes-radio` | None (Mac controller only) | Runs `radio-ready` (`powered_on` + authorizations) and `radio-scan` against live macOS CoreBluetooth. |
| `tauri::apple-native-basic-scenes` | 1 Rust DK-A (`--native-cli`, `--native-manifest`, SHA-256 pins) | Thin Tauri WebView RF smoke (`radio-connect`, `radio-gatt`, `radio-io`, `radio-write-commit`) over the single-protocol Rust `nrfix gatt` owner. |
| `desktop::apple-native-basic-scenes` | 1 Rust DK-A (`--native-cli`, `--native-manifest`, SHA-256 pins) | Thin desktop daemon + Playwright browser RF smoke (`radio-connect`, `radio-gatt`, `radio-io`, `radio-write-commit`) over the single-protocol Rust `nrfix gatt` owner. |
| `tauri::bundle-radio-gate` / `bundle-radio-peer-gate` | None / 1 DK | Launches the packaged `.app` bundle via macOS LaunchServices (`open -g -W -n`) to verify bundle-attributed TCC Bluetooth authorization. |

Native smoke runs store their plan, host log, and receipts under `.work/desktop-radio/native-basic-<uuid>/`; missing CLI/manifest pins fail before opening a transport.

For Tauri Android and iOS physical-phone 18-scene RF (`just rf::sequence tauri {android,ios}`), see
[Mobile in-process RF scene lanes](mobile-scene-lanes.md).

## macOS Bluetooth TCC grant attribution

macOS keys Bluetooth consent (`kTCCServiceBluetoothAlways`) to the responsible process identity:

| Launch mode | Who owns the TCC Bluetooth grant | Notes |
|---|---|---|
| Terminal CLI (`just tauri::workbench-run apple`) | The **terminal / IDE app** (e.g. Terminal, iTerm, Zed) | Persists across unsigned binary rebuilds once granted to the terminal. |
| Packaged `.app` (`tauri::bundle-radio-gate`) | The **`.app` bundle ID + code signature** | Requires `NSBluetoothAlwaysUsageDescription` in `Info.plist` (checked by `tauri::bundle-check`). |
| Login daemon (`bleng-desktop agent install --backend apple`) | The **`launchd` job** (`dev.blengine.desktop`) | `agent install` writes the plist and prints `launchctl bootstrap` + `export BLENG_DESKTOP_SOCKET=...` without running `launchctl` implicitly. |

When manually exercising `pixi run just tauri::workbench-run apple`, quitting the window (`⌘Q`) must
emit `bleng: resources at exit: {...}` on `stderr` with every counter at `0`.
