# Desktop: the Apple backend link for the window, and the duplicate it exposed (2026-11-27)

Follows [`2026-11-27-desktop-apple-backend-handoff.md`](2026-11-27-desktop-apple-backend-handoff.md)
(Rust-side handoff) and [`2026-11-27-desktop-tauri-plugin.md`](2026-11-27-desktop-tauri-plugin.md)
(the window). This slice actually **built and linked** the real Swift `AppleBleBackend` into
both desktop binaries, found that the obvious link is wrong, and made the wrong link a build
error. Candidate evidence for `PLAN.md` §5.7 / Phase 7. It is **not** RF evidence and it does
not touch the mobile ABI or any API snapshot.

Environment: macOS arm64, Swift 6.4.2, Xcode SDK 27.2. Staging from the current worktree
(5 Rust targets: `aarch64-apple-ios`, `aarch64-apple-ios-sim`, `x86_64-apple-ios`,
`aarch64-apple-darwin`, `x86_64-apple-darwin`).

## What the first link did

Building `bleng-desktop-window` with `--features apple-backend` against the **static** staged
package (`apple-production`) succeeded — and emitted a `#[warn(linker_messages)]` with
dozens of diagnostics:

```text
ld: duplicate symbol '_uniffi_blehub_fn_method_blebackend_create_bond' in:
    …/deps/libblehub_desktop_host-*.rlib[134](blehub-*.cgu.07.rcgu.o)
    …/deps/libblehub-9c902fe990516e4c.rlib[38](blehub-*.rcgu.o)
ld: duplicate symbol '_rust_eh_personality' in:
    …/libstd-*.rlib[4](std-*.rcgu.o)
    …/deps/libblehub_desktop_host-*.rlib[170](std-*.rcgu.o)
```

The static Apple package ships `libblehub_uniffi.a`, which is a **complete copy of the Rust
image** (`blehub` + uniffi scaffolding). The desktop binary already links `blehub` as an
rlib, so the final link had two definitions of every `uniffi_blehub_*` symbol and of the
Rust runtime's own symbols. `ld` keeps one of each, but the static copy's ticket registry and
the binary's `BackendHandoff` registry are *different statics*: whether the handoff works
becomes a linker-ordering accident, not a property of the design.

Two consequences:

1. `tools/desktop_apple_link.py` **passed** on that binary. It checks that the launcher and
   `deliver_backend` symbols exist and that no `libblehub_uniffi.dylib` is linked; static
   duplication is invisible to it. The gate was necessary but not sufficient.
2. The archived handoff report's open question ("if the generated package embeds its own
   Rust static library … the linked artifact must be checked") is now **answered: it does**.

## The fix

The desktop direction is the reverse of the RN direction: Rust owns the process, so Swift must
contribute *no* Rust code.

- `tools/apple/package_uniffi.py` now stages a second, bindings-only package next to the
  static one: `.work/staged/apple-production-bindings`, containing
  - `Sources/BleHubUniFfi/blehub.swift` (the generated bindings),
  - `Sources/blehubFFI/include/{blehubFFI.h,module.modulemap}` (the C surface),
  - `Sources/blehubFFI/empty.c` (SwiftPM refuses a header-only C target: without it `libtool`
    fails with `Build input file cannot be found: … blehubFFI.o`),
  - a `Package.swift` with a `blehubFFI` target and **no** `binaryTarget`.
  It is derived from the same run that produced the archive, so bindings and archive cannot
  drift, and it is written for the production flavor only. A unit test asserts the package
  contains no `.a`/`.xcframework` and that a stray archive in the headers fails closed.
- `crates/bleng-host/build.rs` **refuses** a package that contains
  `BleHubUniFfiNative.xcframework`, with a message naming the bindings package. Passing the
  static package is now a build error instead of a binary that merely looks linked.
- `platforms/apple/Package.swift` needed no change: the bindings package exposes the same
  product and target names, so only `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` differs.
- `just/desktop/mod.just` defaults that variable to the bindings package (`apple_bindings`),
  fails closed if the staging is missing, and adds `apple-window-build` /
  `apple-window-verify` / `apple-window-gate` for the window binary.
