# BLEngine test execution guide

[English](README.md) · [简体中文](README.zh-CN.md)

This directory organizes the validation requirements of [`.plan/PLAN.md`](../../.plan/PLAN.md) into
maintained execution entry points across the 4-layer Rust stack, desktop/Tauri, Apple, Android,
React Native, and Flutter lanes.

- Architecture, public contracts, and phase exit gates are governed solely by
  [`.plan/PLAN.md`](../../.plan/PLAN.md); working guardrails live in [`AGENTS.md`](../../AGENTS.md).
- Retired or deferred lanes (Windows/Linux desktop backends, Android Kotlin / Apple Swift backends,
  QEMU/BLESS fixtures, and `react-native-internal`) are outside the active test graph.
- For test-layer ownership and evidence boundaries, start with
  [Testing Layer Responsibilities](../research/cross-cutting/testing-layer-responsibilities.md).
- Candidate run facts, failures, and sealed receipts live under [`reports/`](reports/README.md)
  (`YYYY-MM/`); build, simulator, and fake-backend passes never substitute for physical RF evidence.

## Just recipe namespaces

Run `pixi run just --list --list-submodules` for the complete list:

- **Root aggregates**: `pixi run just fmt`, `check`, `lint`, `verify`, `docs-check-mermaid`, `pages-build`, `loc`.
- **`just test::*`**: Rust workspace suites (`all`, `core`, `bleng-core`, `bleng`, `uniffi`, `conformance`, `facade-contract`, `offline-stress`), and hardware-free Python tooling tests (`tools`, `tools-fixture`).
- **`just rf::*`**: Layer 1 direct Rust RF (`rust`, `rust-apple`), Layer 2 unified 3×2 mobile RF (`scene`, `sequence`), offline sealed evidence verification (`verify`), and passive BLE air-capture sniffer helpers (`sniffer-*`).
- **`just binding::*`**: 6-file reviewed API snapshots (`snapshot-check`), human freeze inventory (`freeze-inventory-check`), mechanical RN / Tauri / Flutter API parity (`api-parity`), and closed-loop verification (`closed-loop`, `closed-loop-offline`).
- **`just ffi::*`**: two-component (`bleng_core` + `bleng_ffi`) prebuilt Apple XCFramework and Android AAR staging plus symbol/ELF audits (`apple-bleng-package`, `android-bleng-build`, `android-bleng-audit`).
- **`just react-native::*`**: `ubrn-generated-check`, formal consumer typecheck/tests/minify, iOS/Android native host gates, and TypeDoc site verification.
- **`just flutter::*`**: `generated-check`, package/app static analysis and tests (`gate`), macOS app linkage (`consumer-macos-build`) and standalone dylib testing (`macos-smoke`), Android R8 minification audit (`consumer-android-minify`), and signed iOS device build (`consumer-ios-device-build`).
- **`just tauri::*`**: Tauri plugin, workbench, quickstart, and macOS desktop radio smoke lanes (`gate`, `scenes`, `apple-*`, `android-*`, `ios-*`).
- **`just desktop::*`**: `bleng-desktop` CLI/daemon, shared `frontends/dashboard` build/freshness, and Playwright Chrome E2E (`desktop-e2e`).
- **`just android::*` / `just apple::*` / `just peripheral::*` / `just dev::*`**: host SDK/signing preflight, stale lease recovery, standalone **nRF52840 Rust/Embassy (`nrfix`)** fixture checks, and `.work/` maintenance (`dev::work-*`).
- **`just package::*`**: local deliverable assembly and verification under `dist/` (`all`, `maven`, `apple`, `verify`, `stale`, `smoke`, `gate`, `release`, `bump-version`, `version-check`).

## Cross-framework contracts

`pixi run just binding::api-parity` checks the method and command inventory. `pixi run just test::facade-contract` executes the public RN, Flutter and Tauri guest APIs against [shared cases](../../testkits/facade-contract.json). Add cases here for MTU, timeout bounds, cancellation receipts and failure projection; keep language-specific edge cases next to the corresponding adapter. A wait deadline must leave the result available for retry.

The shared cases exercise production facades with test doubles at the native or transport boundary. They protect shared behavior such as MTU and timeout bounds and stable failure codes. Adapters validate transport input before conversion, including fractional numbers and malformed IDs. Rust still enforces the [shared limits](../../crates/bleng-core/src/contract/types.rs) for direct callers.

