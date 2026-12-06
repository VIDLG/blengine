# Desktop is Apple-Rust only; the RN↔Tauri operation table is a gate

Date: 2026-12-01. Candidate facts for one change: the Swift Apple backend left the desktop lanes,
and the React Native and Tauri command surfaces are now compared mechanically.

## What changed

The desktop lane (CLI/daemon, Tauri workbench, quickstart, bundle) builds
`platforms/apple-rust` through `bleng-host`'s `apple-rust-backend` feature. There is no second
Apple path, no Swift toolchain, no UniFFI staging and no backend handoff on macOS.

Deleted in the same change:

- `platforms/apple-host/` (the SwiftPM launcher);
- `crates/bleng-host/{build.rs,apple.rs}`; `BackendChoice::Apple`, `ProviderError::{AppleLaunch,
  AppleHandoff}`; the `apple-backend` feature in every crate;
- `blehub::assembly`'s `BackendHandoff`, `deliver_backend`, `take_delivered_backend`,
  `cancel_backend_handoff`, `dispose_cancelled_backend` and their six tests;
- `tools/desktop_apple_link.py` + its test, and `tools/tauri_mobile/ios_apple_link.py` + its test
  (its target package no longer exists);
- the `nm`/`otool` single-symbol-owner gates (`desktop::apple-gate`, `tauri::apple-window-verify`)
  and every `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` reference in `just/`.

Feature-less and Apple-linked builds can no longer overwrite each other:

| Product | Target directory |
|---|---|
| CLI (`bleng-desktop`) | `.work/cargo-target/apple-rust` (`desktop apple-rust-build`) |
| workbench window | `.work/cargo-target/tauri-apple-rust` (`tauri apple-window-build`) |
| quickstart | `.work/cargo-target/quickstart-apple-rust` (`tauri quickstart-apple-build`) |

`tauri::workbench-run apple` and `tauri::quickstart-run apple` resolve the binary from the
Apple-linked directory; `fake` keeps the shared one. Two recipes that built the same feature into
two directories (`apple-window-build` / `apple-rust-window-build`) were merged.

## Defect this round found and fixed

A scene shuts the owner down itself and writes the resource snapshot into its receipt; the app's
`RunEvent::Exit` hook then calls `shutdown` again. The receipt said `{"callbacks": 0}` while stderr
printed `bleng: resources at exit: {}` — the second call answered with an empty map, which cannot be
told apart from "nothing was proven".

Both entry points (`commands::shutdown` and `tauri_plugin_bleng::shutdown`) now go through one
`HostState::retire`, which records the first snapshot and repeats it for a redundant call. The
plugin test asserts equality instead of emptiness, and the scene run now prints
`{"callbacks": 0}`.

## The RN↔Tauri parity gate

`tools/api_parity.py` holds the mapping as data: every RN capability method
(`specs/*.nitro.ts`) → the Tauri command that serves it, or a reason it has no command (model
accessor, lane ended by not pulling). `ADAPTER_ONLY` names the one command with no RN counterpart
(`status`: a webview needs a synchronous snapshot after a reload). `tools/tests/test_api_parity.py`
fails when either surface gains an operation the table does not name, when a row points at a
command that no longer exists, or when an "aligned" row's snake_case name drifts.
`just desktop api-parity` runs it; `tauri::gate` includes it.

Writing the table immediately caught three rows that would have been misclassified: `beginStop` →
`begin_scan_stop`, `beginDisable` → `begin_disable_subscription` (the command names the capability,
the RN object already is it) and `Connect.cancel` → `cancel_operation` (RN's per-capability cancel
is the one shared cancel).

## Validation

Offline gates, all on this tree:

| Command | Result |
|---|---|
| `pixi run just fmt`, `pixi run just lint` | clean |
| `pixi run just verify` | `cargo test --workspace` 807 passed / 4 ignored; clippy clean; 3 API snapshots verified; freeze inventory fresh; 98 packaging tests; `dist_packages=5 verified=5` |
| `pixi run just tauri gate` | green (includes `api-parity`, window asset check, plugin tests) |
| `pixi run just react-native tools-test` | 1208 passed, 21 skipped, 3868 subtests |
| `pixi run just docs-check-mermaid` | 30 diagrams in 385 files |
| `pixi run just desktop test` | 88 passed / 1 ignored (11 suites) |
| `pixi run just desktop check-apple` | `cargo check -p bleng-host --features apple-rust-backend --all-targets` |
| `pixi run just package stale` | `fresh=5 stale=0` after rebuilding `dist/bleng-android` from the staged Maven repo and re-exporting `release/` |

Real RF on the Mac's own controller, through the new default path and its own target directory:

```text
just tauri radio-fixture a          # one attested session, persistent advertising
just tauri apple-rust-scene-radio radio-ready
# scene radio-ready: passed (7 steps, 503 ms) — resources at exit: {"callbacks": 0}

just tauri apple-rust-radio-scenes  # one fixture process, five plans
# radio-connect      passed (12 steps, 1222 ms)
# radio-gatt         passed (15 steps, 1567 ms)
# radio-io           passed (16 steps, 7027 ms)
# radio-write-commit passed (18 steps, 2053 ms)
# radio-reconnect    passed (14 steps, 1886 ms)
# every line: bleng: resources at exit: {"callbacks": 0}
just peripheral nrf52840-stop
```

## What is not claimed

- iPhone RF through `blehub-apple` still needs the signed phone; the Swift Apple backend therefore
  stays on the RN iOS lane until that sequence passes there. The deletion list for that half is
  [`backend-ffi-seams.md`](../../../docs/research/cross-cutting/backend-ffi-seams.md) §5.
- Windows/Linux remain deferred.
- The Apple artifact consumers (`tests/consumers/apple/**`) and `just apple prepare` still stage the
  Swift backend; they cover the RN iOS ABI, not the desktop lane.
