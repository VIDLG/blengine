# Brand unification: BLEngine display names, config-derived `.app` paths

Date: 2026-12-01. Candidate: the worktree after the Android plugin-distribution and lazy-permission
changes.

Scope: the two Tauri sample apps, the shared dashboard, the host tools that address their built
`.app`, and the generated iOS/Android projects. **No bundle identifier, application id, package
name or engine code word changes.**

## Why

The product is BLEngine (root `README.md`), the adapters/packages are `@blengine/*`, and the app
identities are `dev.blengine.*`. `BleHub` is the engine/contract code word (`crates/blehub`, the
`BleHub` type, `BleHubSeam`, the fixture's `BleHub` value) and must stay. The *display* names were
still the old word:

| Surface | Before | After |
|---|---|---|
| quickstart `productName` / window title | `BleHub` | `BLEngine` |
| workbench `productName` / window title | `BleHub` | `BLEngine Workbench` |
| dashboard `<title>` and `<Heading>` | `BleHub desktop` | `BLEngine` |
| iOS `Info.plist` usage strings (both apps) | "BleHub uses Bluetooth…" | "BLEngine uses Bluetooth…" |
| Cargo descriptions / `--help` text | "BleHub dashboard/window" | "BLEngine dashboard/window" |
| `tools/make_desktop_icon.py` docstring | "BleHub desktop window icon" | "BLEngine desktop window icon" |

The dashboard now has one `PRODUCT_NAME` constant (`frontends/dashboard/src/brand.ts`); `main.tsx`
sets `document.title` from it, and `index.html` carries the same string as the pre-hydration
fallback.

Identity is untouched: `dev.blengine.quickstart` / `dev.blengine.workbench` remain the bundle ids,
and the Android package is still `dev.blengine.workbench`. macOS TCC keys on bundle id + signature,
so the rename does not re-prompt.

## No hardcoded `.app` name

The built app is named `<productName>.app`, so the host tools now read the config instead of
carrying a literal:

- `tools/tauri_mobile/product.py` — one reader (and CLI) for `tauri.conf.json` `productName`.
- `tools/tauri_mobile/ios_bootstrap.py` — `app_path()` = `APP_ROOT / f"{product_name()}.app"`;
  `APP_PATH` is gone.
- `tools/tauri_mobile/ios_scene.py` — the staleness check and `simctl install` use
  `ios_bootstrap.app_path()`.
- `just/tauri/mod.just` — `workbench_product := \`python -m tools.tauri_mobile.product …\`` and
  `workbench_app := … + workbench_product + ".app"`.
- `tools/desktop_bundle.py` keeps `EXPECTED_PRODUCT = "BLEngine"` on purpose: it is the gate that
  makes a rename a reviewed act, not a duplicated path. A unit test now pins that a moved product
  name fails.

`just --dry-run` prints backticks literally (it does not execute them); `just --evaluate
tauri::workbench_app` shows the evaluated path:
`…/debug/bundle/macos/BLEngine Workbench.app`.

## Re-init uncovered two real defects

Changing `productName` only takes effect in `gen/apple`/`gen/android` after
`tauri ios/android init`, so both projects were regenerated. That exposed:

1. **The Tauri iOS template links neither `CoreBluetooth.framework` nor the Bluetooth usage
   strings.** The Rust backend is a static library, so Xcode must resolve `CBErrorDomain` /
   `CBATTErrorDomain`; without the framework the link fails with
   `undefined symbol: _CBATTErrorDomain`. The old `gen/apple` had been patched when the Swift
   launcher existed; that tool was retired with it. New re-runnable patch:
   `tools/tauri_mobile/ios_rust_backend.py` (+ unit test) and `just tauri::ios-project`, which adds
   `- sdk: CoreBluetooth.framework` and the two usage strings, then runs `xcodegen generate`. It
   fails by name if the template anchors move.
2. **The root `[workspace.package]` had lost `license = "MIT"`**, while
   `platforms/{apple,android}-rust` and `crates/blehub-backend` inherit it
   (`license.workspace = true`). Re-resolution after the re-init finally surfaced it; it is restored,
   and `tools.test_versions` passes.

## Evidence

iOS (system toolchain; booted iPhone 17 Pro / iOS 26.5 simulator):

```
cargo tauri ios init --ci --skip-targets-install
pixi run just tauri::ios-project
cargo tauri ios build --debug --target aarch64-sim --no-sign --features apple-rust-backend \
  --config '{"build":{"beforeBuildCommand":"true"}}'
# …/gen/apple/build/arm64-sim/BLEngine Workbench.app
pixi run just tauri::ios-bootstrap
# ios_bootstrap=installed adapter=unavailable device=633606C2-… app=dev.blengine.workbench
pixi run just tauri ios-scenes
# 21/21 `ios_scene=passed … backend=fake` (the same 21 plans the desktop and Android lanes use)
```

Android (OnePlus PHB110 `3ac5cc09`):

```
cargo tauri android init --ci --skip-targets-install
cargo tauri android build --debug --target aarch64 --apk \
  --config '{"build":{"beforeBuildCommand":"true"}}'
# aapt2 dump badging: application-label:'BLEngine Workbench'
#                     package: name='dev.blengine.workbench'
pixi run just tauri android-rust-mobile
# 6/6 scene=passed, notification=applied, radio_sequence_status=0,
# android_bootstrap=installed adapter=powered_on
```

Desktop:

```
pixi run just desktop desktop-e2e     # 28 passed (7 carrier specs + 21 scene plans), incl. the
                                     # heading assertion `BLEngine`
```

Gates: `just fmt`, `just lint` (now also checks the plugin/quickstart/workbench workspaces),
`just react-native tools-test` (1205 passed, 21 skipped, 3860 subtests), `just tauri gate`,
`just verify`, `just docs-check-mermaid`.

## Notes and limits

- `devUrl`/`beforeDevCommand` stay in the workbench config for a mobile `tauri android/ios dev`;
  the macOS window refuses `tauri dev` by design (`build.rs` requires `custom-protocol`). APP.md now
  states that, so the keys are not mistaken for dead config.
- The rename is display-only. iOS physical-device RF still needs a signed phone; signing and
  notarization remain human steps, and Windows/Linux remain deferred.
