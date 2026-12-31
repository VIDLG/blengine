# BLEngine 0.6.0 · native MCP candidate · 2027-01-01

[English](2027-01-01-mcp-native.md) · [简体中文](2027-01-01-mcp-native.zh-CN.md)

Local macOS arm64 `rc-0.6.0-05`, based on `06efcb8` plus the pending desktop changes. This supersedes the [earlier CLI](2027-01-01-desktop-cli.md) for the new `ble_*` names, startup grants and wire v13. Not a GitHub binary, ABI freeze or distribution signing claim.

| Item | SHA-256 |
|---|---|
| Extracted `bleng-desktop` | `f56c6af63838aef582beaeb4fdd1b173c7b2bd2b264124efc03e5022507aa054` |
| CLI tarball | `b6d1470f1cc66740563a60e4224c94bb950f0adb12a9c602748e7b0c7f399122` |
| Six-archive `release.json` | `c0c34374239be2fcf7d7a0afb0a0615598e85bae23d9d58753853e2ef0ed3118` |

- The preceding candidate (`rc-0.6.0-04`) rebuilt Apple and Android after correcting initialization failure ordering. Its 21 direct Rust Apple scenes passed. Those five SDK archives are byte-identical here. The six existing [mobile bundles](../2026-12/2026-12-31-0.6.0-candidate.md) were replayed by the separate developer extension, not rerun; no new claim about iOS delivery after a rejected disable.
- `pixi run just verify`: 1,117 Rust tests passed, 28 ignored; Dashboard 185, RN/Tauri/Flutter facades 140/79/80, packaging 203, six reviewed snapshots unchanged. `test::tools-fixture` 1,104, `desktop::desktop-e2e` 27, `test::offline-stress` 5. A prior overlapping Dashboard rebuild and CLI test temporarily removed embedded assets; sequential rebuild and desktop tests passed.
- `test::agent`: seven standard stdio tests, six extension unit tests, eight developer stdio tests. The pinned production build also passed the seven release-mode tests. `package::stale-strict`, complete export verification, checksums and 83 installation tests passed. The official MCP client negotiated 2025-11-25 and validated schemas for 3 default tools, 5 scan-only, 18 explicit fake, 19 with writes. Developer-only tools brought the all-enabled count to 28; conformance job and retained request replay passed.
- DSH 0.2.2-rc.2 composed all four patches. Its bundled MCP client used the extracted CLI with the Apple example and DK-A service from the frozen profile. After `nrfix gatt` confirmed this link: RSSI, link queries, cached discovery equality, characteristic and descriptor reads, disconnect and confirmed close passed without write/subscription grants. A separate fresh lease with both grants exercised the default Apple source, five characteristics, duplicate write ticket recovery, random-byte readback, notification across cached GATT lookup, unsubscribe and checked shutdown.
- Same pinned [nrfix inputs](../2026-12/2026-12-31-0.6.0-candidate.md#candidate-identity). Fresh inspections confirmed clean idle, unchanged images, profiles and handles, generations A 320 → 321 → 322, B 4 → 4. No flash, model inference or native Zed UI run.
