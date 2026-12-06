# Tauri mobile cross-check (plugin crate)

Date: 2026-11-28. Scope: does `integrations/tauri-plugin-bleng` compile for Tauri's mobile
targets? No app, no platform backend, no device.

## What was run

```sh
cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --target aarch64-apple-ios --lib
cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --target aarch64-linux-android --lib
```

Toolchain: the **host** stable toolchain (`cargo 1.98.1`, `rustc 1.98.1`), because the pinned pixi
toolchain (1.95.0) ships std for `aarch64-apple-darwin` only. Both commands finished:

| Target | Result | Wall time |
|---|---|---|
| `aarch64-apple-ios` | `Finished dev profile` — 0 errors (one pre-existing `bleng-supervisor` dead-code warning) | 32.9 s |
| `aarch64-linux-android` | `Finished dev profile` — 0 errors (same warning) | 13.4 s |

Then the new host-app skeleton (`examples/tauri-mobile`, `run()` + `init_deferred()` only):

```sh
cargo check --manifest-path examples/tauri-mobile/Cargo.toml --lib --bins            # aarch64-apple-darwin
cargo check --manifest-path examples/tauri-mobile/Cargo.toml --target aarch64-apple-ios      --lib
cargo check --manifest-path examples/tauri-mobile/Cargo.toml --target x86_64-apple-ios       --lib
cargo check --manifest-path examples/tauri-mobile/Cargo.toml --target aarch64-linux-android  --lib
```

| Target | Result | Wall time |
|---|---|---|
| `aarch64-apple-darwin` (lib + bin) | `Finished` — 0 errors | 21.8 s |
| `aarch64-apple-ios` | `Finished` — 0 errors | 0.8 s (deps warm) |
| `x86_64-apple-ios` (simulator) | `Finished` — 0 errors | 17.1 s |
| `aarch64-linux-android` | `Finished` — 0 errors | 13.0 s |

`desktop::mobile-check <target>` / `desktop::mobile-app-check <target>` are the pinned-toolchain
entry points. Both fail closed (exit 1, printing `rustup target add …`) rather than reporting a
pass this toolchain cannot produce.

## What it proves

- The plugin's Rust side — the 26 typed commands, `HostState`, the `Channel` lanes, `init` /
  `init_deferred` / `deliver_backend` — has no desktop-only assumption that blocks a mobile build:
  no `cfg(unix)` socket, no `std::process`, no path assumptions.
- `tauri` 2.12.7, `tauri-plugin` 2.7.4 and the whole dependency graph build for iOS and Android
  with this crate's feature set (`dev-fake-backend`, no `apple-backend`).
- `bleng-host`/`bleng`/`bleng-supervisor`/`bleng-protocol`/`blehub` all compile for both targets,
  so the composition root is portable in fact, not only by design.

## What it does not prove

- **No runnable app**: there *is* a host-app skeleton (`examples/tauri-mobile`) with
  `tauri::mobile_entry_point` and `init_deferred()`, and it compiles for the four targets above —
  but there is no generated Xcode/Gradle project, no `Builder::android_path`/`ios_path` glue, and
  no bundle.
- **No backend delivery**: nothing calls `deliver_backend`, so on a device every command would
  *wait* by design (that is `init_deferred`'s contract, not a hang bug).
- **No device**: nothing was installed, launched, granted a permission or exercised a radio. This
  says nothing about runtime behaviour, and it is not RF evidence.
- The check is a **candidate** result on the host toolchain; it is not the pinned toolchain's, and
  it must be re-run in the mobile lane before "mobile support" means anything.

## Addendum (2026-11-28, later the same day)

The skeleton's Rust side is now more than `init_deferred()`: it exports
`install_owner(app, backend, label)` — `Host::assemble_with` + `tauri_plugin_bleng::deliver_backend`
— and three `tauri::test::MockRuntime` tests pin the delivery contract (first accepted, second
refused with `owner_active`, post-shutdown refused with `closed`). `pixi run just desktop::mobile-test`
runs them; the three cross-checks above were re-run after the change and still finish. Nothing about
the platform half (Swift/Kotlin, prompts, device) changed, so the "What it does not prove" list
stands. The exact platform call graph and the human `tauri ios/android init` steps are in
[`docs/research/integrations/tauri-mobile-bootstrap.md`](../../../research/integrations/tauri-mobile-bootstrap.md).

## Next slice

1. A mobile host app (the place the platform bootstrap lands), on the deferred path:
   iOS Swift that creates a `CBCentralManager` and delivers a `Host` through the existing
   `BackendAssembly` ticket + `deliver_backend`; the Kotlin equivalent on Android.
2. `pixi run just desktop::mobile-check aarch64-apple-ios` green *in the pinned toolchain* (needs
   std for the target in it).
3. A device pass: install, approve the Bluetooth prompt, one scan, one connect, one read.