`pixi run just verify` runs the API parity and snapshot unit tests once through `desktop::tool-test`, compares freshly generated snapshots via `binding::snapshot-compare` and runs `test::facade-contract` against checkout sources. Before the first run, prepare the RN host and Flutter dependencies with `pixi run just react-native::formal-host-install` and `pixi run just flutter::pub-get`. The tests reuse the host's Jest toolchain and run Flutter with `--no-pub`. They do not install packages, launch a device or validate native binaries. Run `pixi run just test::tools` separately for the full Python tooling suite. When a change also touches the peripheral fixtures, choose `test::tools-fixture` instead. It already includes the tool tests. The named Python filters overlap with the full suite.

The Rust, dashboard, facade, React Native host, Flutter, packaging and tooling test recipes print one summary per test process and keep the child output under `.work/logs/`. Recipes invoke Cargo and Gradle directly. Output filters such as `rtk` are optional local tools. Pixi supplies PyYAML for structural workflow checks. Flutter tests reuse prepared dependencies with `--no-pub`. CI streams the Python and dashboard suites directly into the job log. A failed command prints up to 24 lines with failing case names when available. The child exit code determines success. An empty pytest selection returns 5. Use `BLENG_VERBOSE=true pixi run just test::tools lifecycle` for live output. See [tooling discovery](../../tools/tests/README.md) for the targeted commands.

## Package checks

