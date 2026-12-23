# `tests/consumers/` — Self-contained downstream consumers & unified in-process scene harness

[English](README.md) · [简体中文](README.zh-CN.md)

Consumers validate BLEngine's public package boundaries and prebuilt binary channels from the exact
perspective of an external integrator: they depend strictly on packages in `integrations/`,
`frontends/`, or `dist/`, **never** on `examples/` and **never** on internal engine internals.

## Maintained consumer hosts

| Directory | Package boundary under test | Role |
|---|---|---|
| [`react-native-bleng/`](react-native-bleng/README.md) | `@blengine/react-native-bleng` (`ubrn` JSI + staged `BlengFfiNative.xcframework` / `dev.blengine:bleng` AAR) | **Only formal RN test host**: Jest UI/state suite, native JSI & reload contract tests, R8 seam audit, and iOS/Android 18-scene RF workbench |
| [`flutter-bleng/`](flutter-bleng/README.md) | `flutter_bleng` (`uniffi-dart` `dart:ffi` + Android/iOS/macOS native lifecycle plugins) | **Only formal Flutter test workbench**: offline state tests, R8 seam audit, signed iPhone build, and Android/iOS 18-scene RF workbench |
| [`tauri-bleng/`](tauri-bleng/README.md) | `tauri-plugin-bleng` + `@blengine/tauri-bleng` + `frontends/dashboard` | **Only Tauri automated workbench**: macOS fake/radio window scenes and Android/iOS 18-scene RF workbench |
| [`desktop/`](desktop/README.md) | `bleng-desktop serve` loopback HTTP + WebSocket carrier | **Desktop browser E2E suite**: Playwright + real Chrome driving the daemon across 7 carrier specs and 20 shared scene plans |
| [`packaged/`](packaged/README.md) | Two npm tarballs from `dist/` for `@blengine/react-native-bleng` and `@blengine/tauri-bleng` | **Artifact-only consumer** for installation, type checking and runtime tests without checkout aliases or a separate core package |

```text
tests/consumers/
├── react-native-bleng/   # RN JSI consumer workbench (iOS + Android)
├── flutter-bleng/        # Flutter dart:ffi consumer workbench (Android + iOS + macOS)
├── tauri-bleng/          # Tauri 2 workbench (macOS + Android + iOS)
├── desktop/              # Playwright Chrome consumer against `bleng-desktop serve`
└── packaged/             # Artifact-only consumer against packed `dist/` tarballs
```

`package::smoke` exercises the development tarballs and `package::release-smoke` exercises the
exported pair. The Tauri guest includes generated types. The Tauri workbench separately exercises
the Rust plugin, backend and ACL without mobile UniFFI binaries.

> Standalone native Swift/Kotlin SDK consumers (`android/bleng`, `apple/bleng`) and transitional
> internal RN probes were retired under `.plan/PLAN.md` §1.6. `just ffi::*` covers the shared
> `BlengFfiNative.xcframework` and lean `dev.blengine:bleng` AAR consumed by RN and Flutter.
> The full SwiftPM tree, generated Kotlin bindings and JNA are internal test inputs.

## Unified in-process scene harness (`tools.rf`)

All three mobile workbenches (`react-native-bleng`, `flutter-bleng`, `tauri-bleng`) implement the
shared vocabulary in [`frontends/scene-contract/`](../../frontends/scene-contract/README.md) and are
driven in-process via atomic file IPC (`tools/rf/inproc_driver.py`), requiring zero Appium,
WebDriverAgent, or external UI-automation servers:

```mermaid
sequenceDiagram
    participant Host as Host Runner (tools.rf)
    participant App as Mobile Host (RN / Flutter / Tauri)
    participant UI as Pinned Surface (run-status & ledger)
    participant DK as nRF52840 Peer (nrfix COBS)

    Host->>DK: Acquire lease + attest v2 contract + start advertising
    Host->>App: Verify candidate identity + push bleng-scene.json
    loop Declarative steps (zero scrolling)
        App->>UI: tap / setText / wait / tapUntil (monotonic counter advance)
        opt Mid-scene peripheral coordination (Handoff)
            App-->>Host: Atomic handoff-request
            Host->>DK: Emit packet / arm write or CCC fault / drop link
            Host-->>App: Atomic handoff-ack
        end
        UI-->>App: Read 42-field run-status & action-ledger
    end
    App-->>Host: Atomic bleng-scene-receipt.json
    Host->>Host: Release leases + seal bundle.json & session.json
```

