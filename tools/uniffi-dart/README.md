# uniffi-dart port tooling

[English](README.md) · [简体中文](README.zh-CN.md)

The Flutter package (`integrations/flutter-bleng`, `flutter_bleng`) generates its `dart:ffi`
bindings directly from `crates/bleng-ffi` using our pinned fork
[`VIDLG/uniffi-dart`](https://github.com/VIDLG/uniffi-dart) (branch `vidlg/uniffi-0.32.2`, tag
`0.32.2-vidlg.1`). Never hand-edit generated Dart files.

## Generated vs hand-written

Generated (delete-and-regenerate; never edit):

| Path | Producer |
| --- | --- |
| `integrations/flutter-bleng/lib/src/generated/bleng_core.dart` | `uniffi_bindgen_dart --library` |
| `integrations/flutter-bleng/lib/src/generated/bleng_ffi.dart` | `uniffi_bindgen_dart --library` |
| `integrations/flutter-bleng/lib/src/generated/uniffi_runtime.dart` | `uniffi_bindgen_dart --library` |
| `integrations/flutter-bleng/lib/src/generated/SHA256SUMS` | `scripts/regenerate-dart.sh` |

Hand-written (owned source):

- `integrations/flutter-bleng/hook/build.dart` — Dart Native Assets (`code_assets`) mapping
- `integrations/flutter-bleng/lib/src/facade/**` — idiomatic Dart facade aligned with RN & Tauri
- `integrations/flutter-bleng/android/**` — thin Kotlin plugin (`BlengSeam.initialize(context)` + `hold`/`retire`)
- `integrations/flutter-bleng/ios/**`, `macos/**` — thin Swift plugin (`hold`/`retire` + XCFramework / dylib linkage)

## Rebuild the generated set

```sh
# One-time setup fetches the pinned VIDLG/uniffi-dart fork and builds `uniffi_bindgen_dart`.
pixi run just flutter::uniffi-dart-build-port

# Or build offline from a sibling local checkout of the fork:
UNIFFI_DART_REPO_PATH=../uniffi-dart pixi run just flutter::uniffi-dart-build-port

# Regenerate after an intentional ABI change, or run the check alone to verify the tree.
pixi run just flutter::generate
pixi run just flutter::generated-check
```

## Fork maintenance & upstream sync policy

Follow the same minimal-branch policy as `tools/ubrn/README.md`:

- **`main`:** clean fast-forward mirror of `Uniffi-Dart/uniffi-dart` `main` (never commit fork changes to `main`).
- **`vidlg/uniffi-0.32.2` (`0.32.2-vidlg.1`, `8c389b5…`):** upstream `main` (`dde1fa0`) + PR `#149` (UniFFI `0.32.2`, `ForeignBytes`, `Box<T>`, `Set<T>`) + PR `#196` (non-Error types containing `"Error"` in their name).
- **Zero third-party runtime package:** `uniffi_runtime.dart` is emitted alongside the bindings and depends only on `package:ffi`.
- **Exit criterion:** once `Uniffi-Dart/uniffi-dart` merges PR `#149` and PR `#196` and publishes a `0.32+` release, point `build-port.sh` back to upstream and retire the fork.
