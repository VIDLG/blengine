# BLEngine

[English](README.md) · [简体中文](README.zh-CN.md) · [Changelog](CHANGELOG.md) · [Project Homepage](https://vidlg.github.io/blengine/) · [GitHub Releases](https://github.com/VIDLG/blengine/releases)

[![CI](https://github.com/VIDLG/blengine/actions/workflows/ci.yml/badge.svg)](https://github.com/VIDLG/blengine/actions/workflows/ci.yml)
[![Packages](https://github.com/VIDLG/blengine/actions/workflows/packages.yml/badge.svg)](https://github.com/VIDLG/blengine/actions/workflows/packages.yml)
[![Docs](https://github.com/VIDLG/blengine/actions/workflows/docs-checks.yml/badge.svg)](https://github.com/VIDLG/blengine/actions/workflows/docs-checks.yml)
[![Release](https://img.shields.io/github/v/release/VIDLG/blengine?label=release)](https://github.com/VIDLG/blengine/releases/latest)

BLEngine is a Rust-first BLE Central stack for React Native, Flutter, Tauri, and desktop apps: one
canonical contract, one async runtime, pure-Rust platform backends, and thin generated bindings. App
code talks in commands, bounded pull lanes, and typed failures, while each backend keeps the
callbacks, handles, and threading discipline its OS actually has.

> **Status: pre-1.0.** The API/ABI is still evolving. Download matching packages and native binaries
> from the same [GitHub Release](https://github.com/VIDLG/blengine/releases). See the
> [download guide](#release-downloads) for package choices and the [test reports](docs/testing/reports/)
> for the devices and scenarios verified on each candidate.

## Quick navigation by role

| If you want to... | Start here | Tool, example or host |
|---|---|---|
| Integrate BLE into a **React Native** app (iOS / Android) | [`integrations/react-native-bleng/API.md`](integrations/react-native-bleng/API.md) | [`examples/react-native-bleng-quickstart/`](examples/react-native-bleng-quickstart/README.md) |
| Integrate BLE into a **Flutter** app (Android / iOS / macOS) | [`integrations/flutter-bleng/API.md`](integrations/flutter-bleng/API.md) | [`examples/flutter-bleng-quickstart/`](examples/flutter-bleng-quickstart/README.md) |
| Integrate BLE into a **Tauri 2** app (macOS / iOS / Android) | [`integrations/tauri-plugin-bleng/API.md`](integrations/tauri-plugin-bleng/API.md) | [`examples/tauri-quickstart/`](examples/tauri-quickstart/README.md) |
| Drive BLE from a **CLI or browser** | [Download and run the CLI](apps/bleng-cli/README.md#download-and-run) | `bleng-desktop` or `bleng-desktop serve` |
| Query a running daemon from **Rust** | [Rust client](examples/rust-client/README.md) | `bleng-client` over a Unix socket |
| Share **React Strict DOM** views across mobile and Web | [Workbench UI](frontends/workbench-ui/README.md) | RN quickstart, RN host and Dashboard |
| Connect an **MCP client** | [MCP quickstart](examples/mcp/README.md) | [DeepSeek Harness](examples/mcp/deepseek-harness/README.md) · [Zed](examples/mcp/zed/README.md) |
| **Start maintaining BLEngine** | [Design and ownership](docs/architecture/README.md) · [Trace a GATT read](docs/architecture/read-path.md) | [Changes and debugging](docs/architecture/maintenance.md) |
| Understand or modify the **4-layer Rust core & backends** | [`crates/README.md`](crates/README.md) · [`backends/README.md`](backends/README.md) | `crates/bleng` + `backends/{apple,android}` |
| Run **offline gates or physical-device 18-scene RF suites** | [`docs/testing/README.md`](docs/testing/README.md) · [`tests/consumers/README.md`](tests/consumers/README.md) | `tests/consumers/{react-native,flutter,tauri}-bleng` |

## Why another BLE stack

Most BLE libraries put platform callbacks directly in front of the app. Every consumer then carries
the union of every platform's quirks: which thread a callback arrives on, whether a cancelled
operation can still deliver a result, what "connected but not discovered" means, and which failures
are local submission versus remote acknowledgement.

BLEngine decides those questions once across four strict layers:

- **L0 — One contract ([`crates/bleng-core`](crates/bleng-core/README.md), [`crates/bleng-backend-kit`](crates/bleng-backend-kit/README.md)).**
  Commands, DTOs, events, errors, `BackendGate`, and `BleBackend` live in `crates/bleng-core` (plus
  `@blengine/bleng-core` internal TypeScript primitives), with shared backend helpers (watchdog, scan
  predicates, locked delivery) in `crates/bleng-backend-kit`. Nothing here owns a runtime, actor,
  or canonical BLE state.
- **L1 — Platform-owned native work ([`backends/`](backends/README.md)).**
  [`backends/apple`](backends/apple/README.md), [`backends/android`](backends/android/README.md), and
  [`backends/in-memory`](backends/in-memory/README.md) implement `BleBackend` and own native handles,
  callback correlation, serialized GATT I/O, and watchdogs. Native submission is not remote delivery,
  and platform cancellation is not rollback.
- **L2 — One runtime & session authority ([`crates/bleng`](crates/bleng/README.md)).**
  A single Tokio actor with per-command reservations, owner lifecycle, bounded observation lanes,
  unified failure projection (`failure.rs`), and off-by-default `provider` (`BackendChoice`).
- **L3 — Thin delivery boundaries ([`crates/bleng-ffi`](crates/bleng-ffi/README.md), [`crates/bleng-wire`](crates/bleng-wire/README.md), [`crates/bleng-server`](crates/bleng-server/README.md), [`integrations/*`](integrations/README.md)).**
  One foreign FFI image (`bleng-ffi`) powers React Native (`ubrn` JSI) and Flutter (`uniffi-dart`
  `dart:ffi`); `bleng-wire` + `bleng-server` power the multi-client daemon; `tauri-plugin-bleng`
  exposes typed Tauri 2 commands directly over `bleng` without going through daemon wire frames.

```mermaid
flowchart TD
    subgraph Apps["Application & Framework Surfaces"]
        RN["React Native"]
        FL["Flutter"]
        TR["Tauri 2"]
        CLI["CLI & Browser"]
    end

    subgraph L3["L3: Delivery & Transport Boundaries"]
        FFI["bleng-ffi"]
        TP["tauri-plugin-bleng"]
        SRV["bleng-server + wire"]
    end

    subgraph L2["L2: Unified Async Engine"]
        ENG["bleng Runtime"]
    end

    subgraph L0["L0: Canonical Contract & Backend Kit"]
        CORE["bleng-core"]
        KIT["bleng-backend-kit"]
    end

    subgraph L1["L1: Pure-Rust BLE Backends"]
        APL["backends/apple"]
        AND["backends/android"]
        MEM["backends/in-memory"]
    end

    RN -->|"ubrn JSI"| FFI
    FL -->|"dart:ffi"| FFI
    TR -->|"Tauri IPC"| TP
    CLI -->|"UDS / stdio / WS"| SRV

    FFI --> ENG
    TP --> ENG
    SRV --> ENG

    ENG --> CORE
    APL --> CORE
    AND --> CORE
    MEM --> CORE
    APL --> KIT
    AND --> KIT
```

## Two-phase execution & bounded pull-lane model

BLEngine separates **command submission** from **BLE completion** and replaces unbounded push
callbacks with **bounded pull cursors** so slow UI threads never drop packets silently or deadlock
platform callbacks:

```mermaid
sequenceDiagram
    participant App as App (RN / Flutter / Tauri)
    participant L2 as L2: bleng Actor
    participant L1 as L1: BleBackend
    participant Peer as BLE Peripheral

    App->>L2: beginConnect / beginRead / beginScan
    L2-->>App: Operation Handle or Pull Cursor (accepted)
    par One-shot terminal wait
        App->>L2: handle.wait(timeoutMs)
        L2->>L1: serialized dispatch + arm Watchdog
        L1->>Peer: GAP / ATT request
        Peer-->>L1: OS radio callback
        L1-->>L2: BleEvent (delivered outside lock)
        L2-->>App: Typed Result or OperationFailure
    and Independent cancellation
        App->>L2: handle.cancel()
        L2-->>App: CancelOutcome (receipt, never rollback)
    and Bounded stream observation
        App->>L2: cursor.nextEvent(timeoutMs)
        L2-->>App: Item / Quiet Timeout / Retained End
    end
```

## Repository layout

| Path | Responsibility |
|---|---|
| [`crates/`](crates/README.md) | L0–L3 Rust core crates (`bleng-core`, `bleng-backend-kit`, `bleng`, `bleng-ffi`, `bleng-wire`, `bleng-server`, `bleng-client`, `bleng-mcp`). |
| [`apps/bleng-cli/`](apps/bleng-cli/README.md) | One desktop executable: the `bleng-desktop-cli` package builds `bleng-desktop` for one-shot commands, `serve`, `mcp` and `agent`. |
| [`backends/`](backends/README.md) | L1 BLE backends in Rust: CoreBluetooth via `objc2`, Android Framework BLE behind `BlengSeam`, and the deterministic in-memory simulator. |
| [`integrations/`](integrations/README.md) | Framework adapters: [`react-native-bleng`](integrations/react-native-bleng/README.md) (`ubrn` JSI), [`flutter-bleng`](integrations/flutter-bleng/README.md) (`uniffi-dart`), and [`tauri-plugin-bleng`](integrations/tauri-plugin-bleng/README.md) (Tauri 2). |
| [`frontends/`](frontends/README.md) | Shared [`dashboard`](frontends/dashboard/README.md) (React + Astryx) and [`scene-contract`](frontends/scene-contract/README.md) (cross-framework UI test-ID / `run-status` vocabulary). |
| [`examples/`](examples/README.md) | Client examples and framework quickstarts: [`tauri-quickstart`](examples/tauri-quickstart/README.md), [`react-native-bleng-quickstart`](examples/react-native-bleng-quickstart/README.md), and [`flutter-bleng-quickstart`](examples/flutter-bleng-quickstart/README.md). Never released. |
| [`testkits/`](testkits/README.md) | [`bleng-testkit`](testkits/bleng-testkit/README.md): deterministic scripted backends and conformance probers (dev-dep tier enforced by `test_layering.py`). |
| [`tests/`](tests/README.md) | Language-neutral [`scenes/`](tests/scenes/README.md), Layer 1 Rust RF [`rf-rust/`](tests/rf-rust/Cargo.toml), historical peer [`conformance/`](tests/conformance/README.md), self-contained [`consumers/`](tests/consumers/README.md) (`react-native-bleng`, `flutter-bleng`, `tauri-bleng`, `desktop`, `packaged`), and [`peripherals/`](tests/peripherals/README.md) (nRF52840 Rust/Embassy via `nrfix`). |
| `api-snapshots/` | Reviewed public API shape (`bleng-core-{rust,kotlin,swift}.txt`, `bleng-{rust,kotlin,swift}.txt`). |
| `just/`, [`tools/`](tools/README.md) | Modular Just recipes and acyclic host tooling (`io`, `scenes`, `platform`, `rf`, `packaging`, `abi`, `desktop`, `react_native`, `tauri_mobile`, `ubrn`, `uniffi-dart`). |
| [`docs/`](docs/README.md) | Architecture, design research, testing guides, and dated candidate reports. |
| [`.plan/PLAN.md`](.plan/PLAN.md) | The single approved architecture plan and phase gates. |

## Naming

| Name | What it is |
|---|---|
| `BLEngine` / `blengine` | Product, repository, and `@blengine/*` package scope. |
| `bleng-core` / `@blengine/bleng-core` | Canonical BLE contract, `BackendGate`, and internal TypeScript source shared by wire and dashboard. |
| `bleng-backend-{apple,android,in-memory}` | Platform and simulated `BleBackend` implementations under `backends/`. |
| `bleng` | Unified async runtime, observation lanes, failure projection, and optional backend provider. |
| `bleng-ffi` | Shared native image delivered as the static `BlengFfiNative.xcframework` and `dev.blengine:bleng` AAR. |
| `bleng-wire` / `@blengine/bleng-wire` | Daemon client/server wire protocol. |
| `bleng-server` / `bleng-client` | Server-side leases and dispatch / client-side `Channel` (socket or private transport, handshake) and one-shot `Session` flows. |
| `bleng-mcp` | `rmcp` adapter for stdio tools and scoped BLE capabilities. |
| `@blengine/react-native-bleng` | React Native package (`ubrn` JSI bridge, iOS + Android). |
| `flutter_bleng` | Flutter FFI plugin (`uniffi-dart` `dart:ffi` bridge, Android + iOS + macOS). |
| `@blengine/tauri-bleng` / `tauri-plugin-bleng` | Tauri 2 guest JS package and Rust plugin (macOS + iOS + Android). |

## Release downloads

The published [v0.3.0 assets](https://github.com/VIDLG/blengine/releases/tag/v0.3.0) stay unchanged.
The next GitHub Release has **six archives** (five SDK archives and one standalone CLI),
plus `release.json` and `SHA256SUMS`. Package IDs stay the same. Use the version number without the tag's `v` for `<v>`.

| Archive | What to use it for |
|---|---|
| `react-native-bleng-<v>.tgz` | Install `@blengine/react-native-bleng` for React Native. |
| `tauri-bleng-<v>.tgz` | Install the `@blengine/tauri-bleng` JavaScript guest with its generated types. |
| `flutter_bleng-<v>.tar.gz` | Extract the `flutter_bleng` Flutter plugin. |
| `bleng-android-maven-<v>.tar.gz` | Point Gradle at the extracted Maven repository for `dev.blengine:bleng` on Android. |
| `BlengFfiNative-<v>.xcframework.zip` | SwiftPM fetches and verifies this shared binary for React Native iOS and Flutter iOS/macOS. |
| `bleng-desktop-<v>-macos-arm64.tar.gz` | Standalone `bleng-desktop` for Apple Silicon Macs. No SDK installation, distribution signing or notarization. |

**CLI:** Download the tarball and `SHA256SUMS` from the same release. [Verify and extract](apps/bleng-cli/README.md#download-and-run) the single executable. For [MCP](apps/bleng-cli/README.md#built-in-mcp-server), launch `bleng-desktop mcp`, not `serve --stdio`. Apple is the default, with only `ble_info`, `ble_status` and `ble_close`. Start with `ble_info` for a no-I/O check. Add `--allow-scan` for passive scanning without connections, or select `--backend fake` explicitly for an offline demo. Standard builds have no lab flags.

**Tauri** also requires the [Rust plugin](integrations/tauri-plugin-bleng/README.md) from the matching
Git tag or checkout path. Enable `apple-backend` on Apple targets. Android links its backend
automatically. Register the plugin and grant the required Tauri ACL permissions. Tauri uses neither
the mobile UniFFI binaries nor a separate `@blengine/bleng-core` package.

**React Native and Flutter** share a lean Android AAR containing the Java seam and `libbleng_ffi.so`.
Generated Kotlin bindings and JNA are for internal tests only. The full SwiftPM tree stays in
`dist/bleng-apple/<version>/` for local and CI tests. The XCFramework ZIP is the only Apple native
SDK archive. There is no standalone Swift or Kotlin SDK.

Maintainers follow the [release runbook](docs/research/integrations/packaging.md#6-发版要求与流程):
bump `VERSION`, synchronize both changelogs, pass the verification gates, tag
`v<version>`, and let the Release workflow build and upload assets.

## Getting started

The toolchain is owned by [pixi](https://pixi.sh): Rust, Python, and `just` come from the lockfile. Pixi
does not install SDKs, Xcode, Android platform tools, Flutter SDK, or vendor debuggers.

```bash
pixi install

pixi run just check     # cargo check --workspace
pixi run just test      # cargo test --workspace
pixi run just lint      # rustfmt, clippy -D warnings, ruff, just --fmt, tier layering
pixi run just verify    # check + lint + tests + reviewed API snapshot & packaging gates
```

No recipe silently installs a toolchain, accepts a license, flashes firmware, toggles a radio, or
closes a foreign app. Managed tests may use existing credentials to sign development hosts.
Keychain unlock, `sudo`, consent prompts and distribution signing remain human-only.

For local SDKs, signing and physical fixtures, copy [blengine.local.example.toml](blengine.local.example.toml) to the ignored `blengine.local.toml`. When upgrading, rename your existing local file and update shell overrides to the `BLENG_` names in the template. Set a profile explicitly for each DK. Rebuild all test hosts together when the test identity protocol changes.

Keep the generated bindings and native libraries from the same build together. Even documentation changes can affect the UniFFI method checksum. Use structured error codes for control flow because diagnostic text can change.

### Bindings and packages

```bash
pixi run just binding::snapshot-check         # bleng-core + bleng public API snapshots
pixi run just binding::api-parity            # compare facade members and the Tauri command inventory
pixi run just test::facade-contract          # exercise RN, Tauri and Flutter behavior on shared inputs
pixi run just test::delivery-bench           # local scan and notification latency, throughput and allocations
pixi run just binding::freeze-inventory-check # check the ABI freeze inventory against the snapshots
pixi run just package::smoke                 # pack npm artifacts into dist/ + run packaged consumer
pixi run just package::apple-smoke           # build the packed SwiftPM tree on macOS, unsigned
pixi run just package::release-smoke         # consume the final npm release assets offline

pixi run just ffi::android-bleng-build        # stage the Android AAR (static build only)
pixi run just ffi::apple-bleng-package        # stage and audit BlengFfiNative.xcframework
pixi run just react-native::formal-host-check # RN package typecheck + autolinking
pixi run just flutter::gate                  # Flutter generated-check + analyze + unit & widget tests
pixi run just tauri::gate                    # Tauri plugin, workbench, quickstart, and scene plan guards
```

`pixi run just package::all` packs React Native, the Tauri guest and Flutter. The two development
`.tgz` files under `dist/@blengine/<name>/<version>/` keep pnpm's `blengine-` filename prefix.
Core TypeScript has no separate tarball.

For a local release candidate, stage Apple and Android first, then run `package::apple`,
`package::maven` and `package::all` with `pixi run just`. On macOS arm64, prepare Dashboard dependencies,
then run `desktop::cli-release` and `package::desktop-cli`. With all six inputs staged, run
`package::release` and `package::verify`.
Use the archives under `dist/release/<version>/` for distribution. Only these RN and Flutter
archives pin the shared XCFramework download URL and checksum. The development archives retain
local SwiftPM paths. `package::release-smoke --allow-registry` permits fetching third-party npm
dependencies on a cold cache; BLEngine packages still come from the export. No publish is implied.

React Native on iOS and Flutter on both Apple platforms share one static `BlengFfiNative.xcframework`.
Both Flutter SwiftPM targets use a generated `CBlengFfiAnchor` to retain the FFI symbols.
The macOS slice supports macOS 12+ on arm64 and x86_64. Only standalone tests explicitly load
`libbleng_ffi.dylib`.

[Hosted macOS CI](.github/workflows/ci.yml) runs software checks and builds the unsigned Apple
package. [Local Apple device gates](docs/testing/apple.md) run on a private managed Mac with
local development signing for iPhone test apps and fresh leases for device and RF runs.

## Tests and evidence

```mermaid
flowchart LR
    subgraph Tiers["Monorepo Dependency Direction (enforced by test_layering.py)"]
        direction LR
        Hosts["examples/ & consumers/"] --> UI["frontends/"]
        Hosts --> Adapt["integrations/"]
        UI --> Adapt
        Adapt --> Crates["crates/ (L2-L3)"]
        Crates --> Back["backends/ (L1)"]
        Back --> Base["L0: core + kit"]
        Crates -.->|"dev-only"| TK["testkits/"]
    end
```

| Layer | What it proves |
|---|---|
| `cargo test --workspace` | Contract, engine, FFI, daemon, and fake-backend conformance. |
| `cargo test -p bleng-ffi` | The exported UniFFI surface, lifetime retention, and capability handles. |
| [`tests/consumers/`](tests/consumers/README.md) | Downstream packages compile, link, minify, and run inside isolated React Native, Flutter, Tauri, desktop browser, and tarball hosts. |
| In-process UI scenes | Unified in-process React Native / Flutter / Tauri scene runners drive the real App over atomic file IPC (`tools/rf/inproc_driver.py` + `frontends/scene-contract/`) and return one receipt. |
| RF lanes | The real radio, peer, and nRF52840 Multifunction Fault v2 fixture, per run, under an explicit lease. |

Evidence is layered on purpose. A passing build, a unit test, or a simulator run is not a device result,
and a device result is not a general RF claim. Dated reports in
[`docs/testing/reports/`](docs/testing/reports/) keep their original verdicts; a later candidate is
recorded separately instead of rewriting an earlier one.

## Platform status

| Capability | Apple (`backends/apple`: iOS & macOS) | Android (`backends/android`: API 31+) | In-Memory (`backends/in-memory`) |
|---|---|---|---|
| Adapter snapshot & live observation | Supported (`CBCentralManagerState` + auth) | Supported (state + runtime permissions) | Simulated |
| Filtered LE scan & bounded pull cursor | Supported | Supported (+ 5-per-30s throttle guard) | Simulated |
| Direct connect, disconnect & retained `awaitEnd` | Supported | Supported | Simulated |
| Standing `autoConnect` | Supported (CoreBluetooth pending connect) | Supported (`connectGatt(autoConnect=true)`) | Typed `NotSupported` |
| Full GATT discovery & Service Changed invalidation | Supported (`didModifyServices:` + orphan fence) | Supported (`onServiceChanged`) | Simulated |
| Characteristic & descriptor read / write | Supported (CCCD `0x2902` direct write refused) | Supported (API 33+ overloads; `0x2902` refused) | Simulated |
| Notifications & indications (`beginSubscription`) | Supported | Supported (with rollback on CCC reject) | Simulated |
| Connected RSSI & MTU query | Supported (`maximumWriteValueLength`) | Supported | Simulated |
| Explicit MTU negotiation (`beginRequestMtu`) | Typed `NotSupported` (OS-negotiated) | Supported | Simulated |
| Connection priority & GATT cache refresh | Typed `NotSupported` | Supported | Simulated |
| Programmatic create / remove bond | Typed `NotSupported` (OS-managed) | Supported (OS pairing dialog) | Simulated |
| Connected / bonded inventories & `adopt*` | `connected` + key/UUID `adopt` (`bonded` refused) | `connected` + `bonded` + key/MAC `adopt` | `connected` + `bonded` |
| Companion device presence / iOS state restoration | iOS `bluetooth-central` state restoration | Android `CompanionDeviceService` presence | Typed `NotSupported` |

On Android API 33+, a read can overlap a stable notification subscription on the same characteristic. Apple and Android API 31–32 require exclusive access. On Apple, a previously subscribed native characteristic may remain unavailable for reads after rediscovery. Reconnect and discover again if needed. See [read admission and Android cleanup](docs/architecture/read-path.md).

- **Apple** (CoreBluetooth on iOS & macOS) and **Android** (Framework BLE on API 31+) are the active production lanes across React Native, Flutter, and Tauri.
- **Desktop:** the macOS arm64 CLI embeds the browser Dashboard and MCP server. Tauri calls the engine in process, without the daemon.
- **Windows / Linux desktop**, legacy BLESS/QEMU fixtures, the Android peripheral lane, standalone native Swift/Kotlin SDK consumers, and legacy Appium/XCTest/UiAutomator2 hosts are retired or deferred and are not active gates.

## Documentation

- Product and phase authority: [`.plan/PLAN.md`](.plan/PLAN.md)
- Working rules and evidence navigation: [`AGENTS.md`](AGENTS.md)
- Documentation map: [`docs/README.md`](docs/README.md) · [`docs/README.zh-CN.md`](docs/README.zh-CN.md)
- Test execution guide: [`docs/testing/README.md`](docs/testing/README.md)
- Evidence ledger policy: [`docs/testing/reports/README.md`](docs/testing/reports/README.md) · [`docs/testing/reports/README.zh-CN.md`](docs/testing/reports/README.zh-CN.md)
- React Native API reference: [`API.md`](integrations/react-native-bleng/API.md) · [`API.zh.md`](integrations/react-native-bleng/API.zh.md)
- Flutter API reference: [`API.md`](integrations/flutter-bleng/API.md) · [`API.zh.md`](integrations/flutter-bleng/API.zh.md)
- Tauri API reference: [`API.md`](integrations/tauri-plugin-bleng/API.md) · [`API.zh.md`](integrations/tauri-plugin-bleng/API.zh.md)
- Generated TypeDoc site and its rules: [`docs/research/react-native/typedoc-site.md`](docs/research/react-native/typedoc-site.md)

## Contributing

Start with [`AGENTS.md`](AGENTS.md). In short: change code in its owning crate, write all source-code
comments in clear English while keeping human-facing Chinese guides (`README.zh-CN.md` / `API.zh.md`)
aligned, preserve identity, lease, deadline, permission, timeout, rollback, and cleanup contracts rather
than weakening them to make a test pass, and never treat an archived lane as a current gate without
re-admitting it in the plan.

## Status and non-claims

- The ABI is unfrozen. `api-snapshots/` is a review gate, not a published contract.
- GitHub Releases do not submit packages to registries. Registry publication requires ABI freeze and a separate review.
- Anything recorded in this repository is scoped to the artifact, host, fixture, and run that produced it.
