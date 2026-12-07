# BLEngine

[English](README.md) · [简体中文](README.zh-CN.md)

BLEngine is a Rust-first BLE stack for native, React Native, Tauri and desktop apps: one canonical
contract, one async runtime, pure-Rust platform backends and thin generated bindings. App code talks
in commands, lanes and typed failures, while each backend keeps the callbacks, handles and threading
its OS actually has.

> **Status: pre-release.** The API/ABI is not frozen, nothing is published, and no release gate has
> passed. Build and unit evidence never substitute for radio evidence; each candidate run is recorded
> on its own under [`docs/testing/reports/`](docs/testing/reports/).

## Why another BLE stack

Most BLE libraries put platform callbacks directly in front of the app. Every consumer then carries
the union of every platform's quirks: which thread a callback arrives on, whether a cancelled
operation can still deliver a result, what "connected but not discovered" means, and which failures
are local submission versus remote acknowledgement.

BLEngine decides those questions once across four strict layers:

- **L0 — One contract (`crates/bleng-core`, `crates/bleng-backend-kit`).** Commands, DTOs, events,
  errors, `BackendGate` and `BleBackend` live in `crates/bleng-core` (plus `@blengine/bleng-core`
  shared TypeScript primitives), with shared backend helpers (watchdog, scan predicates, locked
  delivery) in `crates/bleng-backend-kit`. Nothing here owns a runtime, actor or canonical BLE state.
- **L1 — Platform-owned native work (`backends/`).** `backends/apple`, `backends/android` and
  `backends/in-memory` implement `BleBackend` and own native handles, callback correlation,
  serialized GATT I/O and watchdogs. Native submission is not remote delivery, and platform
  cancellation is not rollback.
- **L2 — One runtime & session authority (`crates/bleng`).** A single actor with per-command
  reservations, owner lifecycle, bounded observation lanes, unified failure projection, and
  off-by-default `provider` (`BackendChoice`).
- **L3 — Thin delivery boundaries (`crates/bleng-ffi`, `crates/bleng-wire`, `crates/bleng-server`, `integrations/*`).**
  One foreign FFI image (`bleng-ffi`) powers Kotlin, Swift and React Native (ubrn JSI);
  `bleng-wire` + `bleng-server` power the multi-client daemon; `tauri-plugin-bleng` exposes typed
  Tauri 2 commands directly over `bleng` without going through daemon wire frames.

```mermaid
flowchart TD
    RN["React Native (@blengine/react-native-bleng)"] --> FFI["L3: bleng-ffi (Kotlin / Swift / JSI)"]
    Tauri["Tauri 2 (@blengine/tauri-bleng)"] --> Runtime["L2: bleng (actor, reservations, lanes, provider)"]
    Daemon["CLI / Browser (@blengine/bleng-wire)"] --> Server["L3: bleng-server + bleng-wire"]
    Server --> Runtime
    FFI --> Runtime
    Runtime --> Core["L0: bleng-core + bleng-backend-kit"]
    Core --> Apple["L1: backends/apple (CoreBluetooth)"]
    Core --> Android["L1: backends/android (Framework BLE + BlengSeam)"]
    Core --> Fake["L1: backends/in-memory (dev/test simulator)"]
```

## Repository layout

| Path | Responsibility |
|---|---|
| `crates/bleng-core` | L0 canonical BLE contract, `BackendGate`, `BleBackend` and `@blengine/bleng-core` TS primitives. |
| `crates/bleng-backend-kit` | L0 shared backend utilities: I/O watchdog, scan filter predicates and locked callback delivery. |
| `crates/bleng` | L2 unified async runtime: actor, command reservations, bounded lanes, failure projection and optional `provider`. |
| `crates/bleng-ffi` | L3 shipped foreign FFI image (`bleng_core` + `bleng_ffi`) plus its Android AAR (`android/`) and Apple SwiftPM (`apple/`) packaging descriptors. |
| `crates/bleng-wire`, `crates/bleng-server` | L3 daemon wire protocol (`@blengine/bleng-wire`) and multi-client daemon/leases/carriers. |
| `backends/apple`, `backends/android`, `backends/in-memory` | L1 BLE backends in Rust: CoreBluetooth via `objc2`, Android framework BLE behind `BlengSeam`, and the deterministic in-memory simulator. |
| `testkits/bleng-testkit` | Shared deterministic fake backends and conformance helpers for Rust tests (dev-dep tier enforced by `test_layering.py`). |
| `integrations/react-native-bleng`, `integrations/flutter-bleng`, `integrations/tauri-plugin-bleng` | Framework adapters: the React Native (ubrn JSI) package, the Flutter (`flutter_bleng`, uniffi-dart) plugin, and the Tauri 2 plugin. |
| `frontends/dashboard`, `frontends/scene-contract` | Shared React + Astryx dashboard and the shared TypeScript UI test-ID / run-status scene contract. |
| `examples/desktop/cli`, `examples/tauri-quickstart`, `examples/react-native-bleng-quickstart`, `examples/flutter-bleng-quickstart` | Runnable samples: daemon/CLI, Tauri quickstart, React Native quickstart and Flutter quickstart. Never released. |
| `tests/scenes/`, `tests/consumers/`, `tests/peripherals/` | Language-neutral scene specs (`tests/scenes/spec/`) & Dashboard plans (`tests/scenes/*.json`), self-contained consumers (`react-native-bleng`, `flutter-bleng`, `tauri-bleng`, `desktop`, `packaged`), and nRF52840 firmware/conformance suites. |
| `api-snapshots/` | Reviewed public API shape (`bleng-core-{rust,kotlin,swift}.txt`, `bleng-{rust,kotlin,swift}.txt`). |
| `just/`, `tools/` | Modular Just recipes and acyclic host tooling (`io`, `scenes`, `platform`, `rf`, `packaging`, `abi`, `desktop`). |
| `docs/` | Architecture, research, testing guides and dated reports. |
| `.plan/PLAN.md` | The single approved architecture plan and phase gates. |