- `just/apple/mod.just`'s `prepare` is unchanged: staging both packages is now what
  `package_uniffi` always does.

iOS/RN is untouched: it keeps the static package, where an archive is the right answer.

## Evidence

| Command | Result |
|---|---|
| `pixi run -e apple-ci python -m tools.apple.package_uniffi` | static **and** bindings package staged; `apple_uniffi_component_symbols=passed`, `apple_xcframework_slices=passed` |
| `pixi run just desktop::apple-window-gate` | links with **no** `duplicate symbol` and no `linker_messages`; then `verified Apple backend linkage: …/.work/cargo-target/debug/bleng-desktop-window` |
| `pixi run just desktop::apple-gate` | same two steps for `.work/cargo-target/debug/bleng-desktop` |
| `otool -l <binary> \| grep LC_RPATH` | `path /usr/lib/swift` on both binaries |
| `python -m tools.desktop_apple_link verify <pre-fix binary>` | exit 1, `unresolvable @rpath dependency … libswift_Concurrency.dylib` |
| `pixi run python -m unittest tools.test_desktop_apple_link` | 10 passed (rpath coverage included) |
| `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH=…/apple-production cargo build …` | **fails** in `build.rs`: “is the static-archive UniFFI package … would duplicate every uniffi symbol” |
| `nm -gU .work/cargo-target/debug/bleng-desktop \| grep -cE '_uniffi_blehub_\|_bleng_desktop_apple_launch_backend'` | 117 (116 uniffi exports + the launcher) |
| `otool -L .work/cargo-target/debug/bleng-desktop-window` | no `libblehub_uniffi` / `libbleng_uniffi`; WebKit/AppKit/swift as expected |
| `grep -a -o 'assets/index-[A-Za-z0-9_-]*\.\(js\|css\)' .work/cargo-target/debug/bleng-desktop-window` | the names Vite emitted (nothing before the `custom-protocol` fix) |
| `cargo check --manifest-path examples/desktop/tauri/Cargo.toml --no-default-features` | **fails** in `build.rs`: “must be built with the `custom-protocol` feature … embeds `frontendDist` nowhere” |
| `pixi run -e apple-ci python -m unittest tools.apple.test_package_uniffi` | 10 passed (2 new) |
| `npm run typecheck` / `npm test` (ui) | clean; 13 passed |
| `pixi run just fmt` / `pixi run just lint` | clean (`cargo clippy --workspace … -D warnings`, ruff, just) |
| `cargo test -p bleng-session -p bleng-host`, `cargo test --manifest-path integrations/tauri-plugin-bleng/…` | unchanged, green (fake path unaffected) |

The duplicate-symbol evidence is the *before* state, reproduced by pointing the same two
builds at `apple-production`; it is not a claim about the fixed binaries.

## Third bug: the binary aborted at launch

Even after the link was single-owner, the window died before drawing anything:

```text
dyld[23155]: Library not loaded: @rpath/libswift_Concurrency.dylib
  Referenced from: …/bleng-desktop-window
  Reason: no LC_RPATH's found
```

`libswift_Concurrency` is the only Swift runtime dylib with an `@rpath/` install name; the
others (`libswiftCore`, `libswift_StringProcessing`, …) use absolute `/usr/lib/swift/…`
paths that resolve from the dyld shared cache, and the binary had no `LC_RPATH` at all
because a static Rust link does not add one.

Fix: the final link adds `-Wl,-rpath,/usr/lib/swift` (what Xcode does for Swift binaries).
A library's build script cannot pass link args to a downstream binary, so the flag is stated
in each binary crate — `examples/desktop/tauri/build.rs` and `examples/desktop/cli/build.rs` —
plus `crates/bleng-host/build.rs` for its own test binaries, each with a comment pointing at
the others.

`tools/desktop_apple_link.py` now checks this class too: every `@rpath/…` dependency must be
covered by an `LC_RPATH` (resolved `@executable_path`/`@loader_path`, file on disk, or under
`/usr/lib/swift/`, where the shared cache lives). On the pre-fix binary the gate fails with

```text
unresolvable @rpath dependency (the binary would abort at launch): @rpath/libswift_Concurrency.dylib
```