`verify` includes `package::gate`, which runs packaging tests and verifies existing artifacts. It allows an empty `dist/`. For the [layout after v0.3.0](../../README.md#release-downloads), `pixi run just package::smoke` first runs `package::all` to pack React Native, the Tauri guest and Flutter. It installs only the two development npm tarballs from `dist/@blengine/<name>/<version>/`. These keep pnpm's `blengine-` prefix. Check that the guest's generated types resolve without checkout aliases or a separate core package.

[Linux package CI](../../.github/workflows/packages.yml) checks the three development packages for freshness. A separate `BLENG_DIST` isolates `package::tauri-guest` for an export and checksum check without Apple inputs. [Release CI](../../.github/workflows/release.yml) brings in the native artifacts for the full export. Check for six archives (five SDKs and `bleng-desktop-<v>-macos-arm64.tar.gz`), `SHA256SUMS` and `release.json`. Match the CLI archive digest to the macOS job, which probes the standard build's fake MCP handshake and checks that lab flags are absent. Run `package::release-smoke` against the two exported npm archives. Neither npm smoke test exercises the Tauri Rust plugin or native linkage.

[Hosted macOS CI](../../.github/workflows/ci.yml) runs software checks. Both CI and Release build and audit the unsigned Apple package and run `package::apple-smoke` for iOS Simulator and macOS. Keep the full SwiftPM tree in `dist/bleng-apple/<version>/` for local and CI tests. Only the XCFramework ZIP goes into the release as an Apple native SDK archive. Verify that all three release manifests (RN iOS, Flutter iOS, Flutter macOS) pin the same ZIP and checksum. For Flutter, check the generated anchor in both targets. Keep development signing, physical devices and leased RF runs on a private managed Mac. See the [Apple gate map](apple.md).

On macOS, pack matching Flutter and Apple artifacts before `pixi run just flutter::macos-archive-smoke`. It creates a temporary app outside the checkout, builds Debug and Release offline and checks each architecture against the packaged anchor for symbols required by dynamic lookup.

## Lifecycle checks

`pixi run just test::bleng` includes small exhaustive RSSI, GATT rediscovery, subscription and two-link models. They reorder dispatch, cancellation, invalidation, terminal evidence and late callbacks within causal constraints. Two links deliberately reuse characteristic IDs: cancelling or retiring one must not settle the other’s operations or misroute notifications. These models check the production actor, waiters, reservations and publication order, not all BLE operations or thread schedules.

`pixi run just test::offline-stress` runs five explicit in-memory probes: engine owner/connection/held-read cleanup, notification bursts at both the count and byte limits, daemon lease reattachment, Tauri owner reopening at submission capacity and bounded retention of unread subscriptions across GATT sessions. It is separate from `verify` and runs in macOS CI. Checkpoint counts measure logical resources, not OS heap usage or long-duration RF stability. Never run all ignored tests to select these probes.

### Targeted hardware checks

- `pixi run just rf::rust-apple` runs all 21 Layer 1 live macOS CoreBluetooth RF scenes directly in Rust against DK-A/DK-B from `blengine.local.toml`, including dual-DK peer loss (`DK-A` unrequested disconnect while `DK-B` keeps its link), Service Changed rediscovery, LE 2M PHY + large MTU + `WriteWithoutResponse` flow, queued-read cancellation, mid-IO disconnect + `AbortFault`, standing `auto_connect`, and 5 s Apple I/O watchdog retirement.
- `python -m tools.rf probe --surface <rn|flutter|tauri> --platform <android|ios> --probe <pair|overlap|permission>` runs standalone mobile experiments outside the 18-scene `smoke`/`gate`/`full` sequences (two-link survival `pair`, held-read overlap `overlap`, and Android Tauri `BLUETOOTH_CONNECT` revocation `permission`). See [Mobile in-process RF scene lanes](mobile-scene-lanes.md) for the exact pinned CLI/manifest flags.

## Delivery benchmark

Run on an idle host, separately from builds, stress tests and other benchmarks:

    pixi run just test::delivery-bench

The [standalone benchmark](../../crates/bleng-ffi/benches/delivery.rs) uses the in-memory backend and optimized builds. Each row warms up for at least 32 bursts and touches every active stream, times 128 bursts, then measures allocations in a separate 128-burst pass. A burst is 64 advertisements (name, service UUID, 64 manufacturer bytes and 32 service bytes) or 64 notifications of 244 bytes. Multi-link cases rotate one burst at a time across 1, 4, 16 or 64 live subscriptions. Each pull requests at most 1 or 64 items via the batch API. Source, round, order, item count and shutdown resource counts are checked.

CSV throughput is events per second. Percentiles are microseconds from injecting a prepared burst through draining it via the Rust FFI view, including scheduling and validation. Allocation counts and requested bytes per event exclude fixture creation; reallocations count at their full requested size. Peak bytes are the largest estimated net increase in live requested bytes within a burst, **including input preparation**. Counters cover all threads of the benchmark process. These are not RSS, foreign runtime, serialization or radio measurements. Compare repeated runs on the same host and toolchain. This is a diagnostic, not a release threshold.

## Validation tiers

```mermaid
flowchart BT
    T1["L1: Core & Conformance"] -->|"cargo test"| T2["L2: Backend Unit Tests"]
    T2 -->|"host mapping"| T3["L3: FFI, R8 & Snapshots"]
    T3 -->|"api-parity + facade-contract"| T4["L4: Consumers & Fakes"]
    T4 -->|"leased hardware"| T5["L5: Physical RF Suites"]
```

| Change scope | Targeted / offline entry points | Never run implicitly |
|---|---|---|
| Core Rust / contract | `pixi run just test::core`, `test::conformance`, `binding::snapshot-check` | Unrelated hardware RF or destructive clean |
| Platform backends | `cargo test -p bleng-backend-apple` / `bleng-backend-android`, `just ffi::android-bleng-build` | Unleased phone sequences |
| React Native | `just react-native::ubrn-generated-check`, `formal-host-check`, `formal-host-test`, `binding::api-parity` | Unauthorized device install or RF |
| Flutter | `just flutter::gate`, `flutter::consumer-macos-build`, `flutter::macos-smoke`, `binding::api-parity` | Unauthorized device install or RF |
| Desktop / Tauri | `just desktop::web-test`, `tauri::gate`, `desktop::desktop-e2e`, `binding::api-parity` | Live radio scenes without authorization |
| Repo-wide pre-commit gate | `pixi run just fmt`, `just lint`, `just verify`, `just test::tools`, `just docs-check-mermaid` | Physical RF, firmware flashing, code signing |
| Physical device & RF | Explicit leased runs per platform guide below (requires user authorization in current session) | Silent firmware flash, toggling DUT Bluetooth, killing foreign apps |

## Platform and topic guides

- [Apple backend and iOS device validation](apple.md) · [简体中文](apple.zh-CN.md)
- [Android backend and device validation](android.md) · [简体中文](android.zh-CN.md)
- [Desktop daemon and Tauri execution guide](desktop.md) · [简体中文](desktop.zh-CN.md)
- [Mobile in-process RF scene lanes (3×2)](mobile-scene-lanes.md) · [简体中文](mobile-scene-lanes.zh-CN.md)
- [Workspace `.work/` artifact retention policy](workspace-artifacts.md) · [简体中文](workspace-artifacts.zh-CN.md)
- [Testing reports ledger](reports/README.md) · [简体中文](reports/README.zh-CN.md)