## Naming

| Name | What it is |
|---|---|
| `BLEngine` / `blengine` | Product, repository and `@blengine/*` package scope. |
| `bleng-core` / `@blengine/bleng-core` | Canonical BLE contract, `BackendGate` and shared primitives. |
| `bleng-backend-{apple,android,in-memory}` | Platform and simulated `BleBackend` implementations under `backends/`. |
| `bleng` | Unified async runtime, observation lanes and optional backend provider. |
| `bleng-ffi` | Foreign FFI image (`BlengFfi` / `dev.bleng_ffi`). |
| `bleng-wire` / `@blengine/bleng-wire` | Daemon client/server wire protocol. |
| `@blengine/react-native-bleng` | React Native package. |
| `@blengine/tauri-bleng` / `tauri-plugin-bleng` | Tauri 2 guest JS package and Rust plugin. |

## Getting started

The toolchain is owned by [pixi](https://pixi.sh): Rust, Python and `just` come from the lockfile. Pixi
does not install SDKs, Xcode, Android platform tools or vendor debuggers.

```bash
pixi install

pixi run just check     # cargo check --workspace
pixi run just test      # cargo test --workspace
pixi run just lint      # rustfmt, clippy -D warnings, ruff, just --fmt
pixi run just verify    # check + lint + tests + reviewed API snapshot & packaging gates
```

No recipe silently installs a toolchain, accepts a license, flashes firmware, toggles a radio or
closes a foreign app. Signing, keychain access and `sudo` are human-only steps.

### Bindings and packages

```bash
pixi run just binding snapshot-check         # bleng-core + bleng public API snapshots
pixi run just binding freeze-inventory       # regenerate the ABI freeze inventory
pixi run just package::smoke                 # pack npm artifacts into dist/ + run packaged consumer

pixi run just ffi android-bleng-build        # stage the Android AAR (static build only)
pixi run just react-native formal-host-check # RN package typecheck + autolinking
pixi run just react-native api-site          # generate the TypeDoc site
```

`android-bleng-build` never selects, installs on or starts a device. Device and radio work is always a
separate, explicitly leased step.

## Tests and evidence

| Layer | What it proves |
|---|---|
| `cargo test --workspace` | Contract, engine, FFI, daemon, and fake-backend conformance. |
| `cargo test -p bleng-ffi` | The exported UniFFI surface, lifetime retention and capability handles. |
| `tests/consumers/` | A published/staged artifact (or, for Tauri, the workbench) compiles, links and runs in a self-contained host. |
| In-process UI scenes | Unified in-process React Native / Tauri scene runners drive the real App over file IPC (`tools/rf/inproc_driver.py` + `frontends/scene-contract/`) and return one receipt. |
| RF lanes | The real radio, peer and fixture, per run, under an explicit lease. |

Evidence is layered on purpose. A passing build, a unit test or a simulator run is not a device result,
and a device result is not a general RF claim. Dated reports in
[`docs/testing/reports/`](docs/testing/reports/) keep their original verdicts; a later candidate is
recorded separately instead of rewriting an earlier one.

## Platform status

- **Apple** (CoreBluetooth) and **Android** (framework BLE) are the active production lanes.
- **Desktop / Tauri** (macOS-first) is an active sample and adapter lane.
- **Windows**, legacy BLESS/QEMU fixtures, the Android peripheral lane, standalone native Swift/Kotlin SDK consumers, and legacy Appium/XCTest/UiAutomator2 hosts are retired/deferred and are not active gates.

## Documentation

- Product and phase authority: [`.plan/PLAN.md`](.plan/PLAN.md)
- Working rules and evidence navigation: [`AGENTS.md`](AGENTS.md)
- Documentation map: [`docs/README.md`](docs/README.md)
- Recovery architecture (historical): [`docs/architecture/bleng-recovery.md`](docs/architecture/bleng-recovery.md)
- Test execution: [`docs/testing/README.md`](docs/testing/README.md)
- Evidence ledger policy: [`docs/testing/reports/README.md`](docs/testing/reports/README.md)
- React Native API reference: [`API.md`](integrations/react-native-bleng/API.md) ·
  [`API.zh.md`](integrations/react-native-bleng/API.zh.md)
- Tauri API reference: [`API.md`](integrations/tauri-plugin-bleng/API.md) ·
  [`API.zh.md`](integrations/tauri-plugin-bleng/API.zh.md)
- Generated TypeDoc site and its rules:
  [`docs/research/react-native/typedoc-site.md`](docs/research/react-native/typedoc-site.md)

## Contributing

Start with [`AGENTS.md`](AGENTS.md). In short: change code in its owning crate, keep identity,
lease, deadline, permission, timeout, rollback and cleanup contracts intact rather than weakening them
to make a test pass, and do not treat an archived lane as a current gate without re-admitting it in the
plan.

## Status and non-claims

- The ABI is unfrozen. `api-snapshots/` is a review gate, not a published contract.
- No release has been cut and no release or freeze gate is implied by this README.
- Anything recorded in this repository is scoped to the artifact, host, fixture and run that produced
  it.