and on the fixed ones it passes. This is why the gate inspects the binary rather than the
build log: the link succeeded both times.

## Fourth finding: the window opened blank

With the link finally loading, the window appeared with no content. The binary was the
reason, not the UI:

```text
$ grep -a -c "assets/" .work/cargo-target/debug/bleng-desktop-window
0
$ grep -a -c "CS00uN"  .work/cargo-target/debug/bleng-desktop-window      # the bundled CSS name
0
```

No frontend was embedded at all. `tauri::is_dev()` is `!cfg!(feature = "custom-protocol")`,
and in "dev" mode Tauri **does not embed `frontendDist`** — it points the webview at
`devUrl` (`http://localhost:5173`), where nothing was listening. A plain `cargo build` with
no `custom-protocol` therefore produces a blank window instead of an error.

Behind that sat a second, independent bug: `tauri.conf.json` had
`frontendDist: "../../ui/dist"`, which from `examples/desktop/tauri` resolves to `apps/ui/dist`
(one `..` too many). Dev mode never reads the path, so the typo stayed invisible until the
feature was enabled, when `generate_context!` panicked with
"The `frontendDist` configuration is set to `../../ui/dist` but this path doesn't exist".

Fixes:

- `custom-protocol` is a **default feature** of `examples/desktop/tauri`, and its `build.rs`
  panics by name when it is missing — the failure mode is silent, so the build must refuse
  it. The UI's dev loop is the daemon's browser carrier, not a Tauri dev server.
- `frontendDist: "../ui/dist"`, with `beforeDevCommand`/`beforeBuildCommand` corrected to
  `npm --prefix ../ui …` (Tauri resolves those from the config directory).
- `App.tsx` no longer shows the "no token in the URL" banner inside a webview: the plugin
  carrier has no token by design, and the banner is daemon-only (`!token && !isTauri()`).

Evidence after the fix: the binary contains `assets/index-*.css` and `assets/index-*.js`
(the names Vite emitted), `otool -l` shows one `LC_RPATH`, and the UI still passes
`tsc` + 13 unit tests.

This is now a gate instead of a manual discovery: `tools/desktop_window.py`
(`just desktop::window-verify`, part of `desktop::tauri-gate`) requires the built binary to
carry a posted `assets/*.js`. It failed with

```text
no script asset embedded — the binary was built in Tauri dev mode (missing the
`custom-protocol` feature): the window would open blank
```

on the pre-fix binary and passes on the current one (3 script assets: the entry plus the two
lazy Tauri API chunks). 6 unit tests cover the tool, including "`index.html` alone is not
evidence".

## Two recipe bugs this exposed

Running the recipes for the first time (they had only been exercised as direct `cargo`
commands) found two path bugs, both now fixed in `just/desktop/mod.just`:

1. **Working directory.** `just` runs a module's recipes from the module's own directory, so
   `cd examples/desktop/ui` failed. The module now sets `working-directory := "../.."`, like
   `just/apple/mod.just` already did.
2. **Target directory.** `pixi run` exports `CARGO_TARGET_DIR=.work/cargo-target`, so the
   build wrote the binary there while the verify step looked in
   `examples/desktop/tauri/target/debug/` — and happily verified a *stale* binary. Recipes now
   resolve binaries through `CARGO_TARGET_DIR`, and `host/build.rs` rejects a relative
   `BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` (build scripts do not run from the repository root).

Only the fixed forms are recorded in the evidence table above; the stale-binary run is
not evidence of anything.

## What is still not proven (human/device only)

- **Rendering**: the assets are embedded and the `dyld` problem is fixed, but nobody has yet
  seen the window draw the dashboard. The next human run answers it.
- **Runtime handoff**: that a launched window's Swift `AppleBleBackend` reaches the Rust
  supervisor through `deliver_backend`. It is now structurally single-owner, but only running
  it can prove the crossing.
- **TCC attribution**: the binary must be the responsible process for Bluetooth
  authorization; a terminal-launched child is not.
- **Signing/keychain** and any radio behavior (scan/connect/GATT) on a real controller.
- No bundling: `bundle.active = false`, no icon set beyond the window icon.