### Pinned machine region vs. scrollable human content

Because mobile viewports vary and off-screen `ScrollView` children are omitted or hidden on Android
and iOS, every mobile workbench enforces a strict two-zone layout (scene plans **never** scroll):

```mermaid
flowchart TD
    subgraph Pinned["Pinned Machine Region (never inside ScrollView)"]
        Nav["Navigation & Start / Close"]
        Cmd["Scene Controls & Inputs"]
        Out["Latest Single Observation"]
        Proj["42-Field Status & Ledger"]
    end

    subgraph Scroll["Scrollable Human Region (workbench-content)"]
        Topo["Full GATT Tree & History"]
    end

    Pinned --- Scroll
```

- **42-field `run-status` projection**: derived synchronously in the same render pass as visible UI
  controls (`none` = absent, `unknown` = unhonored), exposing scalar facts (`phase`, `adapter`,
  `scan`, `link`, `linkEnd`, `gattMatch`, `notify`, `bond`, `failure`, monotonic counters) without
  unbounded prose strings.
- **Bounded `action-ledger`**: `omitted=<n>` followed by `sequence|action|result|detail` lines,
  anchored as the bottom-most element of the pinned viewport so any layout overflow is caught
  immediately at activation time.
- **Retained connection-end attribution (`awaitEnd`)**: registered at connect submission so passive
  peer drops (`unrequested`) are distinguished deterministically from operator disconnects
  (`requested`) and local owner teardown (`owner`).

## Shared 18-scene mobile RF catalog

Executed identically across `--surface {rn,flutter,tauri}` and `--platform {android,ios}` via
`tools/rf/sequence.py`:

| Category | Scene | Core fact verified |
|---|---|---|
| **Discovery & Subscriptions** | `scan` | Filtered scan startup receipt, bounded single-advertisement pull, and explicit stop |
| | `notification` | Notification enable, negotiated `notify` mode receipt, peer payload delivery, and clean disable |
| | `indication` | ATT indication enable on an indicate-only characteristic and confirmed payload delivery |
| | `background` | Link and active subscription survive an OS background/foreground cycle |
| **GATT & Link Facts** | `io` | Characteristic read → write with response → read-back → write without response → read-back → RSSI |
| | `descriptor-io` | Multi-step CCCD/CUD descriptor reads and writes across subscription lifecycle (`descriptorReadTotal`) |
| | `link-facts` | MTU & connection PHY (LE 2M) query/request, connection priority, and GATT cache refresh (executed or honest `not_supported`) |
| | `disconnect` | Operator disconnect attribution (`linkEnd=operator`), subscription retirement, and control withdrawal |
| **Inventory & Standing Links** | `inventory-adopt` | `connected`/`bonded`/`companion` queries, key + platform-ID adoption, and scan-free reconnect |
| | `auto-connect` | Standing connect links automatically once a withdrawn peer resumes advertising |
| | `connect-failure` | Unanswerable connect settles as a structured failure rather than hanging indefinitely |
| | `cancel-connect` | Cancelled in-flight connect leaves zero ghost link during a quiet window after advertising resumes |
| **Firmware Fault Injection** | `cancellation` | Queued second read cancelled cleanly while firmware holds the first read via `nrfix` fault hook |
| | `write-reject` | Firmware rejects an exact write (`ATT 0x0E`), peer value stays unchanged, retry succeeds |
| | `ccc-enable-reject` | Firmware rejects CCCD enable cleanly with zero leaked subscription; retry subscribes and delivers |
| | `ccc-disable-reject` | Firmware rejects CCCD disable while keeping active delivery honest; retry disables cleanly |
| **Multi-Cycle Recovery** | `recovery` / `recovery-ten` | 3 / 10 consecutive cycles on **one `Central` owner**: scan → connect → discover → read → peer-initiated `unrequested` drop |

> Verify any sealed scene (`bundle.json`) or batched sequence (`session.json`) offline with
> `pixi run just rf::verify <dir>`. Standalone dual-link (`pair`, `overlap`) and Android permission
> revocation (`permission`) probes run separately via `python -m tools.rf probe`.
