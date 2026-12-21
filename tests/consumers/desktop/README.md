# Desktop consumer: the daemon lane in a real browser

[English](README.md) · [简体中文](README.zh-CN.md)

The desktop lane's **complete** test, aligned with the other UI consumers:

| Consumer | What it is |
|---|---|
| `tests/consumers/react-native-bleng` | the RN App: one formal surface, driven in-process |
| `tests/consumers/tauri-bleng` | the Tauri workbench: scenes over the pinned webview surface |
| **`tests/consumers/desktop`** (this) | the daemon lane: a real browser against a real `bleng-desktop serve` |

It owns no product code. It starts the published CLI, reads the URL the daemon prints (token in
the fragment, ephemeral loopback port), and drives the shared dashboard
([`frontends/dashboard`](../../../frontends/dashboard/README.md)) with Playwright over the
browser carrier — the same frames, the same `data-testid` surface, the same fake peer the other
lanes use.

## Run it

```sh
pixi run just desktop::consumer-deps   # once: pnpm install in this directory
pixi run just desktop::desktop-e2e     # builds bleng-desktop, then playwright test
```

`BLENG_DESKTOP_BIN` overrides the binary; otherwise `.work/cargo-target/debug/bleng-desktop`
(`CARGO_TARGET_DIR` is honoured) is used. `BLENG_DESKTOP_BACKEND` selects the daemon's backend
(default `fake`).

The real-radio plans are a separate, explicit run; they need the Mac's Bluetooth permission and,
for the `radio-gatt` family, the nRF52840 fixture advertising. The native desktop fixture slice uses reviewed Rust `nrfix` owners and pinned manifests/profiles/
snapshots; it does not silently fall back to Python. `tauri::apple-native-basic-scenes` is the native candidate for the basic single-peer scenes; `apple-radio-scenes` remains reference until fresh RF evidence is accepted. The public desktop/Tauri rejection, passive
recovery and two-peer recipes now route to these native owners. Unsupported or missing native inputs
fail before opening a transport; indication and generic notification now have native subscription
owners through the Tauri recipes. The old `radio-fixture` notification mode remains an explicit
reference lane. `tauri::apple-native-peer-loss` now provides the native GAP_DISCONNECT candidate,
but still needs fresh RF evidence; caller-selected ATT error-code lanes remain legacy until their
native semantics are accepted.

```sh
pixi run just desktop::apple-fixture a indication   # arm one DK slot with a coordination mode
pixi run just desktop::apple-scenes "scene radio-indication"
pixi run just peripheral::nrf52840-stop            # close the manual indication session first
pixi run just desktop::apple-faults \
  --native-cli PATH --native-cli-sha256 SHA \
  --native-manifest PATH --native-manifest-sha256 SHA \
  --native-profile PROFILE_BIN --native-snapshot IDLE_SHA \
  # native write + CCC enable/disable rejection
pixi run just desktop::apple-native-recovery \
  --native-cli PATH --native-cli-sha256 SHA \
  --native-manifest PATH --native-manifest-sha256 SHA \
  --native-profile PROFILE_BIN --native-snapshot IDLE_SHA
pixi run just desktop::apple-two-peers \
  --native-cli PATH --native-cli-sha256 SHA \
  --manifest-a PATH --manifest-a-sha256 SHA \
  --manifest-b PATH --manifest-b-sha256 SHA \
  --profile-a PROFILE_A --profile-b PROFILE_B \
  --snapshot-a IDLE_A --snapshot-b IDLE_B
# `apple-peer-loss` remains the explicit reference lane; `tauri::apple-native-peer-loss` is the
# native candidate. `apple-radio-write-reject` remains legacy until its semantics are accepted.
```

## Why here and not in `frontends/dashboard`

The dashboard package must not depend on `examples/` or `tests/consumers/` (see the layering
rules in the repository `AGENTS.md`), and a browser suite that spawns the daemon binary is exactly
such a dependency. The UI package keeps its unit and component tests
(`pixi run just desktop::web-gate`); the end-to-end suite lives with the consumer that runs a real
binary.

## What it proves, and what it does not

- **Proves:** the WebSocket carrier and its token check, the React tree rendering real daemon
  frames, real clicks producing real requests (scan, connect, GATT discovery, cancel), the
  daemon's CSP intact, and the no-token refusal.
- **Does not prove:** RF by default. The default backend is the fake; a radio claim belongs to the
  `BLENG_DESKTOP_SCENES=radio` run (or the macOS Tauri lane / RN device lanes). The native desktop
  rejection command is a separate hardware lane and does not make the default daemon E2E test RF evidence.

## Shared scene plans

The plans live in [`tests/scenes/`](../../scenes/README.md) — lane-neutral data, not a copy owned
here. `e2e/plan.ts` is this lane's driver: it ports the Tauri executor's step semantics verbatim,
selects a plan family with the same prefix rule the other lanes use, and attaches each receipt to
the test. So one plan change is judged by the webview executor, the mobile in-process lanes and this
browser runner at once. The capability *catalog* (`tools/scenes/catalog.py`) records which lanes
implement which capability, so a gap is visible rather than implied.

`BLENG_DESKTOP_SCENES` selects the family:

| Value | Plans | Backend |
|---|---|---|
| `fake` (default) | everything without a `radio-`/`mobile-radio-` prefix | `fake` |
| `radio` | the `radio-` plans | `BLENG_DESKTOP_BACKEND` (a real one; `fake` is refused) |
| `all` | every plan | whichever backend was selected |

A `handoff` step requires `BLENG_RADIO_COORDINATION` to name its directory. The runner publishes each request atomically and waits for `<action>-applied` when the [shared handoff spec](../../scenes/spec/handoffs.json) requires an acknowledgement. For `radio-recovery`, that barrier prevents a second connection before the fixture verifies advertising has resumed.
