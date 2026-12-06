# RN Android: owner lifetime moves into the image (2026-12-03)

The Android bridge kept two unrelated things in one C++ translation unit: installing the ubrn JSI
bindings (which only C++ can do) and retaining a JS-owned `Supervisor` (a UniFFI object lifetime).
This change splits them. The C++ unit now only installs; the owner lives where its handle table and
its async shutdown live, in the image.

## What changed

- `crates/bleng-uniffi/src/lifetime.rs` (new): a platform-neutral single-slot registry. Every
  retention gets a fresh token; `take(token)` reports `Retired`/`NotHeld`/`Stale` and hands the
  value back so the caller closes exactly one owner.
- `crates/bleng-uniffi/src/android_lifetime.rs` (new, `cfg(target_os = "android")`): lifts the raw
  UniFFI handle into an owned `Arc<Supervisor>`, drives `Supervisor::shutdown` on a private
  current-thread runtime under a 10 s budget, and exports
  `Java_dev_blengine_blehub_rust_SupervisorLifetime_{hold,retire}`. `hold` returns the token; a
  replacement closes the previous owner first; a stale token is refused.
- `platforms/android-rust/java/dev/blengine/blehub/rust/SupervisorLifetime.java` (new): the seam
  class the AAR ships. It names no React Native concept; the image owns the symbols.
- `integrations/react-native-bleng/android/src/main/cpp/bleng_bridge.cpp`: now only
  `installBindings` (JNI → three generated `registerModule` calls). The `RustBuffer`/status
  handling, the future poll loop and the process-wide retained handle are gone; one extern
  declaration remains (the image's contract version, which no generated header exposes).
- `integrations/react-native-bleng/android/src/main/kotlin/.../NativeBlengBridgeModule.kt`: the
  epoch counter, the retire worker and its join, and the three-method `NativeBridge` object are
  gone. Kotlin loads the libraries, installs, parses the pointer, keeps the token, and forwards
  `retire` on `invalidate()`.
- `tools/package_bleng_android.py`: `dev/blengine/blehub/rust/SupervisorLifetime.class` is now a
  required AAR class, so packaging cannot silently drop the seam.

## Why this split

- Installing JSI is irreducibly C++: a `jsi::Runtime` is handed to native code, ubrn registration is
  C++, and `CallInvokerHolderImpl` is an fbjni hybrid object with no Java/Rust accessor for its
  `shared_ptr<CallInvoker>`.
- A UniFFI handle is only valid in the process and image that created it, and closing a supervisor
  is an `async` contract with a bounded drain. Both belong to the image, not to the bridge.

## Evidence

- `pixi run cargo test -p bleng-uniffi --lib`: 4 registry tests pass (replacement returns the
  previous owner, stale token refused, double retire, empty registry).
- `pixi run cargo clippy -p bleng-uniffi --all-targets -- -D warnings`: clean.
- `pixi run just ffi::android-bleng-build`: image + AAR rebuilt for `arm64-v8a` and `x86_64`; the
  existing ELF audit still passes (`uniffi_*`/`ffi_*` surface unchanged); the AAR contains
  `dev/blengine/blehub/rust/SupervisorLifetime.class` and both control library exports
  `Java_dev_blengine_blehub_rust_SupervisorLifetime_hold` / `_retire`.
- `pixi run just react-native::formal-host-android-build debug`: passed. APK
  `6a87814c69abd02a1c82a736f4456a0aba6a6ecd0ff13b10078556cbbc642cff`.
- Managed `scan` on OnePlus `3ac5cc09` with that APK: `formal_android_managed_scene=passed`.
- `pixi run just react-native::formal-host-android-engine-reload 3ac5cc09`:
  `engine_reload_gate=passed`. Logcat from the same run:

```text
I NativeBlengBridge: install contract=30
I NativeBlengBridge: hold pointer=b4000073f4280790 token=1
I NativeBlengBridge: retire reason=invalidate token=1 outcome=0
I NativeBlengBridge: install contract=30
I NativeBlengBridge: hold pointer=b4000074a4178120 token=2
```

- `pixi run just react-native::formal-host-android-minify`: passed (`25/25` seam methods). `dexdump`
  on the release APK shows `SupervisorLifetime.hold` and `.retire` as `PUBLIC STATIC NATIVE` with
  their names, i.e. the AAR's `-keep class dev.blengine.blehub.rust.**` rule still covers the new
  class.
- `pixi run python -m pytest -q tools/test_package_bleng_android.py tools/test_versions.py
  tools/tests/test_layering.py tools/tests/react_native`: 965 passed, 21 skipped, 1934 subtests.
- `pixi run just lint`, `pixi run just --fmt --check`, `pixi run just docs-check-mermaid`: pass.

## Deliberately unverified

- iOS is unchanged by this report; the RN iOS lane still uses Nitro and was not run.
- The Tauri plugin compiles the same seam source root, so its Android artifact also contains
  `SupervisorLifetime`, but that app links the backend crate directly and never loads this image;
  the class has no caller there. No behaviour depends on it.

## Follow-up in the same change set: one owner constructor per platform

The JS entry still branched on `Platform.OS` at run time, so every Android bundle imported
`react-native-nitro-modules` even though only iOS uses it. The constructor is now resolved at build
time:

- `src/create-central.ios.ts` — Nitro/Swift central (materials, then binds through the engine hook).
- `src/create-central.ts` — the default (ubrn/Rust) central built on the facade.
- `src/central.ts` — runtime-scoped slot and the two helpers only; re-exports the selected
  constructor. `src/central-nitro.ts` is deleted (its helpers were a duplicate of `central.ts`).
- `src/next/index.ts` no longer calls itself experimental.

`nitro.json` lost its Android sections, and `nitrogen/generated` now contains only `ios/` and
`shared/`. Regenerating with `npm run generate:nitro` does not recreate an Android directory, and
no iOS/shared file changed.

The package's three facade test files (`src/next/*.test.js`, 58 tests, 1739 lines) had no runner.
They now run under the formal host's Jest (`roots` includes the package's `src/next`), using the
host's Babel config and installed toolchain; the consumer suite went from 188 to 246 tests. The
`EngineBinding` Android cases load the ubrn constructor by its explicit path instead of flipping
`Platform.OS` at run time.

Evidence for this follow-up:

- `npm test` in `tests/consumers/react-native-bleng`: 22 suites, 246 tests passed.
- `npm run typecheck` in the package and the consumer: pass; `npm run check:ubrn`:
  `ubrn_generated=fresh`.
- `formal-host-android-build debug`: pass, APK
  `b759771516712b62e66d680ad8155c23e420b26c8cc33c187272d64d826f136c`. The embedded Hermes bundle
  contains no `nitro` marker and still contains `NativeBlengBridge`.
- Managed `scan` and `engine-reload` with that APK: both pass; logcat repeats the token sequence
  (`hold token=1` → `retire outcome=0` → `hold token=2`).
- `formal-host-android-minify`: pass. `just lint`, `--fmt --check`, `docs-check-mermaid`: pass.
