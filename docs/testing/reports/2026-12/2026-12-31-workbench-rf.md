# 2026-12-31 · React Strict DOM workbench and nrfix DK candidate on hardware

[English](2026-12-31-workbench-rf.md) · [简体中文](2026-12-31-workbench-rf.zh-CN.md) · [Artifact and session pins](2026-12-31-workbench-rf.json)

## Scope

BLEngine 0.5.3 based on `8e79165`, nrfix 0.3.1 based on `72d72c4`, both with uncommitted changes. These are **not** the published binaries. Host: macOS 27.2.1, Xcode 27.2, one USB Android API 36 arm64 phone, one wired iOS 27.2.1 iPhone and two configured nRF52840 DKs. No sniffer, radio toggles or system-interruption tests. This is RF evidence for these candidates, not ABI freeze, host approval or a release.

`rf-live-20261231-01` identifies the private run under `.work/`. The [index](2026-12-31-workbench-rf.json) records APK or signed app-tree and `session.json` SHA-256 for each complete attempt. The post-mobile source inventory digest is `eecbc471821b7522f8e9a9adf90d5f12db3bc6a9c5a7feaf97c13759345b5d3b`. Only the Apple RF test changed before the extended direct run. No local device identifiers, signed apps or raw logs are included here.

| Input | SHA-256 |
|---|---|
| Release nrfix CLI | `91b9078b950dc524aaf5dd56caf8c3deaaf248e78e3e3cdfb346e5f88b835c4c` |
| SWD worker | `d4776e253f749cc150d2f5faef2527f4872cf8346ffa0300406bcd20ba399956` |
| DK source snapshot | `13d0f317667f8dd2fa3460c6a1c3a37a9881f9d0cfaabd8a364a3ceb3c602486` |
| A manifest | `52fd6b7332eef1e9ba9693f91d5c665e8bdc6beea568ac0dcfdbd9ce674a6925` |
| B manifest | `1b045ba10f873f2082947aa7fd62073f666a6c8aa8411a3e2faf2d502e3102c1` |
| A live image | `69fe8e0a34223ebc969bcdb059851ec0e685216257217da6a70cfea329046e45` |
| B live image | `b34443efcb134499ca14e87e1f8b4b31edf610ce9ddef699afa46305ee6e4ae3` |

## Execution and results

Both previous images matched the [December 25 candidate](2026-12-25-0.5.3-release-rf.md). Each approved A/B profile was rebuilt twice, checked for identical ELF and BIN, then flashed sequentially under fresh leases with `nrfix flash`. Full-span readback (181,320 bytes each), reboot inspection, ten dynamic handles per board and `pixi run just peripheral::nrf52840-multi-readiness` passed. The reviewed Python wheel was unchanged.

`pixi run just rf::rust-apple hardware_apple_` with the pinned CLI and both manifest pins passed **21/21** before and again after strengthening [two existing scenes](../../../../tests/rf-rust/tests/apple_hardware.rs). The extended run checked a captured read abort (ATT `0x0E` and successful same-link read), and two delayed Write Commands: the 200 ms operation finished first, neither completed before its board-clock lower bound, and the 1200 ms value read back. This is not a latency guarantee. Extended test source SHA-256: `e49e3b561d50371a72b7c2929600b3f81737e9f7bde6c8cf30c5d22e3dc7ad0c`.

Each row used `pixi run just rf::sequence SURFACE PLATFORM --tier full` with the [managed admission arguments](../../mobile-scene-lanes.md), DK-A, a fresh phone session and a new output directory. Durations are monotonic wall seconds for the sequence command, excluding subsequent replay. RN and Flutter used Android R8 release APKs, Tauri used its debug workbench APK. All three iOS hosts used development-signed release builds. Android installation used ordinary shell; root was scoped to test-host permission handling and IPC. The iOS pre-install release path checked the specific test bundle and installed directory under lease, not a process name alone.

| Attempt | Sealed | Seconds | DK-A generation | After rejected CCC disable |
|---|---:|---:|---|---|
| `rn-ios-full-02` | 18/18 | 179.0 | 37 → 55 | unverified |
| `rn-android-full-03` | 18/18 | 221.2 | 55 → 73 | value received |
| `flutter-android-full-01` | 18/18 | 219.2 | 73 → 91 | value received |
| `tauri-android-full-01` | 18/18 | 222.5 | 91 → 109 | value received |
| `flutter-ios-full-01` | 18/18 | 176.0 | 109 → 127 | unverified |
| `tauri-ios-full-01` | 18/18 | 182.0 | 127 → 145 | unverified |

All six phone sessions released without cleanup errors. `pixi run just rf::verify DIR` independently verified each session: 108 distinct child runs in the prescribed order. The [CCC probe](../../../../tools/rf/observations/subscriptions.py) explicitly permits an unverified outcome: **continued delivery after the rejected disable was not established on iOS**. Both boards finished the extended direct run idle with unchanged images, profiles and handles; generations A=166, B=2.

## Failures retained

- `rn-android-full-01` failed after 15 sealed and individually verified children. The six app phases of `ccc-disable-reject` passed, but after `finished` the fixture CLI exited with `operation deadline reached` before its closing inspection arrived. Phone cleanup succeeded. No top-level session was sealed. The same-candidate single-scene retry `rn-android-ccc-disable-02` was refused with `Busy`. A nonpersistent board can be idle while still owned; the exact timeout site is unresolved. No forced reset, takeover, timeout increase or evidence splicing. The original 300 s lease window was allowed to elapse before subsequent runs.
- `rn-ios-full-01` refused a running test host before installation; the lease released. A new attempt used `--release-before-install` only for the identified test host. A different installation with the same executable name was not a release target.

## MCP cross-check

The official Python MCP client called the local [stdio adapter](../../../../tools/agent/README.md) with six operator-provided aliases. `lab_verify_evidence` verified all six real sessions; `lab_compare_runs` found the same scene order for RN iOS and Android, correctly reporting different targets. `hostGate` remained `not_assessed`. Local diagnostic timings: initialize plus list 272.9 ms once, `lab_list_scenes` median 1.04 ms (20 calls), cold-process RN Android `lab_verify_evidence` median 158.3 ms (5 calls). No DSH model session, network inference or Rust MCP benchmark was run.
