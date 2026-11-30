# Desktop Apple backend handoff (macOS)

- Date: 2026-11-27
- Scope: wire the production Swift `AppleBleBackend` into the first-party Rust
  desktop host (`examples/desktop`) so `blehub --backend apple` can exist without
  making Swift the process owner.
- Status: Rust-side handoff, tests, gated provider wiring, Swift launcher source
  and API snapshots are landed. The Swift link and the actual radio run are **not**
  executed here (staging + TCC + signing are human-only). No RF evidence.

## Problem

There was no Rust→Swift link at all; every Apple integration was Swift-driven.

- `attach_backend(ticket, backend)` is the only cross-language backend entry and
  it **builds a `BleHub`** with the sink given to `BackendAssembly::new`.
- BLeng needs the raw backend: `Bleng::assemble_backend(backend)` builds its own
  Hub internally (`crates/bleng/src/runtime/backend_port.rs`). `attach_hub` is
  `#[cfg(test)]` only.
- Therefore the Hub produced by `attach_backend` cannot feed BLeng, and a
  Swift-driven `Supervisor` would make Swift own the process instead of the Rust
  `blehub` binary.

## Decision

Add a **backend-only sibling** of `attach_backend` in the same assembly registry:

```text
Rust: BackendHandoff::new()                    // ticket
  -> Swift @_cdecl bleng_desktop_apple_launch_backend(ticket)
  -> Swift creates AppleBleBackend
  -> Swift calls Rust deliver_backend(ticket, backend)
  -> Rust: handoff.take() -> Arc<dyn BleBackend>
  -> Bleng::assemble_backend(backend)          // then Supervisor, unchanged
```

`bleng` and `bleng-supervisor` stay in the path unchanged; `blehub` gains one
exported function and one Rust-only guard type. The registry, ticket namespace
and one-shot cancellation discipline are shared with `BackendAssembly`, not
duplicated.

## ABI impact (reviewed)

- `crates/blehub/src/assembly.rs`: `#[uniffi::export] fn deliver_backend(u64,
  Arc<dyn BleBackend>) -> Result<(), BleHubError>` and the Rust-only
  `BackendHandoff { new, ticket, take }` (`must_use`, `Drop` cancels/disposes).
- `api-snapshots/rust.txt`: `BackendHandoff` added. The snapshot tool tracks
  types/members, not free functions, so `kotlin.txt`/`swift.txt` are unchanged;
  the generated Kotlin/Swift do contain `deliverBackend` (verified by inspection).
- ABI remains unfrozen; this change was approved by the user as the desktop
  backend foundation.

## Changes

- `crates/blehub/src/assembly.rs` — handoff + delivery + cleanup arms.
- `crates/blehub/src/lib.rs` — re-export `BackendHandoff`, `deliver_backend`.
- `crates/blehub/src/tests/assembly_tests.rs` — 6 new handoff tests.
- `crates/bleng-host/src/provider.rs` — `Apple` routes to the linked launcher;
  new `AppleLaunch`/`AppleHandoff` errors.
- `crates/bleng-host/src/apple.rs` — `unsafe extern "C"` launcher + `BackendHandoff`.
- `crates/bleng-host/build.rs` — std-only; no-op unless `apple-backend` on macOS;
  builds/links `platforms/apple` only when `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` is set.
- `crates/bleng-host/Cargo.toml`, `examples/desktop/cli/Cargo.toml` — feature
  `apple-backend` (off by default; default builds never need a Swift toolchain).
- `platforms/apple/Sources/BleHubApple/AppleDesktopLauncher.swift` — `@_cdecl`
  entry that creates `AppleBleBackend` and calls `deliverBackend`.
- `tools/desktop_apple_link.py` + `tools/test_desktop_apple_link.py` —
  mechanical single-symbol-owner check over the linked binary (`nm`/`otool`):
  requires the launcher and `deliver_backend` symbols and rejects a second
  `libblehub_uniffi`/`libbleng_uniffi` runtime; fails closed.
- `just/desktop/mod.just` — `apple-build`, `apple-verify`, `apple-gate`, `tool-test`.
- `api-snapshots/rust.txt` — updated.

## Verified (exact)

- `cargo test -p blehub --lib assembly` — 22 passed (6 new handoff tests).
- `cargo check -p bleng-host -p bleng-session --all-targets` — ok.
- `cargo check -p bleng-host --features apple-backend --all-targets` —
  type-checks; `build.rs` warns that the staging env is unset (link not attempted).
- `cargo clippy -p blehub [...] --no-deps -- -D warnings` — clean.
- `cargo clippy -p bleng-host -p bleng-session [...] --no-deps -- -D warnings` — clean.
- `cargo fmt -p blehub -p bleng-host -p bleng-session -- --check` — clean.
- `pixi run python -m tools.api_snapshots check` — verified 3.
- `pixi run python -m tools.api_snapshots check --bleng` — verified 6.
- `cargo test -p bleng-host` and `bleng-desktop doctor/scan --backend fake` —
  still pass (fake path unaffected).
- `pixi run python -m unittest tools.test_desktop_apple_link -q` — 7 passed.
- `pixi run ruff check tools/desktop_apple_link.py tools/test_desktop_apple_link.py`
  — pass.
- `python -m tools.desktop_apple_link verify target/debug/bleng-desktop` on the
  fake-linked binary — exit 1 (missing launcher and `deliver_backend` symbols),
  i.e. the gate inspects a real macOS binary and fails closed as intended.

## Not verified (remaining gates — human/device)

> Updated 2026-11-27: the Swift link and the single-symbol-owner check have since been
> executed for both desktop binaries, and they exposed a duplicate-symbol defect in the
> obvious (static-package) link. See
> [`2026-11-27-desktop-apple-window-link.md`](2026-11-27-desktop-apple-window-link.md). The
> items below stay open except for the first two, which that report covers.

- **Swift link**: `crates/bleng-host/build.rs` was not executed against a staged
  `platforms/apple` package here; `--features apple-backend` builds/links only
  with that staging.
- **Single symbol owner**: the check exists (`desktop::apple-verify`, which runs
  `nm`/`otool`), but it has **not** been run on a real Apple-linked binary. If the
  generated `BleHubUniFfi` package embeds its own Rust static library, a second
  registry would make `deliver_backend` see an unknown ticket; the linked artifact
  must be checked with the staging present, not assumed from the source graph.
- **TCC attribution**: the binary must be the responsible process for Bluetooth
  authorization (LaunchAgent/independent app), not a terminal-launched child.
- **Signing/keychain** and any real scan on a Mac controller remain human-only.

## Notes

`TODO`-free by design: `--backend apple` without the feature/staging returns the
typed `NotLinked` error rather than silently selecting the fake.
